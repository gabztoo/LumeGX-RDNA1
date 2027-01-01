// LumeGX Vista — UI only. Keep the beta's play, tools and settings implementations.
use egui::{Pos2, ViewportCommand as VC};
use lumegx_hero::new_year;
/// The launcher's scale, in percent: from, to, and a step of its slider.
pub const SCALE_LEAST: u32 = 80;
pub const SCALE_MOST: u32 = 150;
const SCALE_STEP: u32 = 5;
/// Where a window at `was` stands once it is `size`: about its middle, but over no edge of the screen's `room`
/// further than it was before; its upper left corner first.
fn grown_at(was: Rect, size: egui::Vec2, room: Option<Rect>) -> Pos2 {
    let mid = was.center() - size / 2.;
    let Some(room) = room else { return mid };
    let side = |at: f32, long: f32, was: (f32, f32), room: (f32, f32)| {
        at.min(room.1.max(was.1) - long).max(room.0.min(was.0))
    };
    pos2(
        side(mid.x, size.x, (was.left(), was.right()), (room.left(), room.right())),
        side(mid.y, size.y, (was.top(), was.bottom()), (room.top(), room.bottom())),
    )
}
/// The screen that most of `window` is on, without the taskbar, in real pixels.
fn screen_room(window: Rect) -> Option<Rect> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect};
    let at = RECT { left: window.left() as i32, top: window.top() as i32, right: window.right() as i32, bottom: window.bottom() as i32 };
    let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<MONITORINFO>() as u32;
    // SAFETY: both only read `at` and fill `info`, whose size is said.
    let known = unsafe { GetMonitorInfoW(MonitorFromRect(&at, MONITOR_DEFAULTTONEAREST), &mut info) } != 0;
    let r = info.rcWork;
    known.then(|| Rect::from_min_max(pos2(r.left as f32, r.top as f32), pos2(r.right as f32, r.bottom as f32)))
}
fn scale_of(step: u32) -> f32 {
    (SCALE_LEAST + step * SCALE_STEP) as f32 / 100.
}
fn step_of(scale: f32) -> u32 {
    ((scale * 100. - SCALE_LEAST as f32) / SCALE_STEP as f32).round().max(0.) as u32
}
thread_local! {
    /// The New Year edition, made the first time it is asked for: `Some(None)` for the rest of
    /// the year. (Here rather than in `App`, so that nothing but this file changes.)
    static NEW_YEAR: std::cell::RefCell<Option<Option<new_year::NewYear>>> = const { std::cell::RefCell::new(None) };
    /// Whether the opening on screen is the New Year one.
    static NEW_YEAR_SPLASH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether it is the short New Year one, on every start after the surprise until the season ends.
    static NEW_YEAR_SHORT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
/// `f` on the New Year edition, from noon of Dec 31 to the end of Jan 2; `None` on any other day.
fn with_new_year<R>(f: impl FnOnce(&mut new_year::NewYear) -> R) -> Option<R> {
    NEW_YEAR.with_borrow_mut(|n| {
        n.get_or_insert_with(|| new_year::greeting_year().map(new_year::NewYear::new)).as_mut().map(f)
    })
}
fn area(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}
fn face(name: &str, size: f32) -> FontId {
    FontId::new(larger(size), FontFamily::Name(name.into()))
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
    hit_as(ui, r, id, Sense::click())
}
fn hit_as(ui: &egui::Ui, r: Rect, id: impl std::hash::Hash + std::fmt::Debug, sense: Sense) -> egui::Response {
    let res = ui.interact(r, ui.scope_id().with(id), sense);
    // Reached with Tab below the page's edge: the page scrolls to it.
    if res.gained_focus() {
        res.scroll_to_me(None);
    }
    note_glow(ui, &res);
    res
}

/// What a button says of itself, over it: once the pointer has rested on it for half a second without a press,
/// and gone the moment it is pressed. After a press it waits for the pointer to move again.
fn tip_over(ui: &egui::Ui, res: &egui::Response, words: &str) {
    let ctx = ui.ctx();
    let key = res.id.with("tip_since");
    let (now, down, moved) = ctx.input(|i| (i.time, i.pointer.any_down(), i.pointer.delta() != egui::Vec2::ZERO));
    if down {
        // (Far ahead: not again until the pointer has moved.)
        ctx.data_mut(|d| d.insert_temp(key, f64::MAX));
        return;
    }
    let since = ctx.data(|d| d.get_temp::<f64>(key));
    if !res.hovered() || words.is_empty() {
        if since.is_some() {
            ctx.data_mut(|d| d.remove::<f64>(key));
        }
        return;
    }
    let since = match since {
        Some(t) if t == f64::MAX && !moved => return,
        Some(t) if t != f64::MAX => t,
        _ => {
            ctx.data_mut(|d| d.insert_temp(key, now));
            now
        }
    };
    if now - since < 0.5 {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(0.5 - (now - since) + 0.01));
        return;
    }
    egui::Area::new(key).order(egui::Order::Tooltip).interactable(false).pivot(Align2::CENTER_BOTTOM).fixed_pos(res.rect.center_top() - vec2(0., 18.)).show(ctx, |ui| {
        let _dark = dark_look();
        egui::Frame::popup(ui.style()).show(ui, |ui| {
            ui.set_max_width(300.);
            ui.add(egui::Label::new(RichText::new(words).font(desc()).color(c::TEXT())).wrap());
        });
    });
}

/// 0 -> 1 while the pointer rests on `res`, over a fifth of a second: hover colours fade in
/// and out instead of switching.
fn ease_hover(res: &egui::Response) -> f32 {
    res.ctx.animate_bool_with_time(res.id.with("fade"), res.hovered() && !scrolled_lately(&res.ctx), 0.2)
}

/// Whether the page moved under the pointer a moment ago: what only passes under it is neither
/// lit nor opened (the lights jumped from one card to the next as the page went by).
fn scrolled_lately(ctx: &egui::Context) -> bool {
    let id = egui::Id::unique("vista_scrolled");
    let now = ctx.input(|i| i.time);
    if ctx.input(|i| i.smooth_scroll_delta() != egui::Vec2::ZERO) {
        ctx.data_mut(|d| d.insert_temp(id, now));
    }
    let lately = ctx.data(|d| d.get_temp::<f64>(id)).is_some_and(|at| now - at < 0.2);
    if lately {
        ctx.request_repaint_after(std::time::Duration::from_millis(210));
    }
    lately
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
    let t = ctx.animate_bool_with_time(key, res.hovered() && !scrolled_lately(ctx), 0.35);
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
/// Whether English has the United States' flag: where Windows' clock is set to the Americas (UTC-3 to UTC-10).
/// Elsewhere it has the United Kingdom's. Read once; nothing is asked of a network.
fn english_is_american() -> bool {
    static IS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *IS.get_or_init(|| {
        if cfg!(test) {
            return true;
        }
        let mut zone = windows_sys::Win32::System::Time::TIME_ZONE_INFORMATION::default();
        // SAFETY: the structure is ours and of the size the call fills.
        let known = unsafe { windows_sys::Win32::System::Time::GetTimeZoneInformation(&mut zone) } != u32::MAX;
        // (Minutes west of UTC, without daylight saving's hour.)
        !known || american_clock(zone.Bias)
    })
}
fn american_clock(west: i32) -> bool {
    (180..=600).contains(&west)
}
/// A language's flag, small, drawn (no picture files).
fn flag(p: &egui::Painter, r: Rect, lang: Lang) {
    let from = crate::rtl::mark(p);
    flag_as_it_flies(p, r, lang);
    crate::rtl::keep(p, from, r, false);
}
fn flag_as_it_flies(p: &egui::Painter, r: Rect, lang: Lang) {
    let p = p.with_clip_rect(r.intersect(p.clip_rect()));
    let rgb = Color32::from_rgb;
    match lang {
        Lang::En if !english_is_american() => {
            let (red, blue) = (rgb(200, 16, 46), rgb(1, 33, 105));
            p.rect_filled(r, 0., blue);
            let (m, k) = (r.center(), r.height() / 15.);
            for (from, to) in [(r.left_top(), r.right_bottom()), (r.left_bottom(), r.right_top())] {
                p.line_segment([from, to], Stroke::new(3. * k, c::WHITE));
                p.line_segment([from, to], Stroke::new(1. * k, red));
            }
            p.rect_filled(Rect::from_center_size(m, vec2(r.width(), 5. * k)), 0., c::WHITE);
            p.rect_filled(Rect::from_center_size(m, vec2(5. * k, r.height())), 0., c::WHITE);
            p.rect_filled(Rect::from_center_size(m, vec2(r.width(), 3. * k)), 0., red);
            p.rect_filled(Rect::from_center_size(m, vec2(3. * k, r.height())), 0., red);
        }
        Lang::En => {
            let (red, blue) = (rgb(191, 38, 56), rgb(44, 49, 110));
            p.rect_filled(r, 0., c::WHITE);
            let h = r.height() / 13.;
            for i in (0..13).step_by(2) {
                p.rect_filled(area(r.left(), r.top() + h * i as f32, r.width(), h), 0., red);
            }
            let canton = area(r.left(), r.top(), r.width() * 0.44, h * 7.);
            p.rect_filled(canton, 0., blue);
            // All fifty: at this size a fine speckle, as the flag has from afar.
            let inner = canton.shrink2(canton.size() * 0.06);
            for row in 0..9 {
                let odd = row % 2;
                for i in 0..6 - odd {
                    let at = vec2((2 * i + 1 + odd) as f32 / 12., (row as f32 + 0.5) / 9.);
                    p.circle_filled(inner.min + at * inner.size(), 0.38 * r.height() / 15., c::WHITE);
                }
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
        Lang::Later(n) => {
            use crate::texts::later::Flag;
            let hue = |c: u32| rgb((c >> 16) as u8, (c >> 8) as u8, c as u8);
            match crate::texts::later::ALL[n as usize].flag {
                Flag::Across(all) => bands(&p, r, true, all.map(hue)),
                Flag::Down(all) => bands(&p, r, false, all.map(hue)),
                Flag::Cross(field, cross, inner) => {
                    p.rect_filled(r, 0., hue(field));
                    let (x, y, k) = (r.left() + r.width() * 0.36, r.center().y, r.height() / 15.);
                    for (wide, hue) in [(4., Some(hue(cross))), (2., inner.map(hue))] {
                        if let Some(hue) = hue {
                            p.rect_filled(Rect::from_center_size(pos2(r.center().x, y), vec2(r.width(), wide * k)), 0., hue);
                            p.rect_filled(Rect::from_center_size(pos2(x, y), vec2(wide * k, r.height())), 0., hue);
                        }
                    }
                }
                Flag::Two(top, bottom) => {
                    p.rect_filled(r, 0., hue(top));
                    p.rect_filled(r.with_min_y(r.center().y), 0., hue(bottom));
                }
                Flag::Dotted(all, disc) => {
                    bands(&p, r, true, all.map(hue));
                    p.circle_filled(r.center(), r.height() * 0.13, hue(disc));
                }
                Flag::Five(outer, white, middle) => {
                    p.rect_filled(r, 0., hue(outer));
                    p.rect_filled(r.shrink2(vec2(0., r.height() / 6.)), 0., hue(white));
                    p.rect_filled(r.shrink2(vec2(0., r.height() / 3.)), 0., hue(middle));
                }
                Flag::Halves(field, top, bottom) => {
                    p.rect_filled(r, 0., hue(field));
                    p.circle_filled(r.center(), r.height() * 0.28, hue(top));
                    p.with_clip_rect(p.clip_rect().intersect(r.with_min_y(r.center().y))).circle_filled(r.center(), r.height() * 0.28, hue(bottom));
                }
                Flag::Striped(field, blue) => {
                    p.rect_filled(r, 0., hue(field));
                    let h = r.height() / 8.;
                    for y in [r.top() + h, r.bottom() - 2. * h] {
                        p.rect_filled(area(r.left(), y, r.width(), h), 0., hue(blue));
                    }
                    let (m, k) = (r.center(), r.height() * 0.19);
                    for way in [1., -1.] {
                        let three = vec![pos2(m.x, m.y - k * way), pos2(m.x + 0.866 * k, m.y + 0.5 * k * way), pos2(m.x - 0.866 * k, m.y + 0.5 * k * way)];
                        p.add(egui::Shape::closed_line(three, Stroke::new(0.8, hue(blue))));
                    }
                }
                Flag::Crescent(field, white) => {
                    p.rect_filled(r, 0., hue(field));
                    p.rect_filled(r.with_max_x(r.left() + r.width() * 0.25), 0., hue(white));
                    let m = pos2(r.left() + r.width() * 0.61, r.center().y);
                    p.circle_filled(m, r.height() * 0.28, hue(white));
                    p.circle_filled(m + vec2(r.height() * 0.09, -r.height() * 0.08), r.height() * 0.25, hue(field));
                    p.circle_filled(m + vec2(r.height() * 0.17, -r.height() * 0.15), 0.9, hue(white));
                }
                Flag::Disc(field, disc) => {
                    p.rect_filled(r, 0., hue(field));
                    p.circle_filled(r.center(), r.height() * 0.27, hue(disc));
                }
                Flag::Greece(blue, white) => {
                    p.rect_filled(r, 0., hue(blue));
                    let h = r.height() / 9.;
                    for i in [1, 3, 5, 7] {
                        p.rect_filled(area(r.left(), r.top() + h * i as f32, r.width(), h), 0., hue(white));
                    }
                    let canton = area(r.left(), r.top(), h * 5., h * 5.);
                    p.rect_filled(canton, 0., hue(blue));
                    p.rect_filled(Rect::from_center_size(canton.center(), vec2(canton.width(), h)), 0., hue(white));
                    p.rect_filled(Rect::from_center_size(canton.center(), vec2(h, canton.height())), 0., hue(white));
                }
                Flag::Portugal(pole, fly, disc) => {
                    p.rect_filled(r, 0., hue(fly));
                    p.rect_filled(r.with_max_x(r.left() + r.width() * 0.4), 0., hue(pole));
                    p.circle_filled(pos2(r.left() + r.width() * 0.4, r.center().y), r.height() * 0.24, hue(disc));
                }
                Flag::Malaysia(red, white, canton, disc) => {
                    p.rect_filled(r, 0., hue(white));
                    let h = r.height() / 7.;
                    for i in [0, 2, 4, 6] {
                        p.rect_filled(area(r.left(), r.top() + h * i as f32, r.width(), h), 0., hue(red));
                    }
                    let at = area(r.left(), r.top(), r.width() * 0.5, h * 4.);
                    p.rect_filled(at, 0., hue(canton));
                    p.circle_filled(at.center(), at.height() * 0.3, hue(disc));
                }
                Flag::Wedge(top, bottom, wedge) => {
                    p.rect_filled(r, 0., hue(top));
                    p.rect_filled(r.with_min_y(r.center().y), 0., hue(bottom));
                    p.add(egui::Shape::convex_polygon(vec![r.left_top(), pos2(r.center().x, r.center().y), r.left_bottom()], hue(wedge), Stroke::NONE));
                }
            }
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
    let level = s.get("music_volume").parse::<f32>().unwrap_or(40.).clamp(0., 100.);
    let cap = s.get("music_cap").parse::<f32>().unwrap_or(35.).clamp(0., 100.);
    cap / 100. * level / 100.
}
/// The songs the shuffle takes from, a bit for each: all but those the player left out (`music_skip`).
fn songs_wanted(s: &Settings) -> u32 {
    let out = s.get("music_skip");
    crate::launcher_audio::TRACKS.iter().enumerate().filter(|(_, t)| !out.split(' ').any(|n| n == song_key(t.name))).fold(0, |all, (i, _)| all | 1 << i)
}
/// The size of the side panel's two signs, the theme's palette and the speaker: no larger than the words beside them.
const SIGN: f32 = 15.;
/// A speaker with its waves; muted, with a cross in their place.
fn speaker_sign(p: &egui::Painter, at: Pos2, on: bool, color: Color32) {
    center(p, at, if on { "\u{e767}" } else { "\u{e74f}" }, icon(SIGN), color);
}
fn song_key(name: &str) -> String {
    name.to_lowercase().replace(' ', "_")
}
/// The intro sound's level: 0.22 of full at the slider's top and never more, less as the slider
/// goes down, none with the music off.
fn intro_gain(s: &Settings) -> f32 {
    let level = s.get("music_volume").parse::<f32>().unwrap_or(40.).clamp(0., 100.);
    if s.on("music") { 0.22 * level / 100. } else { 0. }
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
const TABS: [&[usize]; 7] = [&[6], &[0], &[2], &[5], &[3], &[TROPHIES], &[7]];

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
/// The widest one of two columns gets (`kit_columns`).
const COLUMNS_WIDTH: f32 = 1240.;
/// The widest the contents of a page of settings get. (A page rebuilt in two columns goes here.)
fn page_width(page: usize) -> f32 {
    match page {
        0 | 2 | 3 | 5 | TROPHIES => COLUMNS_WIDTH,
        _ => SETTINGS_WIDTH,
    }
}
/// Where a page that lays itself out stands in a wide window: in the middle, as wide as the
/// pages in two columns, its edges where theirs are.
fn column(whole: Rect) -> Rect {
    Rect::from_center_size(whole.center(), vec2((whole.width() - if CASE.get().is_some() { 62. } else { 52. }).min(COLUMNS_WIDTH), whole.height()))
}

/// The height of the bar along the top.
const TOP: f32 = 72.;
/// The top bar's height in a window so high: as its art has it in a low one, else with more
/// room round what stands in it.
fn top_height(window: f32) -> f32 {
    if window < 640. { 63. } else { TOP }
}
/// Where the top bar's seam begins, from the bar's bottom up.
const SEAM: f32 = 19.;

impl App {
    /// The page gets its light back over a moment once what stood open over it is put away.
    fn lift(&mut self, ctx: &egui::Context, p: &egui::Painter, content: Rect, under: &egui::Painter, outer: Rect) {
        let left = &mut self.quick.leaving;
        if left.dim <= 0. || left.page != self.page || left.shapes.is_empty() {
            return;
        }
        let at = *left.at.get_or_insert(ctx.input(|i| i.time));
        let (dim, keep, bars) = (left.dim * (1. - settle(since(ctx, at, Leaving::PAGE))), left.keep, left.bars);
        if dim <= 0. {
            self.quick.leaving = Leaving::default();
            return;
        }
        self.dim_page(p, content, keep, dim);
        if bars {
            for part in [outer.with_max_y(content.top()), outer.with_min_y(content.bottom()), Rect::from_x_y_ranges(outer.left()..=content.left(), content.y_range()), Rect::from_x_y_ranges(content.right()..=outer.right(), content.y_range())] {
                veil(&under.with_clip_rect(part), outer, Color32::from_black_alpha((64. * dim) as u8));
            }
        }
    }
    /// The card or question itself, as it last looked, going out. `open`: one stands there still.
    fn leave(&mut self, ctx: &egui::Context, open: bool) {
        let now = ctx.input(|i| i.time);
        let left = &mut self.quick.leaving;
        if open || left.shapes.is_empty() {
            left.at = None;
            return;
        }
        // (Seen for the first time in the frame after the one it was closed in.)
        let at = *left.at.get_or_insert(now);
        let gone = settle(since(ctx, at, Leaving::CARD));
        if gone < 1. && left.page == self.page {
            let mut p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("vista_leaving")));
            p.set_opacity(1. - gone);
            for s in &left.shapes {
                let mut shape = s.shape.clone();
                shape.translate(vec2(0., 4. * gone));
                p.with_clip_rect(s.clip_rect.translate(vec2(0., 4. * gone))).add(shape);
            }
        }
        // Over, also where the page was not dimmed for it, or is another one by now: nothing is drawn for it any more.
        if gone >= 1. && since(ctx, at, Leaving::PAGE) >= 1. {
            self.quick.leaving = Leaving::default();
        }
    }
    /// Opens tab `i`; the one already open keeps its page.
    fn open_tab(&mut self, i: usize) {
        if tab_of(self.page) != i {
            self.page = TABS[i][0];
        }
    }
    fn tab_name(&self, i: usize) -> &'static str {
        match i {
            0 => self.tr("Inicio", "Início", "Home"),
            1 => self.t("tab_game"),
            2 => self.tr("Gráficos", "Gráficos", "Graphics"),
            3 => self.t("tab_tools"),
            4 => self.t("tab_controls"),
            5 => self.tr("Logros", "Conquistas", "Achievements"),
            _ => self.tr("Comunidad", "Comunidade", "Community"),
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
    /// The steps of the scale there are on this screen: up to the last at which the smallest window still fits it.
    fn zoom_steps(&self, ctx: &egui::Context) -> u32 {
        let screen = ctx.input(|i| i.viewport().monitor_size).map(|m| m * ctx.zoom_factor() * 0.94);
        let least = self.least(ctx);
        let fits = |step: &u32| screen.is_none_or(|s| least.x * scale_of(*step) <= s.x && least.y * scale_of(*step) <= s.y);
        (0..=(SCALE_MOST - SCALE_LEAST) / SCALE_STEP).rev().find(fits).unwrap_or(0).max(step_of(1.))
    }
    /// The smallest window, at 100 %.
    fn least(&self, ctx: &egui::Context) -> egui::Vec2 {
        vec2(960., 560.) + egui::Vec2::splat(if self.rounded(ctx) { 2. * MARGIN } else { 0. })
    }
    /// The size, in the window's own pixels, that a window of `now` at the scale `old` has at `z`: as much larger, as far
    /// as the `screen` allows. Its size at 100 % is kept for the next change, for as long as the player leaves the one
    /// it was given: a scale tried and put back gives the same window.
    fn zoom_size(&mut self, now: egui::Vec2, old: f32, z: f32, screen: Option<egui::Vec2>) -> egui::Vec2 {
        let base = self.zoom_base.filter(|(_, set)| (*set - now).abs().max_elem() < 3.).map_or(now / old, |(base, _)| base);
        let to = screen.map_or(base * z, |s| (base * z).min(s * 0.94)).round();
        self.zoom_base = Some((base, to));
        to
    }
    /// Starts a change of everything in the window to scale `z`, and of the window with it, as far as the screen
    /// allows; `step_zoom` plays it over a quarter second. A maximized window keeps its size until it has its usual one
    /// again (`pay_zoom`).
    fn set_zoom(&mut self, ctx: &egui::Context, z: f32) {
        if self.zoom_anim.is_some() {
            self.zoom_next = Some(z);
            return;
        }
        let old = ctx.zoom_factor();
        if (z - old).abs() < 0.01 {
            return;
        }
        let shown = old;
        let (inner, monitor, maxed) = ctx.input(|i| {
            let v = i.viewport();
            (v.inner_rect, v.monitor_size, v.maximized.unwrap_or(false))
        });
        if maxed {
            // (There and back again owes nothing.)
            let from = self.zoom_owed.map_or(old, |o| o.0);
            self.zoom_owed = ((from - z).abs() > 0.01).then_some((from, None));
        }
        // Sizes are kept in the window's own pixels (egui's points at this scale, times it).
        let sizes = inner.filter(|_| !maxed).map(|inner| {
            let now = inner.size() * shown;
            (now, self.zoom_size(now, old, z, monitor.map(|m| m * shown)))
        });
        self.zoom_anim = Some((old, z, sizes, ctx.input(|i| i.time)));
        ctx.request_repaint();
    }
    /// The window from `now` to `to`, both in its own pixels, about its middle, so what was pressed stays near the
    /// pointer, and not off the screen (`grown_at`). `z`: the scale it is to be the smallest for.
    fn size_window(&self, ctx: &egui::Context, now: egui::Vec2, to: egui::Vec2, z: f32) {
        let shown = ctx.zoom_factor();
        ctx.send_viewport_cmd(VC::MinInnerSize((self.least(ctx) * z).min(to) / shown));
        ctx.send_viewport_cmd(VC::InnerSize(to / shown));
        if let Some(outer) = ctx.input(|i| i.viewport().outer_rect) {
            // (Windows speaks of the screen in its real pixels.)
            let real = ctx.pixels_per_point();
            let room = screen_room(Rect::from_min_max((outer.min.to_vec2() * real).to_pos2(), (outer.max.to_vec2() * real).to_pos2()));
            let room = room.map(|r| Rect::from_min_max((r.min.to_vec2() / real).to_pos2(), (r.max.to_vec2() / real).to_pos2()));
            // (What is seen of it: a rounded one's margin, with its shadow, may hang over.)
            let edge = if self.rounded(ctx) { MARGIN * z / shown } else { 0. };
            let seen = outer.shrink(edge * now.x / to.x);
            let size = outer.size() + (to - now) / shown - egui::Vec2::splat(2. * edge);
            ctx.send_viewport_cmd(VC::OuterPosition(grown_at(seen, size, room) - egui::Vec2::splat(edge)));
        }
    }
    /// The window back at its usual size after its scale was changed while it filled the screen: that grows, or shrinks,
    /// with it now. Not while it is still held by its bar.
    fn pay_zoom(&mut self, ctx: &egui::Context) {
        let Some((from, since)) = self.zoom_owed else { return };
        let (inner, monitor, filling, held, now) = ctx.input(|i| {
            let v = i.viewport();
            (v.inner_rect, v.monitor_size, v.maximized.unwrap_or(false) || v.fullscreen.unwrap_or(false), i.pointer.any_down(), i.time)
        });
        if filling || held || self.zoom_anim.is_some() {
            self.zoom_owed = Some((from, None));
            return;
        }
        // (Its size is the old one still for a frame or two.)
        let since = since.unwrap_or(now);
        self.zoom_owed = Some((from, Some(since)));
        if now - since < 0.15 {
            ctx.request_repaint();
            return;
        }
        self.zoom_owed = None;
        let (Some(inner), z) = (inner, ctx.zoom_factor()) else { return };
        let was = inner.size() * z;
        let to = self.zoom_size(was, from, z, monitor.map(|m| m * z));
        self.size_window(ctx, was, to, z);
    }
    /// Ctrl with + and - goes ten percent up and down, with 0 back to 100 %.
    fn zoom_keys(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};
        if self.deck.listening() {
            return;
        }
        let hits = |key| ctx.input_mut(|i| i.count_and_consume_key(Modifiers::COMMAND, key)) as u32;
        let (more, less, whole) = (hits(Key::Plus) + hits(Key::Equals), hits(Key::Minus), hits(Key::Num0) > 0);
        let now = step_of(self.zoom_now(ctx));
        let two = 10 / SCALE_STEP;
        if whole {
            self.change_zoom(ctx, step_of(1.));
        } else if more != less {
            self.change_zoom(ctx, (now + two * more).saturating_sub(two * less).min(self.zoom_steps(ctx)));
        }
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
        if self.zoom_anim.is_none() && let Some(z) = self.zoom_next.take() {
            self.set_zoom(ctx, z);
        }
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
                if let Some((from, end)) = sizes {
                    self.size_window(ctx, from, end, to);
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
                    veil(ui.painter(), screen.expand(4.), c::PAGE().gamma_multiply(cover));
                });
        }
        ctx.request_repaint();
    }
    /// Chinese, Japanese and Korean share characters that each writes its own way: in the launcher's language's. (Their
    /// fonts, and those of every other script, are opened by themselves with the first letter that needs them: letters.rs.)
    fn want_chinese(&mut self, ctx: &egui::Context) {
        language_fonts(ctx, self.lang.code());
    }
    fn topbar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let r = ui.max_rect();
        self.quick.top_bar = Some(r);
        // A painter of its own: the logo below takes the `ui` for itself.
        let p = &ui.painter().clone();
        let cy = r.top() + (r.height() - 12.) / 2.;
        let l = r.left();
        let w = r.width();
        let drag = ui.interact(r, ui.scope_id().with("drag"), Sense::click_and_drag());
        self.drag_window(ctx, r, &drag);
        // The logo rests as LGX and opens to LumeGX while the pointer is on it.
        // Under the pointer it is lit as a tab is: a rounded ground close around it, not a box of light.
        let around = area(l + 13., cy - 19., if w < 990. { 140. } else { 149. }, 38.);
        let brand = ui.interact(around, ui.scope_id().with("brand"), Sense::click());
        ui.painter().rect_filled(around, 12., Color32::from_white_alpha((16. * ease_hover(&brand)) as u8));
        if brand.has_focus() {
            ui.painter().rect_stroke(around, 12., Stroke::new(2., c::FOCUS()), StrokeKind::Inside);
        }
        if brand.clicked() {
            self.page = 6;
        }
        let from = crate::rtl::mark(ui.painter());
        let logo = ui.scope_builder(egui::UiBuilder::new().max_rect(area(l + 20., cy - 16., 168., 32.)), |ui| {
            lumegx_hero::LgxLogo::new("nav")
                .style(lumegx_hero::LogoStyle::EclipseToSun)
                .font_size(if w < 990. { 19. } else { 21. })
                .icon_size(32.)
                .gap(7.)
                .trigger(lumegx_hero::Trigger::Manual(true))
                .glow(0.)
                .show(ui);
        });
        crate::rtl::keep(ui.painter(), from, logo.response.rect, false);
        let right = r.right() - 117.;
        // The window's scale (its switch is under Tools): everything in it with it, text, icons and
        // pictures, and the window as much bigger.
        // The saved scale is put back as the window is made (main.rs), which does not know the screen: here it is made
        // to fit that. (Not in the first frames: what they know of the window is measured before the scale is on.)
        if !self.zoom_ready && ctx.cumulative_frame_nr() >= 3 {
            self.zoom_ready = true;
            let z = ctx.zoom_factor();
            let (inner, monitor, maxed) = ctx.input(|i| (i.viewport().inner_rect, i.viewport().monitor_size, i.viewport().maximized.unwrap_or(false)));
            if (z - 1.).abs() > 0.01 && !maxed && let Some(inner) = inner {
                let base = vec2(1440., 900.) + egui::Vec2::splat(if self.rounded(ctx) { 2. * MARGIN } else { 0. });
                let now = inner.size() * z;
                self.zoom_base = Some((base, now));
                let to = self.zoom_size(now, z, z, monitor.map(|m| m * z));
                if (to - now).abs().max_elem() >= 3. {
                    self.size_window(ctx, now, to, z);
                } else {
                    ctx.send_viewport_cmd(VC::MinInnerSize((self.least(ctx) * z).min(to) / z));
                }
            }
        } else if !self.zoom_ready {
            ctx.request_repaint();
        }
        self.zoom_keys(ctx);
        self.step_zoom(ctx);
        self.pay_zoom(ctx);
        // Beside the whole side panel the tabs begin where the page does.
        let side = side_width(w);
        self.tabs_and_search(ui, l + if side >= SIDE { side + 10. } else if w < 990. { 168. } else { 196. }, right - 8.);
        p.vline(right + 1., cy - 10.0..=cy + 10., Stroke::new(1., c::LINE()));
        self.window_buttons(ui, r);
    }
    /// The window follows the pointer that drags its top, `r`; pressed twice there, it fills the screen or no longer does.
    fn drag_window(&mut self, ctx: &egui::Context, r: Rect, drag: &egui::Response) {
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        // Not one that fills the screen: Windows moves none such, and the windowing library, asked for a move that
        // never starts, takes every later move and resize for one still going on.
        let filling = maximized || ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        // Dragged down while it fills the screen, it takes its usual size first, as any window does, and is moved
        // from under the pointer once it has it (below).
        if drag.drag_started() && maximized && let Some(at) = ctx.input(|i| i.pointer.press_origin()) {
            let from = ctx.input(|i| i.viewport().outer_rect).map_or(Pos2::ZERO, |o| o.min);
            self.quick.pull = Some((from + crate::rtl::real(ctx, at).to_vec2(), ((at.x - r.left()) / r.width()).clamp(0., 1.), at.y - r.top()));
            ctx.send_viewport_cmd(VC::Maximized(false));
        }
        if drag.drag_started() && !filling && !ctx.input(|i| i.pointer.press_origin().is_some_and(|o| o.y < r.top() + 5.))
        {
            ctx.send_viewport_cmd(VC::StartDrag);
        }
        if let Some((screen, along, down)) = self.quick.pull {
            if !ctx.input(|i| i.pointer.primary_down()) {
                // Let go of before it had its size: it stays where Windows put it.
                self.quick.pull = None;
            } else if !maximized {
                // (The same place of its top under the pointer; a rounded one stands inside its margin.)
                let at = screen - crate::rtl::real(ctx, pos2(r.left() + along * r.width(), r.top() + down)).to_vec2();
                ctx.send_viewport_cmd(VC::OuterPosition(at));
                ctx.send_viewport_cmd(VC::StartDrag);
                self.quick.pull = None;
            } else {
                ctx.request_repaint();
            }
        }
        if drag.double_clicked() {
            ctx.send_viewport_cmd(VC::Maximized(!maximized));
        }
    }
    /// Minimize, fill the screen, close: at the right of the window's top, `r`.
    fn window_buttons(&self, ui: &egui::Ui, r: Rect) {
        let (ctx, p) = (ui.ctx(), ui.painter());
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let (cy, right) = (r.top() + (r.height() - 12.) / 2., r.right() - 117.);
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
    /// What waits for an answer covers the whole window, its top too: that stays the window's own, to be moved by and
    /// with its three buttons, over what covers it.
    fn top_stays(&mut self, ctx: &egui::Context) {
        let Some(bar) = self.quick.top_bar.take() else { return };
        let Some(over) = ctx.memory(|m| m.top_modal_layer()) else { return };
        // (Where that reaches up into it, in a very low window, it goes first.)
        if ctx.memory(|m| m.area_rect(over.id)).is_some_and(|q| q.intersects(bar)) {
            return;
        }
        egui::Area::new(egui::Id::unique("vista_top_stays")).order(egui::Order::Tooltip).fixed_pos(bar.min).constrain(false).show(ctx, |ui| {
            let drag = ui.allocate_rect(bar, Sense::click_and_drag());
            self.drag_window(ctx, bar, &drag);
            self.window_buttons(ui, bar);
        });
    }
    /// The tabs and the search box, from `x` to `end`. Where the names are long the box shrinks to its
    /// glass, then the names shrink.
    fn tabs_and_search(&mut self, ui: &mut egui::Ui, x: f32, end: f32) {
        let r = ui.max_rect();
        let cy = r.top() + (r.height() - 12.) / 2.;
        let p = ui.painter().clone();
        let open = self.quick.pop == Some(Pop::Search);
        let names: [&str; TABS.len()] = std::array::from_fn(|i| self.tab_name(i));
        // Each a section of its own to look at: in the heavier face, on a ground that is always there.
        let measure = |size: f32| names.map(|n| p.layout_no_wrap(n.into(), face("head", size), c::WHITE).size().x);
        let need = |size: f32| measure(size).iter().sum::<f32>() + 16. * names.len() as f32 + 8.;
        let room = end - x;
        let (size, mut box_wide) = [(15., 205.), (14., 205.), (14., 145.), (14., 36.), (13., 36.), (12., 36.), (11.5, 36.)]
            .into_iter()
            .find(|&(size, wide)| need(size) + wide + 12. <= room)
            .unwrap_or((11., 36.));
        // Shrunk to its glass, it opens over the tabs.
        if box_wide < 90. && open {
            box_wide = 240.;
        }
        let find = area(end - box_wide, cy - 16., box_wide, 32.);
        let widths = measure(size);
        let spare = ((find.left() - 12. - x - need(size)) / (names.len() + 1) as f32).clamp(0., 14.);
        // Radio keys in one housing: the page's key is pushed in with its light on, and stays so.
        let mut at = x + spare;
        let mut lit = None;
        let mut warm = None;
        let last = find.left() - 4.;
        let house = Rect::from_min_max(pos2(at - 3., cy - 20.), pos2((at + widths.iter().sum::<f32>() + (16. + spare) * names.len() as f32 + 3.).min(if open { last } else { f32::MAX }), cy + 20.));
        p.rect_filled(house, 10., Color32::from_black_alpha(190));
        p.rect_stroke(house, 10., Stroke::new(1., Color32::from_white_alpha(20)), StrokeKind::Outside);
        let keys = p.with_clip_rect(house.shrink(2.).intersect(p.clip_rect()));
        for (i, name) in names.into_iter().enumerate() {
            let tab = area(at, cy - 17., widths[i] + 16. + spare, 34.);
            at = tab.right();
            let active = i == tab_of(self.page);
            if active {
                lit = Some(tab);
            }
            if open && tab.right() > last {
                continue;
            }
            // (Its keys are in the list of them, "?": a note of only those covered the page's top.)
            let mut hint = "";
            let news = TABS[i].iter().find_map(|&page| self.highlights.tab(page));
            if news.is_some() {
                hint = self.tr("  ·  Hay novedades", "  ·  Há novidades", "  ·  What's new").trim_start_matches([' ', '\u{b7}']);
            }
            // A tab opens its page, and nothing else: no menu comes with the pointer.
            let nav = hit(ui, tab, ("nav", i));
            let nav = if hint.is_empty() { nav } else { nav.on_hover_text(hint) };
            let f = ease_hover(&nav);
            let held = nav.is_pointer_button_down_on() && !active;
            let rgb = Color32::from_rgb;
            let key = tab.shrink2(vec2(0.75, 0.));
            let round = egui::CornerRadius { nw: if i == 0 { 8 } else { 2 }, sw: if i == 0 { 8 } else { 2 }, ne: if i + 1 == TABS.len() { 8 } else { 2 }, se: if i + 1 == TABS.len() { 8 } else { 2 } };
            let sunk = active || held;
            // It goes in at once under a finger and comes back up a little slower; its lamp warms up and cools down.
            let travel = |id: &str, on: bool, secs: f32| p.ctx().animate_value_with_time(egui::Id::unique(("tab", id, i)), if on { 1. } else { 0. }, span(secs));
            let deep = settle(travel("deep", sunk, if sunk { 0.06 } else { 0.18 }));
            let glow = blend(travel("lamp", active, if active { 0.16 } else { 0.30 }));
            // Pushed in, it is the same key two points lower in its slot, the slot's shade across its top.
            let dy = 2. * deep;
            let cap = key.translate(vec2(0., dy));
            let own = keys.with_clip_rect(key.intersect(keys.clip_rect()));
            if deep > 0. {
                own.rect_filled(key, round, rgb(12, 12, 14));
            }
            own.rect_filled(cap, round, rgb(40, 39, 43).lerp_to_gamma(rgb(62, 60, 66), f * (1. - deep)));
            linear(&own, cap.shrink2(vec2(1., 1.)).with_min_y(cap.center().y), Color32::TRANSPARENT, Color32::from_black_alpha(70), true);
            own.hline(cap.left() + 3.0..=cap.right() - 3., cap.top() + 1., Stroke::new(1., Color32::from_white_alpha((30. + 30. * f + (16. - 30. - 30. * f) * deep) as u8)));
            own.rect_stroke(cap, round, Stroke::new(1., Color32::from_black_alpha(90)), StrokeKind::Inside);
            if deep > 0. {
                linear(&own, key.with_max_y(key.top() + 9.), Color32::from_black_alpha((150. * deep) as u8), Color32::TRANSPARENT, true);
            }
            let ink = c::TEXT().gamma_multiply(0.8).lerp_to_gamma(c::WHITE, f).lerp_to_gamma(c::tint(rgb(255, 204, 180)), glow);
            center(&keys, pos2(tab.center().x, cy - 3. + dy), name, face("head", size), ink);
            // Its light: on for the page that is open, and for no other.
            let lamp = Rect::from_center_size(pos2(tab.center().x, cy + 11.5 + dy), vec2(18., 2.5));
            if glow > 0. {
                keys.rect_filled(lamp.expand2(vec2(3., 2.5)), 4., c::CORAL().gamma_multiply(0.22 * glow));
            }
            keys.rect_filled(lamp, 1.5, c::tint(rgb(70, 42, 36)).lerp_to_gamma(c::tint(rgb(255, 150, 110)), glow));
            if let Some(kind) = news {
                kind.dot(&p, pos2(tab.right() - 6., cy - 11.));
            }
            if !active && (f > 0. || held) {
                warm = Some((tab, f.max(if held { 1. } else { 0. })));
            }
            if nav.clicked() {
                self.close_pop();
                self.open_tab(i);
                self.begin_tour();
            }
        }
        // The stitches under a key the pointer is on warm up a little.
        if let (Some((tab, f)), Some(skin)) = (warm, self.worn()) {
            let grid = |x: f32| r.left() + ((x - r.left()) / 11.).round() * 11.;
            let mut faint = p.clone();
            faint.set_opacity(0.6 * f);
            Skin::stitches(&faint, &skin.lit[crate::sky::theme() as usize], grid(tab.left() + 6.), grid(tab.right() - 6.), r.left(), r.bottom() - SEAM);
        }
        // The open tab's stitches light up: the lit piece slides to it, on the seam's own grid.
        if let (Some(tab), Some(skin)) = (lit, self.worn()) {
            let slide = |id: &str, to: f32| p.ctx().animate_value_with_time(egui::Id::unique(id), to, 0.18);
            let (from, to) = (slide("lit_from", tab.left() + 6.), slide("lit_to", tab.right() - 6.));
            let grid = |x: f32| r.left() + ((x - r.left()) / 11.).round() * 11.;
            Skin::stitches(&p, &skin.lit[crate::sky::theme() as usize], grid(from), grid(to), r.left(), r.bottom() - SEAM);
        }
        self.search_box(ui, find);
    }
    /// The music's one card, beside its speaker: which songs the shuffle takes from, the song that plays with the
    /// way to the next and back to the last and how far it is, and the level with the speaker that mutes it,
    /// nearest to where it came from. With `titled` it is the one that stays (a press opened it): its name, its
    /// pin, and the songs listed over their row once that is pressed. True when the songs' row was pressed.
    fn music_card(&mut self, ui: &mut egui::Ui, titled: bool) -> bool {
        use crate::launcher_audio::TRACKS;
        let id = egui::Id::unique("vista_volume");
        let on = self.s.on("music");
        let playing = self.audio.as_ref().and_then(|a| a.now_playing());
        let wanted = songs_wanted(&self.s);
        let mut flip = None;
        if titled {
            let r = slot(ui, 34.);
            txt(ui.painter(), pos2(r.left() + 10., r.center().y), self.tr("Música", "Música", "Music"), face("semibold", 17.), c::INK());
            // Its pin, beside the cross.
            let at = Rect::from_center_size(pos2(r.right() - 56., r.center().y), vec2(28., 28.));
            let pinned = self.pins().contains(&"music");
            let res = hit(ui, at, "music_pin").on_hover_text(self.pin_words(pinned));
            ui.painter().rect_filled(at, 7., c::haze((22. * ease_hover(&res)) as u8));
            center(ui.painter(), at.center(), "\u{e718}", icon(10.), if pinned { c::CORAL() } else { c::SUB().lerp_to_gamma(c::INK(), ease_hover(&res)) });
            if res.clicked() {
                self.pin("music");
            }
            // The songs: a press takes one out of the shuffle, or back into it. One of them stays in.
            // (They come and go over a moment, from under their row: the card grows, it does not jump.)
            let open = ui.ctx().animate_bool_with_time(id.with("songs_open"), self.quick.songs_open, 0.16);
            let tall_key = id.with("songs_tall");
            let full: f32 = ui.data(|d| d.get_temp(tall_key)).unwrap_or(TRACKS.len() as f32 * 32. + 6.);
            let seen = if open > 0. { slot(ui, (full * open).round()) } else { Rect::from_min_size(ui.cursor().min, egui::Vec2::ZERO) };
            let mut rows = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(seen.left(), seen.bottom() - full), seen.right_bottom())));
            rows.set_clip_rect(seen.intersect(ui.clip_rect()));
            {
            let ui = &mut rows;
            for (i, t) in TRACKS.iter().enumerate().filter(|_| open > 0.) {
                let r = slot(ui, 30.);
                let res = hit(ui, r.shrink2(vec2(2., 1.)), ("song", i));
                let within = wanted & 1 << i != 0;
                res.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, within, t.name));
                let p = ui.painter();
                p.rect_filled(r.shrink2(vec2(2., 1.)), 7., c::haze((16. * ease_hover(&res)) as u8));
                let tick = Rect::from_center_size(pos2(r.left() + 20., r.center().y), vec2(16., 16.));
                p.rect_filled(tick, 4., if within { c::CORAL() } else { c::FIELD() });
                p.rect_stroke(tick, 4., Stroke::new(1., if within { c::CORAL() } else { c::FIELD_LINE() }), StrokeKind::Inside);
                if within {
                    center(p, tick.center() + vec2(0., 1.), "\u{e73e}", icon(7.5), Color32::WHITE);
                }
                let now = playing.is_some_and(|(n, ..)| n == i);
                cut(p, Rect::from_min_max(pos2(r.left() + 44., r.top()), pos2(r.right() - 34., r.bottom())), Align2::LEFT_CENTER, t.name, face("semibold", 13.5), if now { c::CORAL() } else if within { c::INK() } else { c::SUB() });
                if now {
                    // The one that plays: three small bars, which rise and fall gently while it does and the window is in use.
                    let moves = on && system::animations() && ui.input(|i| i.focused);
                    let secs = ui.input(|i| i.time) as f32;
                    if moves {
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(66));
                    }
                    for (k, tall) in [7., 12., 9.].into_iter().enumerate() {
                        let tall: f32 = if moves { tall + 2.5 * (secs * 4.2 + k as f32 * 1.9).sin() } else { tall };
                        p.rect_filled(Rect::from_min_max(pos2(r.right() - 24. + 4. * k as f32, r.center().y + 6. - tall), pos2(r.right() - 21. + 4. * k as f32, r.center().y + 6.)), 1., c::CORAL());
                    }
                }
                if res.clicked() {
                    flip = Some(i);
                }
            }
            if open > 0. {
                ui.add_space(4.);
            }
            }
            if open > 0. {
                let tall = rows.min_rect().height();
                ui.data_mut(|d| d.insert_temp(tall_key, tall));
            }
        }
        // The songs' row: there is more behind it.
        let head = slot(ui, 40.);
        let row = head.shrink2(vec2(0., 2.));
        let songs = hit(ui, row, "songs_open");
        let listed = titled && self.quick.songs_open;
        songs.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, listed, self.tr("En la mezcla", "No aleatório", "In the shuffle")));
        {
            let p = ui.painter();
            p.rect_filled(row, 8., c::haze((12. + 16. * ease_hover(&songs)) as u8));
            txt(p, pos2(row.left() + 10., row.center().y), self.tr("En la mezcla", "No aleatório", "In the shuffle"), face("semibold", 14.), c::TEXT());
            center(p, pos2(row.right() - 16., row.center().y + 1.), if listed { "\u{e70d}" } else { "\u{e70e}" }, icon(8.), c::SUB());
            p.text(pos2(row.right() - 34., row.center().y), Align2::RIGHT_CENTER, format!("{}/{}", wanted.count_ones(), TRACKS.len()), desc(), c::SUB());
        }
        let line = |ui: &mut egui::Ui| {
            let r = slot(ui, 9.);
            ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1., c::haze(22)));
        };
        line(ui);
        // The song.
        let r = slot(ui, 62.);
        let p = ui.painter().clone();
        let (left, right) = (r.left() + 10., r.right() - 10.);
        let (mut step, mut x) = (None, right);
        // (Back is at the left and on at the right in every language, and a song runs from the left.)
        let keys = crate::rtl::mark(&p);
        for (back, glyph, says) in [(false, "\u{e893}", self.tr("Siguiente canción", "Próxima música", "Next song")), (true, "\u{e892}", self.tr("Canción anterior", "Música anterior", "Previous song"))] {
            let at = Rect::from_center_size(pos2(x - 15., r.top() + 18.), vec2(30., 30.));
            let res = hit(ui, at, ("song_step", back)).on_hover_text(says);
            p.rect_filled(at, 8., c::haze((14. + 22. * ease_hover(&res)) as u8));
            center(&p, at.center(), glyph, icon(11.), if playing.is_some() { c::INK() } else { c::DIM() });
            if res.clicked() && playing.is_some() {
                step = Some(back);
            }
            x = at.left() - 6.;
        }
        crate::rtl::keep(&p, keys, Rect::from_min_max(pos2(x + 6., r.top() + 3.), pos2(right, r.top() + 33.)), true);
        let name = playing.map_or("\u{2014}", |(i, ..)| TRACKS[i].name);
        cut(&p, Rect::from_min_max(pos2(left, r.top() + 4.), pos2(x - 6., r.top() + 32.)), Align2::LEFT_CENTER, name, face("semibold", 17.), if on { c::INK() } else { c::SUB() });
        // How far the song is: to look at, not to take hold of. Its bar is the launcher's orange; the level's is white.
        let (at, of) = playing.map_or((0., 0.), |(_, at, of)| (at.min(of), of));
        let time = |s: f32| format!("{}:{:02}", s as u32 / 60, s as u32 % 60);
        let y = r.top() + 49.;
        let run = crate::rtl::mark(&p);
        let from = p.text(pos2(left, y), Align2::LEFT_CENTER, time(at), desc(), c::SUB());
        let to = p.text(pos2(right, y), Align2::RIGHT_CENTER, time(of), desc(), c::SUB());
        let bar = Rect::from_min_max(pos2(from.right() + 12., y - 1.5), pos2(to.left() - 12., y + 1.5));
        p.rect_filled(bar, 1.5, c::FIELD_LINE());
        if of > 0. {
            p.rect_filled(bar.with_max_x(bar.left() + bar.width() * at / of), 1.5, if on { c::CORAL() } else { c::DIM() });
        }
        crate::rtl::keep(&p, run, Rect::from_min_max(pos2(left, y - 9.), pos2(right, y + 9.)), false);
        if playing.is_some() && on {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
        }
        if let (Some(back), Some(audio)) = (step, &self.audio) {
            audio.step(back);
        }
        line(ui);
        // The level, and the speaker that mutes: the slider keeps its place meanwhile.
        let r = slot(ui, 40.);
        let before = self.s.get("music_volume").parse::<f32>().unwrap_or(40.).clamp(0., 100.);
        let mut level = before;
        let mute = Rect::from_center_size(pos2(r.left() + 20., r.center().y), vec2(30., 30.));
        let quiet = hit(ui, mute, "music_mute");
        quiet.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, self.tr("Música", "Música", "Music")));
        let track = Rect::from_min_max(pos2(r.left() + 56., r.center().y - 2.), pos2(r.right() - 78., r.center().y + 2.));
        let res = ui.interact(track.expand2(vec2(8., 12.)), id.with("level"), Sense::click_and_drag());
        if let Some(at) = res.interact_pointer_pos() {
            level = ((at.x - track.left()) / track.width() * 100.).clamp(0., 100.).round();
        }
        let p = ui.painter();
        p.rect_filled(mute, 8., c::haze((if on { 0. } else { 24. } + 22. * ease_hover(&quiet)) as u8));
        speaker_sign(p, mute.center(), on, if on { c::TEXT() } else { c::SUB() });
        let ink = if on { Color32::WHITE } else { c::DIM() };
        let knob = track.left() + track.width() * level / 100.;
        p.rect_filled(track, 2., c::FIELD_LINE());
        p.rect_filled(track.with_max_x(knob), 2., ink);
        p.circle_filled(pos2(knob, track.center().y), 7. + ui.ctx().animate_bool_with_time(id.with("grown"), res.hovered() || res.dragged(), 0.12), ink);
        // The number lights up while the wheel changes it.
        let turned = ui.ctx().data(|d| d.get_temp::<f64>(id.with("turned"))).is_some_and(|t| ui.input(|i| i.time) - t < 0.9);
        let says = if on { format!("{level:.0} %") } else { self.tr("Silenciada", "Sem som", "Muted").to_owned() };
        if turned && on {
            let wide = p.layout_no_wrap(says.clone(), face("semibold", 15.), c::INK()).size().x;
            p.rect_filled(Rect::from_min_max(pos2(r.right() - 10. - wide - 10., r.center().y - 14.), pos2(r.right() - 2., r.center().y + 14.)), 7., c::haze(34));
            p.text(pos2(r.right() - 12., r.center().y), Align2::RIGHT_CENTER, says, face("semibold", 15.), c::INK());
        } else {
            p.text(pos2(r.right() - 10., r.center().y), Align2::RIGHT_CENTER, says, face("semibold", 13.5), if on { c::TEXT() } else { c::SUB() });
        }
        if quiet.clicked() {
            self.turn("music");
        }
        if level != before {
            self.music_level(level);
        }
        if let Some(to) = flip.map(|i| wanted ^ 1 << i).filter(|to| *to != 0) {
            let out: Vec<String> = TRACKS.iter().enumerate().filter(|(n, _)| to & 1 << n == 0).map(|(_, t)| song_key(t.name)).collect();
            self.s.set("music_skip", out.join(" "));
            if let Some(audio) = &self.audio {
                audio.set_songs(to);
            }
        }
        songs.clicked()
    }
    /// The music's level set: heard at once, and raised while the music is muted it is wanted on.
    fn music_level(&mut self, level: f32) {
        self.s.set("music_volume", format!("{level:.0}"));
        if !self.s.on("music") {
            self.turn("music");
        }
        self.set_volume();
    }
    /// The card that stays, in its popout.
    fn sound_pop(&mut self, ui: &mut egui::Ui) {
        if self.music_card(ui, true) {
            self.quick.songs_open = !self.quick.songs_open;
        }
    }
    /// For how many seconds the card has shown by the pointer alone; None where it does not.
    fn music_shown(ctx: &egui::Context) -> Option<f64> {
        let now = ctx.input(|i| i.time);
        ctx.data(|d| d.get_temp::<f64>(egui::Id::unique("vista_volume").with("since"))).map(|t| now - t)
    }
    /// Put away with a press on the speaker: it does not come back until the pointer has left the speaker.
    fn music_away(ctx: &egui::Context) {
        let id = egui::Id::unique("vista_volume");
        ctx.data_mut(|d| {
            d.remove_temp::<f64>(id.with("seen"));
            d.remove_temp::<f64>(id.with("since"));
            d.insert_temp(id.with("away"), true);
        });
    }
    /// The same card while the pointer is on the speaker (`note`, `music`) or on the card, with no name: it comes once the
    /// pointer has rested there as long as for a tooltip, or at once with the wheel, which changes what it shows. It
    /// leaves with the pointer, half a second after, and the strip between the two is part of it. The wheel
    /// on the speaker moves the level, whichever card shows.
    fn volume_slider(&mut self, ui: &egui::Ui, note: Rect, music: &egui::Response) {
        let ctx = ui.ctx().clone();
        let id = egui::Id::unique("vista_volume");
        let now = ctx.input(|i| i.time);
        let mut waits = false;
        if music.hovered() {
            let turned = ctx.input(|i| {
                i.events.iter().find_map(|ev| match ev {
                    egui::Event::MouseWheel { delta, .. } if delta.y != 0. => Some(delta.y.signum()),
                    _ => None,
                })
            });
            if let Some(way) = turned {
                let level = self.s.get("music_volume").parse::<f32>().unwrap_or(40.).clamp(0., 100.);
                self.music_level((level + 5. * way).clamp(0., 100.));
                ctx.data_mut(|d| d.insert_temp(id.with("turned"), now));
                ctx.request_repaint_after(std::time::Duration::from_millis(950));
            }
            // One that only passes over the speaker opens nothing.
            let from = ctx.data_mut(|d| {
                let from = d.get_temp::<f64>(id.with("rests")).unwrap_or(now);
                let from = if turned.is_some() { f64::MIN } else { from };
                d.insert_temp(id.with("rests"), from);
                from
            });
            let left = f64::from(RESTS_FOR) - (now - from);
            waits = left > 0.;
            if waits {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(left + 0.01));
            }
        } else {
            ctx.data_mut(|d| d.remove_temp::<f64>(id.with("rests")));
        }
        // While something stands open the pointer over it is not on this one: put away by its cross, the card that
        // stays would leave this one in its place, to be put away once more.
        if self.quick.pop.is_some() || !self.dialogs.is_empty() {
            ctx.data_mut(|d| {
                d.remove_temp::<f64>(id.with("seen"));
                d.remove_temp::<f64>(id.with("since"));
            });
            return;
        }
        if ctx.data(|d| d.get_temp::<bool>(id.with("away"))).is_some() {
            if music.hovered() {
                return;
            }
            ctx.data_mut(|d| d.remove_temp::<bool>(id.with("away")));
        }
        let Some(room) = self.quick.room else { return };
        let (seen, was): (Option<f64>, Option<Rect>) = ctx.data(|d| (d.get_temp(id.with("seen")), d.get_temp(id.with("card"))));
        // A press beside it puts it away at once, and does what it does there.
        let beside = ctx.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos()).flatten()).is_some_and(|at| !note.contains(at) && was.is_none_or(|card| !card.contains(at)));
        if beside && seen.is_some() {
            ctx.data_mut(|d| {
                d.remove_temp::<f64>(id.with("seen"));
                d.remove_temp::<f64>(id.with("since"));
            });
            ctx.request_repaint();
            return;
        }
        // It stays a few seconds after the pointer has left it, and goes out over the last of them.
        const STAYS: f64 = 3.;
        const OUT: f64 = 0.4;
        let open_was = seen.is_some_and(|t| now - t < STAYS);
        let near = ctx.pointer_latest_pos().is_some_and(|at| was.is_some_and(|card| card.expand(6.).contains(at) || Rect::from_min_max(pos2(note.left(), note.top() - 8.), pos2(card.left(), note.bottom() + 8.)).contains(at)));
        let held = ctx.dragged_id() == Some(id.with("level"));
        // (On its way out it is there already, and stays.)
        let hovered = music.hovered() && (open_was || !waits);
        if hovered || (open_was && near) || held {
            ctx.data_mut(|d| d.insert_temp(id.with("seen"), now));
        } else if !open_was {
            ctx.data_mut(|d| d.remove_temp::<f64>(id.with("since")));
            return;
        }
        if !open_was {
            ctx.data_mut(|d| d.insert_temp(id.with("since"), now));
        }
        let left = seen.map_or(STAYS, |t| STAYS - (now - t));
        let clear = if hovered || (open_was && near) || held { 1. } else { (left / OUT).clamp(0., 1.) as f32 };
        if clear < 1. {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
        // Where the one that stays stands: nothing moves when it is pressed.
        const WIDE: f32 = 420.;
        let at = pos2((room.left() + FROM_PANEL).min(room.right() - 12. - WIDE), room.bottom() - 8.);
        let mut stays = false;
        let shown = egui::Area::new(id).order(egui::Order::Foreground).pivot(Align2::LEFT_BOTTOM).fixed_pos(at).show(&ctx, |ui| {
            let _dark = dark_look();
            pop_frame().inner_margin(egui::Margin::symmetric(10, 10)).show(ui, |ui| {
                ui.set_width(WIDE - 22.);
                ui.set_opacity(clear);
                ui.spacing_mut().item_spacing.y = 2.;
                // As the one that stays, with its name, its pin and its cross: a press keeps it, and changes nothing of it.
                let top = ui.cursor().min;
                stays = self.music_card(ui, true);
                let at = Rect::from_center_size(pos2(top.x + ui.available_width() - 20., top.y + 17.), vec2(28., 28.));
                let res = hit(ui, at, "music_away");
                ui.painter().rect_filled(at, 7., c::haze((22. * ease_hover(&res)) as u8));
                center(ui.painter(), at.center(), "\u{e711}", icon(10.), c::SUB().lerp_to_gamma(c::INK(), ease_hover(&res)));
                if res.clicked() {
                    ui.ctx().data_mut(|d| d.insert_temp(id.with("seen"), now - STAYS));
                }
            });
        });
        ctx.data_mut(|d| d.insert_temp(id.with("card"), shown.response.rect));
        let r = shown.response.rect;
        pop_point(&ctx.layer_painter(shown.response.layer_id), pos2(r.left(), note.center().y.clamp(r.top() + 24., r.bottom() - 24.)), false, clear);
        // The songs are listed in the card that stays.
        if stays {
            self.open_pop(Pop::Sound, self.quick.speaker.unwrap_or(note));
            // (It is there already, as this one: it does not come in again.)
            (self.quick.pop_at, self.quick.dim_at) = (Some((Pop::Sound, now - 1.)), Some(now - 1.));
            self.quick.songs_open = true;
        }
    }
    /// The coast with the car, which is all of Home, clear from edge to edge. It moves
    /// only while this window is the one in use (or has just opened, or the player wants it to go on behind others)
    /// and no game runs: otherwise it is a still picture,
    /// and nothing is drawn for it.
    fn coast(&mut self, ui: &egui::Ui, r: Rect) {
        // As much of the picture as the page has room for: the whole car.
        let framing = lumegx_hero::Framing::Cover { focus: vec2(0.75, 0.62) };
        // Its own shading off: nothing stands on it that needs any.
        let scrims = lumegx_hero::Scrims { background: c::PAGE(), ..lumegx_hero::Scrims::NONE };
        // (And only while its live scenes are on: off, the picture stands still.)
        // Just opened, it moves in any case for half a minute: a window that opens behind another, or before
        // Windows gives it the keyboard, is not one left alone.
        let live = self.scenes_go_on(ui.ctx());
        // (Round New Year with fireworks, in every theme: eve.rs.)
        let Some(night) = self.eve_coast(ui, r, framing, scrims, live) else {
            self.quick.home_art = None;
            return;
        };
        // For the glass's curved sides: the picture and where it lies.
        self.quick.home_art = if night { with_new_year(|n| n.home_picture(r)).flatten() } else { self.hero.as_ref().and_then(|h| h.as_ref()?.picture(r)) };
        self.quick.home_art = self.quick.home_art.map(|(art, whole)| (art, crate::rtl::behind(ui.ctx(), whole, r)));
    }
    /// Whether the live scenes move now. (What is asked here is known already: no look at the PC for it.)
    fn scenes_go_on(&self, ctx: &egui::Context) -> bool {
        let seen = ctx.input(|i| i.focused || i.time < 30. || !self.s.on("scenes_pause") && i.viewport().minimized != Some(true));
        seen && self.game_rx.is_none() && !self.game_was_running && self.s.on("live_scenes")
    }
    /// The scene that another theme or paint took the place of, fading out over the new one.
    fn old_scene(&mut self, ui: &egui::Ui, r: Rect) {
        let (Some((old, at, secs)), Some((_, whole))) = (&self.sky.old, self.quick.home_art) else { return };
        let left = 1. - blend(since(ui.ctx(), *at, *secs));
        let whole = crate::rtl::behind(ui.ctx(), whole, r);
        if left > 0. {
            ui.painter().image(old.id(), r, seen_through(whole, r), Color32::WHITE.gamma_multiply(left));
        } else {
            self.sky.old = None;
        }
    }
    /// The coast by day; false were its art not there (it is built in).
    fn day(&mut self, ui: &egui::Ui, r: Rect, framing: lumegx_hero::Framing, scrims: lumegx_hero::Scrims) -> bool {
        let scene = self.hero.get_or_insert_with(|| {
            let mut scene = lumegx_hero::HeroScene::coast().ok()?;
            // The car idles a little more visibly: thicker exhaust wisps and more heat shimmer.
            (scene.tuning.smoke, scene.tuning.heat) = (1.5, 3.2);
            scene.framing = framing;
            Some(scene)
        });
        let Some(scene) = scene else { return false };
        scene.scrims = scrims;
        // Its own motion is made for the first coast painting: palms, clouds, water and road bend where they are
        // there. The live scenes bring theirs, so it stands still.
        scene.set_motion(false, ui.ctx());
        scene.paint(ui, r);
        true
    }
    /// Home: the coast, and nothing on it but one thing at a time the launcher has to ask or offer, over
    /// its top. (Whether the game can start is said on the bar, the pins are on the side panel.)
    fn home(&mut self, ui: &mut egui::Ui) {
        let view = ui.max_rect();
        // The painting is not the page's words: it does not fade out as the menus change their look.
        let seen = ui.opacity();
        ui.set_opacity(1.);
        let from = crate::rtl::mark(ui.painter());
        self.coast(ui, on_glass(view));
        self.old_scene(ui, on_glass(view));
        crate::rtl::keep(ui.painter(), from, on_glass(view), false);
        ui.set_opacity(seen);
        // The logs' question waits until LumeGX is there and the game's folder is known; then the launcher's own update.
        let asks = self.notice && !matches!(self.lacking(), Some(Lack::Layer | Lack::Folder(..))) && !self.told_by_files();
        let wide = (view.width() - 48.).min(1040.);
        let at = |tall: f32| area(view.center().x - wide / 2., view.top() + 14., wide, tall);
        if asks {
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(at(200.)));
            self.logs_card(&mut ui, wide);
        } else if let Some(release) = self.launcher_offer() {
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(at(44.)));
            self.launcher_card(&mut ui, wide.min(560.), &release);
        }
    }
    /// How LUME comes on in the opening: the letters fill with the sun's light from inside, like a
    /// lamp warming up. Sweep and Catch are the other takes.
    const LUME_TAKE: lumegx_hero::light::Take = lumegx_hero::light::Take::Within;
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
            // Once a New Year, a longer opening with its own sound; the songs wait for its end.
            let seen = self.root.dir.join("LumeVista.newyear");
            let due = new_year::splash_due(&seen);
            let opening = new_year::opening(due, new_year::greeting_year());
            NEW_YEAR_SHORT.set(opening == new_year::Opening::Short);
            let due = due.filter(|_| opening == new_year::Opening::Surprise);
            if let Some(year) = due {
                let _ = new_year::mark_shown(&seen, year);
            }
            NEW_YEAR_SPLASH.set(due.is_some());
            let (intro, music) = (intro_gain(&self.s), music_gain(&self.s));
            let mut audio = if due.is_some() {
                let songs_at = std::time::Duration::from_secs_f32(new_year::LIFT);
                // (Its own begins with the launch sound; the songs wait for the longer opening's end.)
                crate::launcher_audio::LauncherAudio::start_with(new_year::INTRO_OGG, songs_at, intro, music, songs_wanted(&self.s))
            } else {
                crate::launcher_audio::LauncherAudio::start(intro, music, songs_wanted(&self.s))
            };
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
        let greet = NEW_YEAR_SPLASH.get();
        let (lift, end) = if greet { (new_year::LIFT, new_year::END) } else { (LIFT, END) };
        if t >= end || skip {
            self.intro_done = true;
            self.quick.sweep = Some(now + 0.15);
            if greet && t < lift && let Some(audio) = self.audio.as_mut() {
                audio.skip_intro();
            }
            return false;
        }
        let smooth = |x: f32| {
            let x = x.clamp(0., 1.);
            x * x * (3. - 2. * x)
        };
        let enter = smooth(t / IN);
        let stay = 1. - smooth((t - lift) / (end - lift));
        let screen = ctx.content_rect();
        // The dark is painted outside the Area: an Area's first frame is only measured, and it fades in after.
        let mut dark = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("vista_veil")));
        if CASE.get().is_some() {
            dark.set_clip_rect(window_rect(ctx));
        }
        // The logo's sun is the one light in the dark (lumegx_hero::light), in both openings: from its
        // turn on, the New Year's splash says where its sun is and how strong.
        let mut sun = None;
        let greeting = lumegx_hero::new_year_greetings::of(self.lang.code());
        egui::Area::new(egui::Id::unique("vista_intro"))
            .fade_in(false)
            .order(egui::Order::Tooltip)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (r, _) = ui.allocate_exact_size(screen.size(), Sense::click());
                // Nothing of it goes out into a rounded window's margin.
                if CASE.get().is_some() {
                    ui.set_clip_rect(window_rect(ui.ctx()));
                }
                let _ = r;
                // (All of it keeps its left and right: a name, and a light that comes from its sun.)
                let from = crate::rtl::mark(ui.painter());
                // It opens as always; then the name tips up, and GX pops off.
                if greet && t >= new_year::TURN {
                    sun = with_new_year(|n| {
                        n.greet_in(greeting);
                        n.paint_splash(ui.painter(), screen, t)
                    });
                    crate::rtl::keep(ui.painter(), from, screen, false);
                    return;
                }
                let size = (screen.width() * 0.07).clamp(40., 84.);
                // After the surprise, until the season ends: the everyday opening with a few small
                // fireworks behind the logo and the greeting under it (new_year_short.rs).
                let short = !greet && NEW_YEAR_SHORT.get();
                if short {
                    with_new_year(|n| n.paint_short_behind(ui.painter(), screen, t));
                }
                let band = egui::Rect::from_center_size(
                    screen.center() + egui::vec2(0., (1. - enter) * 16.),
                    egui::vec2(screen.width(), size * 1.6),
                );
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(band)
                        .layout(egui::Layout::top_down(egui::Align::Center)),
                    |ui| {
                        // The logo stays while the dark opens round it, and is gone before the end.
                        ui.set_opacity(enter * (1. - smooth((t - lift) / (0.62 * (end - lift)))));
                        let res = lumegx_hero::LgxLogo::new("intro")
                            .sunlight(t - OPEN)
                            .lume(Self::LUME_TAKE)
                            .style(lumegx_hero::LogoStyle::EclipseToSun)
                            .font_size(size)
                            .fixed_width(false)
                            .trigger(lumegx_hero::Trigger::Manual(t >= OPEN))
                            .show(ui);
                        // (the logo's icon is 1.52 times its font size, at its left)
                        sun = Some((egui::pos2(res.rect.left() + size * 1.52 * 0.5, res.rect.center().y), lumegx_hero::Sunlight::at(t - OPEN).power * enter));
                    },
                );
                if short {
                    with_new_year(|n| {
                        n.greet_in(greeting);
                        n.paint_short_front(ui.painter(), screen, t)
                    });
                }
                crate::rtl::keep(ui.painter(), from, screen, false);
            });
        let from = crate::rtl::mark(&dark);
        match sun {
            // The dark, lit by the sun; at the lift it opens outward from the sun.
            Some((sun, light)) => {
                let (win, round) = if CASE.get().is_some() { (window_rect(ctx), ROUND) } else { (screen, 0.) };
                let open_q = {
                    let x = ((t - lift) / (end - lift)).clamp(0., 1.);
                    1. - (1. - x) * (1. - x)
                };
                lumegx_hero::light::dawn(&dark, win, round, sun, light, open_q, c::PAGE(), |page| veil(&dark, screen, page));
            }
            None => veil(&dark, screen, c::PAGE().gamma_multiply(stay)),
        }
        crate::rtl::keep(&dark, from, screen, false);
        ctx.request_repaint();
        true
    }
    /// What there is to update to, in a few words each: the game's first, then the launcher's.
    fn offers(&self) -> Vec<String> {
        let word = self.tr("disponible", "disponível", "available");
        let mut out = Vec::new();
        if let Check::New(r) = &self.check {
            out.push(format!("{} {word}", r.version_text()));
        }
        if let Some(r) = self.own_update() {
            out.push(format!("{} {} {word}", self.launcher_word(), r.version_text()));
        }
        out
    }
    /// The launcher's own update, while Home has not been told to put it away.
    fn launcher_offer(&self) -> Option<Release> {
        self.own_update()
            .filter(|r| r.ready && self.s.get("launcher_told") != r.tag && !self.updating())
            .cloned()
    }
    /// Home's line for it: it takes little room, updates with one press and goes with another. (A
    /// game's update is a dialog once; the launcher's never is.)
    fn launcher_card(&mut self, ui: &mut egui::Ui, wide: f32, r: &Release) {
        let p = ui.painter().clone();
        let card = Rect::from_center_size(slot(ui, 44.).center(), vec2(wide, 44.));
        p.rect_filled(card, 10., c::CARD());
        p.rect_stroke(card, 10., Stroke::new(1., c::CARD_LINE()), StrokeKind::Inside);
        let cy = card.center().y;
        center(&p, pos2(card.left() + 22., cy), "\u{e895}", icon(14.), c::CORAL());
        let close = area(card.right() - 37., cy - 15., 30., 30.);
        let go = area(close.left() - 6. - 122., cy - 15., 122., 30.);
        fit(
            &p,
            area(card.left() + 42., cy - 15., go.left() - 10. - (card.left() + 42.), 30.),
            Align2::LEFT_CENTER,
            &format!("{}   {}   \u{2192}   {}", self.launcher_word(), update::VISTA, r.version_text()),
            body(),
            c::INK(),
        );
        let (yes, no) = (hit(ui, go, "launcher_update"), hit(ui, close, "launcher_later"));
        p.rect_filled(go, 8., c::ACCENT().lerp_to_gamma(c::ACCENT_HOVER(), ease_hover(&yes)));
        fit(&p, go.shrink(6.), Align2::CENTER_CENTER, self.tr("Actualizar ahora", "Atualizar agora", "Update now"), face("semibold", 12.5), c::WHITE);
        p.rect_filled(close, 8., c::FIELD().lerp_to_gamma(c::FIELD_HOVER(), ease_hover(&no)));
        center(&p, close.center(), "\u{e711}", icon(10.), c::TEXT());
        if yes.clicked() {
            self.page = 0;
            self.begin_update(r.clone(), false);
        }
        if no.clicked() {
            self.s.set("launcher_told", r.tag.clone());
        }
    }
    /// The card that asks the player about automated logs: a heart, a thank you, why the logs
    /// help and what is in them, and "Yes" or "Opt out". It comes back at each open until one
    /// is clicked, and only "Yes" sends anything. It stands above Home's page, and covers nothing.
    fn logs_card(&mut self, ui: &mut egui::Ui, wide: f32) {
        let p = ui.painter().clone();
        let narrow = wide < 620.;
        let words = p.layout(self.t("logs_notice").to_owned(), body(), c::TEXT(), if narrow { wide - 70. } else { wide - 58. - 300. });
        let height = if narrow { words.size().y + 62. + 46. } else { (words.size().y + 62.).max(84.) };
        let top = ui.max_rect().top();
        let r = Rect::from_min_size(pos2(ui.max_rect().center().x - wide / 2., top), vec2(wide, height));
        ui.allocate_rect(r, Sense::hover());
        p.rect_filled(r, 14., c::CARD());
        p.rect_stroke(r, 14., Stroke::new(1., c::CARD_LINE()), StrokeKind::Inside);
        let x = r.left() + 52.;
        heart(&p, pos2(r.left() + 30., r.top() + 27.), 15., c::CORAL());
        p.text(pos2(x, r.top() + 26.), Align2::LEFT_CENTER, self.t("logs_thanks"), face("semibold", 16.), c::INK());
        p.galley(pos2(x, r.top() + 46.), words, c::TEXT());
        // Its two answers side by side.
        let yes = if narrow { area(r.right() - 146., r.bottom() - 46., 128., 34.) } else { area(r.right() - 146., r.center().y - 17., 128., 34.) };
        let out = yes.translate(vec2(-136., 0.));
        let ok = hit(ui, yes, "logs_yes");
        let opt = hit(ui, out, "logs_opt_out");
        p.rect_filled(yes, 8., c::FIELD_HOVER().lerp_to_gamma(c::FIELD_LINE(), ease_hover(&ok)));
        fit(&p, yes.shrink(6.), Align2::CENTER_CENTER, self.t("b_yes"), face("semibold", 13.), c::INK());
        p.rect_filled(out, 8., c::FIELD().lerp_to_gamma(c::FIELD_HOVER(), ease_hover(&opt)));
        p.rect_stroke(out, 8., Stroke::new(1., c::FIELD_LINE()), StrokeKind::Inside);
        fit(&p, out.shrink(6.), Align2::CENTER_CENTER, self.t("b_opt_out"), face("semibold", 13.), c::INK());
        if ok.clicked() {
            self.answer_logs(true);
        }
        if opt.clicked() {
            self.answer_logs(false);
        }
    }
    fn shell(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        language_fonts(ctx, self.lang.code());
        crate::rtl::set(ctx, self.lang.rtl());
        if !self.editing() {
            self.deck.leave_editor();
        }
        self.highlights.visit(&self.root.dir, self.page);
        self.skin(ctx);
        let case = self.case(ctx, ui.max_rect());
        CASE.set(case.round.then_some(case));
        self.follow_sky(ctx, case.glass());
        // A rounded window has its own shadow, in its margin: Windows' would go round the margin.
        if self.quick.see_through && self.quick.own_shadow != Some(case.round) {
            if system_frame(!case.round) {
                self.quick.own_shadow = Some(case.round);
            } else {
                ctx.request_repaint();
            }
        }
        ui.scope_builder(egui::UiBuilder::new().max_rect(case.win), |ui| self.shell_in(ui, ctx, case));
    }
    /// The window itself, at `case.win`: a rounded one stands inside its shadow's margin, and is
    /// taken hold of to resize a little outside its edge too.
    fn shell_in(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, case: Case) {
        let outer = case.win;
        if !ctx.input(|i| i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false))
            && let Some(pt) = ctx.pointer_hover_pos().filter(|pt| outer.expand(8.).contains(*pt))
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
        let before = self.s.clone();
        self.quick.brought.clear();
        GLASS.set(None);
        let (bar, page, glass) = (case.bottom, case.page(), case.glass());
        // Under it all a rounded window's shadow; behind every page but Home, the sunset out of
        // focus; then the bars' leather.
        let under = ui.painter().clone();
        if case.round {
            Skin::shadow(&under, outer);
        } else {
            under.rect_filled(outer, 0., c::BASE());
        }
        under.rect_filled(glass.expand2(vec2(0., if case.round { ROUND_IN } else { 0. })), 0., c::PAGE());
        let page_was = self.page;
        // A page comes in over a moment, from the side its tab is on; Home's picture goes out of focus behind the first
        // one, and comes back into it.
        let now = ctx.input(|i| i.time);
        let (was, at, from) = self.quick.page_at.unwrap_or((self.page, f64::MIN, self.page));
        // (A picture's time in already: the first one is not an empty page.)
        let (at, from) = if was == self.page { (at, from) } else { (now - 1. / 60., was) };
        self.quick.page_at = Some((self.page, at, from));
        let come = settle(since(ctx, at, 0.18));
        let aside = 16. * (1. - come) * if tab_of(self.page) < tab_of(from) { -1. } else { 1. };
        // By whole pixels of the screen: words are set on the pixel and lines are not, so a page between two
        // pixels has its words a little off its lines, another way in each picture, and that shows as a tremble.
        let aside = (aside * ctx.pixels_per_point()).round() / ctx.pixels_per_point();
        let blur = if (from == 6) == (self.page == 6) { 1. } else { blend(since(ctx, at, 0.26)) };
        let frost = if self.page != 6 { self.backdrop(&under, case) } else { None };
        if frost.is_some() && blur < 1. && let Some((art, whole)) = self.quick.home_art {
            under.image(art, glass, seen_through(whole, glass), Color32::WHITE.gamma_multiply(1. - blur));
        }
        if let Some(skin) = self.worn() {
            // The side panel lies on the glass and comes from under the leather.
            let dash = self.sky.dash(ctx);
            skin.plate(&under, case, self.sky.panel_light(), dash.as_ref());
            skin.bars(&under, case, c::BASE(), dash.as_ref(), self.sky.u);
        }
        egui::Panel::top("vista_header")
            .show_separator_line(false)
            .exact_size(case.top)
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.topbar(ui, ctx));
        egui::Panel::bottom("vista_status")
            .show_separator_line(false)
            .exact_size(bar)
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.bottom(ui));
        egui::Panel::left("vista_side")
            .show_separator_line(false)
            .exact_size(case.side)
            .resizable(false)
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.side(ui, case));
        GLASS.set(frost);
        let content = case.content();
        (self.quick.pressed, self.quick.pressed_in) = (None, None);
        // The page keeps to its glass, and its scroll bar clear of where the glass curves.
        ui.set_clip_rect(ui.clip_rect().intersect(Rect::from_x_y_ranges(content.x_range(), outer.y_range())));
        self.page_begins(ui);
        if case.round {
            ui.spacing_mut().scroll.bar_outer_margin = CURVE;
        }
        if self.page == 7 {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ui, |ui| {
                    let at = column(ui.max_rect()).translate(vec2(aside, 0.));
                    ui.set_opacity(come);
                    ui.scope_builder(egui::UiBuilder::new().max_rect(at), |ui| self.news(ui));
                });
        } else if self.page == 6 {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ui, |ui| {
                    self.home(ui);
                    if blur < 1. {
                        let mut p = ui.painter().clone();
                        p.set_opacity(1. - blur);
                        let _ = self.backdrop(&p, case);
                    }
                });
        } else {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt(("settings", self.page))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let full = ui.available_width();
                            let wide = (full - if case.round { 62. } else { 52. }).min(page_width(self.page));
                            let at = ui.cursor().min + vec2((full - wide) / 2. + aside, 12.);
                            ui.scope_builder(egui::UiBuilder::new().max_rect(Rect::from_min_size(at, vec2(wide, 100.))), |ui| {
                                    ui.set_width(wide);
                                    if come < 1. {
                                        ui.set_opacity(come);
                                    }
                                    match self.page {
                                        0 => self.page_game(ui),
                                        2 => self.page_quality(ui),
                                        3 => self.page_controls(ui),
                                        TROPHIES => self.trophies_page(ui),
                                        _ => self.page_tools(ui),
                                    }
                                    // Room under the last row: it scrolls clear of a notice.
                                    ui.add_space(56.);
                                    ui.add_space(17.);
                                });
                        });
                });
        }
        // Another page was opened in this frame: what lies behind it was drawn for the old one, and it stands in its
        // place already, to come in from the side only from the next one on. Drawn once more before it shows, it
        // neither blinks nor jumps.
        if self.page != page_was {
            ctx.request_discard("another page");
        }
        self.page_done(ui);
        if case.side > 0. {
            Skin::plate_shadow(ui.painter(), case);
        }
        bar_shadow(ui.painter(), glass, true);
        bar_shadow(ui.painter(), glass, false);
        if case.round && let Some(skin) = self.worn() {
            let behind = if self.page == 6 {
                self.quick.home_art.map(|(art, whole)| Behind { art, whole, home: true })
            } else {
                Some(Behind { art: skin.far.id(), whole: sunset_at(page), home: false })
            };
            if let Some(behind) = behind {
                skin.curve(ui.painter(), case, behind, LOOK.get().filter(|_| !behind.home).map_or(c::PAGE(), |l| l.veil()));
            }
        }
        // What opens over the page has its look.
        let look = page_look();
        let asked = ctx.animate_bool_with_time(egui::Id::unique("question_dim"), self.quick.pop.is_none() && !self.dialogs.is_empty(), span(0.12));
        // What stands open has the page to itself: it steps back, but for the row it came from. (Not
        // for the time of day: the scene is what is being chosen.)
        if self.quick.pop == Some(Pop::Sky) {
        } else if self.quick.pop.is_some() {
            let keep = self.quick.anchor.filter(|r| self.pop_shape().sharp && content.contains(r.center()));
            let come = self.page_back(ctx);
            self.dim_page(ui.painter(), content, keep, come);
            (self.quick.leaving.dim, self.quick.leaving.keep, self.quick.leaving.bars) = (come, keep, false);
        } else if let Some(d) = self.dialogs.front() {
            // A question the same way; the bars wait for its answer too.
            let keep = d.from.filter(|(on, r)| *on == self.page && content.contains(r.center())).map(|(_, r)| r);
            self.dim_page(ui.painter(), content, keep, asked);
            (self.quick.leaving.dim, self.quick.leaving.keep, self.quick.leaving.bars) = (asked, keep, true);
            for part in [outer.with_max_y(content.top()), outer.with_min_y(content.bottom()), Rect::from_x_y_ranges(outer.left()..=content.left(), content.y_range()), Rect::from_x_y_ranges(content.right()..=outer.right(), content.y_range())] {
                veil(&under.with_clip_rect(part), outer, Color32::from_black_alpha((64. * asked) as u8));
            }
        } else {
            self.lift(ctx, ui.painter(), content, &under, outer);
        }
        GLASS.set(None);
        // One gone to is lit once.
        let now = ctx.input(|i| i.time);
        if self.quick.flash.as_ref().is_some_and(|(_, since)| since.get().is_some_and(|t| now - t > 1.6)) {
            self.quick.flash = None;
        }
        if self.quick.seen_page.replace(self.page).is_some_and(|was| was != self.page) {
            // Another page: the offer to take a change back stays with the page it was made on
            // (Ctrl+Z still does it), and what was open over that page is put away.
            (self.quick.undo, self.quick.redo) = (None, None);
            if matches!(self.quick.pop, Some(Pop::Choices(_) | Pop::More(_) | Pop::State | Pop::Pad | Pop::Keys | Pop::Trophy | Pop::Steam)) {
                self.close_pop();
            }
        }
        let room = content.with_max_x(page.right() - if case.round { TUCK + CURVE - 12. } else { 0. });
        self.quick.room = Some(room);
        self.notices(ctx, room);
        self.show_pop(ctx, room);
        let open = self.quick.pop.is_some() || !self.dialogs.is_empty();
        self.leave(ctx, open);
        self.reader(ctx);
        self.notes_asked(ctx);
        drop(look);
        self.watch_changes(before, now);
    }
}



#[cfg(test)]
mod sound {
    use super::*;

    #[test]
    fn the_intro_sound_goes_by_the_music_switch_and_slider_and_never_over_its_top() {
        let gain = |ini: &str| intro_gain(&Settings::parse(ini));
        for (ini, want) in [
            ("music_volume = 100\n", 0.22),
            ("music_volume = 900\n", 0.22),
            ("music_volume = 100\nmusic_cap = 100\n", 0.22),
            ("music_volume = 50\n", 0.11),
            ("music_volume = 0\n", 0.),
            ("music = off\nmusic_volume = 100\n", 0.),
        ] {
            assert!((gain(ini) - want).abs() < 1e-6, "{ini}: {}", gain(ini));
        }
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
        let text = |s: egui::epaint::ClippedShape| match s.shape {
            // What is scrolled out of sight is not on it.
            egui::Shape::Text(t) if s.clip_rect.contains(t.visual_bounding_rect().center()) => Some((t.galley.text().to_owned(), t.visual_bounding_rect())),
            _ => None,
        };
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
    fn every_page_is_reached_by_clicks_from_the_tabs() {
        let (mut app, ctx, dir) = app("reach");
        for size in [[1440., 900.], [1160., 736.], [960., 560.]] {
            let mut seen = std::collections::BTreeSet::new();
            for (i, pages) in TABS.iter().enumerate() {
                let name = app.tab_name(i);
                press(&mut app, &ctx, size, name, 0., 64.);
                assert_eq!((app.page, pages.len()), (pages[0], 1), "{name}");
                seen.insert(app.page);
            }
            // Game, Graphics, Controls, Tools, Home, Community, Achievements.
            assert_eq!(seen.into_iter().collect::<Vec<_>>(), [0, 2, 3, 5, 6, 7, TROPHIES]);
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
        let mut seen: Vec<usize> = (0..7).map(|_| key(&mut app, egui::Key::PageDown)).collect();
        assert_eq!(app.page, start, "round again");
        assert_eq!(key(&mut app, egui::Key::PageUp), seen[5]);
        seen.sort_unstable();
        assert_eq!(seen, [0, 2, 3, 5, 6, 7, TROPHIES]);
        let tabs = [egui::Key::Num1, egui::Key::Num2, egui::Key::Num3, egui::Key::Num4, egui::Key::Num5, egui::Key::Num6, egui::Key::Num7].map(|k| key(&mut app, k));
        assert_eq!(tabs, TABS.map(|pages| pages[0]));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// With something missing, PLAY's place and the warning beside it both lead to what puts it
    /// right, from any page; the warning is none while the game runs.
    #[test]
    fn play_leads_to_what_is_missing() {
        let (mut app, ctx, dir) = app("lack");
        let size = [960., 560.];
        assert_eq!(app.lacking(), Some(Lack::Layer));
        for (page, button) in [(6, "UPDATE CENTER"), (0, "UPDATE CENTER"), (3, "LumeGX not found")] {
            app.page = page;
            press(&mut app, &ctx, size, button, 560. - bar_height(560.), 560.);
            assert_eq!(app.page, 0, "{button}");
        }
        // What it starts, at its other side: nothing that is off or left to the game.
        app.s.set("frame_generation", "off");
        app.s.set("resolution", "default");
        let [first, second] = app.play_rows();
        assert_eq!((first.len(), second.len()), (2, 2), "{first:?} {second:?}");
        assert_eq!(first[0], app.preset_name());
        app.s.set("frame_generation", "fsr");
        app.s.set("resolution", "2560x1440");
        assert_eq!(app.play_rows().map(|r| r.len()), [3, 3]);
        // In a release's folder it is fetched at once, as by its row in Components.
        app.root.packaged = true;
        for button in ["GET IT", "LumeGX not found"] {
            app.check = Check::Checking(channel().1);
            app.page = 3;
            press(&mut app, &ctx, size, button, 560. - bar_height(560.), 560.);
            assert!(std::mem::take(&mut app.hub.layer_wanted), "{button}");
        }
        app.root.packaged = false;
        app.game_was_running = true;
        app.page = 3;
        press(&mut app, &ctx, size, "The game is running", 560. - bar_height(560.), 560.);
        assert_eq!(app.page, 0, "only the Game page");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// In the smallest window a key or a button is changed without scrolling.
    #[test]
    fn a_binding_is_changed_above_the_fold() {
        let (mut app, ctx, dir) = app("fold");
        for device in 0..3 {
            app.close_pop();
            app.open_editor(device == 2, Rect::NOTHING);
            app.deck.open_on(&dir, &app.s, device);
            frame(&mut app, &ctx, [960., 560.], vec![]);
            let there = frame(&mut app, &ctx, [960., 560.], vec![]);
            let row = there.iter().find(|(t, _)| t == "Assign action").unwrap_or_else(|| panic!("{device}: {there:?}")).1;
            assert!(row.bottom() < 560. - bar_height(560.), "{device}: {row:?}");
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
        for (upscaler, sharpening, fsr) in [("game taa", false, false), ("taa native", false, false), ("dlss quality", true, false), ("fsr quality", true, true)] {
            app.s.set("upscaler", upscaler);
            for _ in 0..3 {
                frame(&mut app, &ctx, [1160., 1600.], vec![]);
            }
            let there = frame(&mut app, &ctx, [1160., 1600.], vec![]);
            let has = |name: &str| there.iter().any(|(t, _)| t == name);
            assert_eq!((has("Sharpening"), has("FSR version")), (sharpening, fsr), "{upscaler}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The question about logs stands on Home's picture alone: clear of the side panel and of the bars, whole.
    #[test]
    fn homes_notices_cover_nothing() {
        let (mut app, ctx, dir) = app("notices");
        app.notice = true;
        // (It waits until LumeGX and the game are there.)
        frame(&mut app, &ctx, [1160., 736.], vec![]);
        assert!(!frame(&mut app, &ctx, [1160., 736.], vec![]).iter().any(|(t, _)| t == app.t("logs_notice")));
        app.root.layer = Some(paths::Layer { exe: dir.join("bin/larp.exe"), bin: dir.join("bin"), replace: None, home: dir.clone() });
        app.display_files_for_test().game = GameExe::Ok;
        for size in [[1440., 900.], [1160., 736.], [960., 560.]] {
            frame(&mut app, &ctx, size, vec![]);
            let there = frame(&mut app, &ctx, size, vec![]);
            for words in [app.t("logs_notice"), app.t("logs_thanks"), app.t("b_yes"), app.t("b_opt_out")] {
                let r = there.iter().find(|(t, _)| t == words).unwrap_or_else(|| panic!("{words}: {there:?}")).1;
                assert!(r.left() > side_width(size[0]) && r.right() < size[0], "{size:?} {r:?}");
                assert!(r.top() > top_height(size[1]) && r.bottom() < size[1] - bar_height(size[1]), "{size:?} {r:?}");
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// In every language and at the smallest window, the tabs stand clear of each other.
    #[test]
    fn the_tabs_have_room_in_every_language() {
        let (mut app, ctx, dir) = app("room");
        app.page = 0;
        for lang in LANGS {
            app.lang = lang;
            frame(&mut app, &ctx, [960., 560.], vec![]);
            let there = frame(&mut app, &ctx, [960., 560.], vec![]);
            let names: Vec<String> = (0..TABS.len()).map(|i| app.tab_name(i).to_owned()).collect();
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

    /// PLAY is in the bottom bar of every page, always in the same place, and not in the top one; in every language what stands beside
    /// it keeps clear of it and is not cut, whatever it has to say.
    #[test]
    fn play_stays_in_the_middle_of_the_bottom_bar() {
        let (mut app, ctx, dir) = app("bar");
        app.hw = Some(crate::system::Hardware { gpu: "NVIDIA GeForce RTX 4070 Ti SUPER".into(), vram_gb: 16., screen_w: 2560, screen_h: 1440, ram_gb: 32., cpu_name: Some("AMD Ryzen 7 7800X3D 8-Core Processor".into()), card_asked: true, card_refused: false, driver: None, refused: vec![], too_old: None });
        for size in [[960., 560.], [1160., 736.], [1440., 900.], [1920., 1080.]] {
            for lang in LANGS {
                app.lang = lang;
                for running in [false, true] {
                    app.game_was_running = running;
                    // (PLAY's word has changed by then.)
                    for _ in 0..24 {
                        frame(&mut app, &ctx, size, vec![]);
                    }
                    for page in TABS.iter().flat_map(|pages| pages.iter()) {
                        app.page = *page;
                        frame(&mut app, &ctx, size, vec![]);
                        let there = frame(&mut app, &ctx, size, vec![]);
                        let name = capitals(if running { app.tr("En marcha", "Em execução", "Running") } else { app.lack_button(Lack::Layer) });
                        let of: Vec<Rect> = there.iter().filter(|(t, r)| *t == name && !(64. ..size[1] - bar_height(size[1])).contains(&r.center().y)).map(|(_, r)| *r).collect();
                        assert_eq!(of.len(), 1, "{lang:?} {page}");
                        // Under the bar's seam: three points below the bar's own middle. (Its sign is beside its word.)
                        let off = of[0].center() - pos2(size[0] / 2., size[1] - bar_height(size[1]) / 2. + 3.);
                        assert!(off.x.abs() < 18. && off.y.abs() < 6., "{lang:?} {page} {of:?}");
                        let (left, right) = (size[0] / 2. - 110., size[0] / 2. + 110.);
                        let beside: Vec<_> = there.iter().filter(|(t, r)| *t != name && r.center().y > size[1] - bar_height(size[1])).collect();
                        assert!(beside.len() >= 3, "{beside:?}");
                        for (text, r) in beside {
                            assert!(r.left() >= 0. && r.right() <= size[0] && r.bottom() <= size[1], "{lang:?} {text} {r:?}");
                            assert!(r.right() + 10. < left || r.left() > right + 10., "{lang:?} {text} {r:?}");
                        }
                    }
                }
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The light beside PLAY: red with what is missing, yellow with what a start asks about, green else;
    /// and PLAY's place has the button for what is missing.
    #[test]
    fn the_light_says_whether_it_will_start() {
        let (mut app, ctx, dir) = app("light");
        std::fs::create_dir_all(dir.join("bin/D3D12")).unwrap();
        std::fs::write(dir.join("bin/larp.exe"), b"test").unwrap();
        app.root = Root::at(&dir);
        use pccheck::{Checker, Color, Lead, LineKind, Reason, samples};
        let now = |app: &App| {
            let l = app.start_state();
            (l.color, l.reason)
        };
        assert_eq!(app.lacking(), Some(Lack::Folder(GameExe::Missing)));
        assert_eq!(now(&app), (Color::Red, Reason::NoFolder));
        app.lang = Lang::En;
        let size = [1440., 900.];
        frame(&mut app, &ctx, size, vec![]);
        let there = frame(&mut app, &ctx, size, vec![]);
        assert!(there.iter().any(|(t, _)| t == "CHOOSE FOLDER") && there.iter().any(|(t, _)| t == "Choose the game folder to start"), "{there:?}");
        let game = dir.join("game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::File::create(game.join(paths::GAME_EXE)).unwrap().set_len(1 << 20).unwrap();
        app.s.set("upscaler", "game taa");
        let folder = game.display().to_string();
        app.s.set("game_dir", &folder);
        app.refresh_components();
        assert_eq!(now(&app), (Color::Red, Reason::NoAgility));
        // As if that and the memory were there.
        let whole = |s: &mut pccheck::Start| (s.has_agility, s.little_memory) = (true, false);
        app.pretend_start(whole);
        assert_eq!(now(&app), (Color::Gray, Reason::Checking));
        let check = |app: &mut App, change: &dyn Fn(&mut pccheck::Readings)| {
            app.quick.pc.checker = Checker::holding(samples::with(|r| {
                r.game_dir = folder.clone();
                change(r);
            }));
        };
        check(&mut app, &|r| r.files_bad = "mark".into());
        assert_eq!((now(&app), app.start_state().lead), ((Color::Yellow, Reason::GameFiles), Some(Lead::Files)));
        // Started with all the same: not brought up again.
        app.s.set("files_seen", "mark");
        app.pretend_start(whole);
        assert_eq!(now(&app), (Color::Green, Reason::Ready));
        check(&mut app, &|r| r.page_file = Some(samples::file(15.9, 2., &[])));
        assert_eq!((now(&app), app.start_state().lead), ((Color::Yellow, Reason::PageFile), Some(Lead::PcCheck(LineKind::PageFile))));
        // Its line leads to the PC check, opened where it is said; Escape puts that away.
        press(&mut app, &ctx, size, "Ready, but the pagefile is small", 800., 900.);
        assert_eq!((app.quick.pop, app.quick.pc.open), (Some(Pop::PcCheck), Some(PcLine::Setup(LineKind::PageFile))));
        app.close_pop();
        app.game_was_running = true;
        assert_eq!(now(&app), (Color::Green, Reason::Running));
        app.quick.pc.stuck = true;
        assert_eq!(now(&app), (Color::Red, Reason::Stuck));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The side panel is on every page: whole in a wide window, folded to its icons in a narrow one, and
    /// everything on it stays between the bars.
    #[test]
    fn the_side_panel_is_the_same_on_every_page() {
        let (mut app, ctx, dir) = app("side");
        for size in [[1440., 900.], [SIDE_ROOM, 560.], [SIDE_ROOM - 1., 736.], [960., 560.]] {
            let folded = side_width(size[0]) < SIDE;
            let mut first = None;
            for page in TABS.concat() {
                app.page = page;
                frame(&mut app, &ctx, size, vec![]);
                let there: Vec<_> = frame(&mut app, &ctx, size, vec![]).into_iter().filter(|(_, r)| r.right() < side_width(size[0]) && r.top() > top_height(size[1]) && r.bottom() < size[1] - bar_height(size[1])).collect();
                let names: Vec<_> = there.iter().map(|(t, _)| t.clone()).collect();
                assert_eq!(names.iter().any(|t| t == "FPS limit"), !folded, "{size:?} {page}: {names:?}");
                assert_eq!(names.iter().any(|t| t == "English"), !folded, "{size:?} {page}");
                assert_eq!(*first.get_or_insert_with(|| names.clone()), names, "{size:?} {page}");
            }
            let at = SidePlaces::on(area(0., top_height(size[1]), 256., size[1] - top_height(size[1]) - bar_height(size[1])), folded);
            assert!(at.pins.top() + PINS as f32 * at.pins.height() <= at.pc.top(), "{size:?}: the pins have room");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The Chinese names are never seen as boxes: not in the list of the launcher's languages, not
    /// in the list of the game's, and not as the game's language in use.
    #[test]
    fn the_chinese_names_are_never_boxes() {
        let size = [1440., 1700.];
        for (n, opens) in ["English", "Automatic (Windows' language)", ""].into_iter().enumerate() {
            let (mut app, ctx, dir) = app(&format!("chinese-{n}"));
            app.page = 0;
            if opens.is_empty() {
                app.s.set("language", "zh-TW");
            }
            frame(&mut app, &ctx, size, vec![]);
            let at = frame(&mut app, &ctx, size, vec![]).iter().find(|(t, _)| t == opens).map(|(_, r)| r.center());
            assert_eq!(at.is_none(), opens.is_empty(), "{opens}");
            let mut events: Vec<Vec<egui::Event>> = vec![vec![]; 5];
            if let Some(at) = at {
                let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
                events.splice(0..0, [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)]]);
            }
            let mut seen = 0;
            for (i, mut events) in events.into_iter().enumerate() {
                // The game's list is long: down to its end.
                if n == 1 && i > 3 {
                    let there = frame(&mut app, &ctx, size, vec![]);
                    let list = there.iter().find(|(t, _)| t == "Deutsch").expect("the list is open").1.center();
                    events = vec![egui::Event::PointerMoved(list), egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0., -60.), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: Default::default() }];
                }
                for (text, _) in frame(&mut app, &ctx, size, events) {
                    if text.chars().any(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch)) {
                        seen += 1;
                        assert!(ctx.fonts_mut(|f| f.has_glyphs(&body(), text.trim())), "{text} in boxes");
                    }
                }
            }
            assert!(seen > 0, "{opens}");
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
}
