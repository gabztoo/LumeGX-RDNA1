use super::*;
use crate::gear;
use egui::{Align2, Color32 as Col, FontFamily, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
#[path = "outlines.rs"]
mod outlines;
use outlines as o;

pub(super) const SHORT: [&str; 44] = [
    "Forward", "Back", "Left", "Right", "Walk", "Jump", "Melee", "Sprint", "Crouch", "Use",
    "D-Right", "Wheel", "Cover", "Behind", "Focus", "Confirm", "Cancel", "View", "Menu", "Pause",
    "Map", "D-Up", "D-Down", "D-Left", "D-Right", "Aim", "Fire", "Brake", "R-Stick", "Horn",
    "Radio", "Lights", "Drag L", "Drag R", "Throttle", "Slow", "Yaw L", "Yaw R", "Dive", "Climb",
    "Roll L", "Roll R", "Fire", "Gear",
];
pub(super) const LAYERS: [&str; 4] = ["All", "On foot", "Driving", "Flying"];
/// The colour of each group of actions: on foot, driving, flying.
fn tone(group: usize) -> Col {
    [c::FOCUS(), c::deep(Col::from_rgb(110, 200, 255)), c::deep(Col::from_rgb(196, 164, 255))][group]
}
const FACE: [Col; 4] = [
    Col::from_rgb(108, 194, 74),
    Col::from_rgb(240, 80, 87),
    Col::from_rgb(70, 170, 245),
    Col::from_rgb(245, 211, 60),
];
const FACE_PS: [Col; 4] = [
    Col::from_rgb(134, 164, 232),
    Col::from_rgb(236, 112, 120),
    Col::from_rgb(224, 140, 208),
    Col::from_rgb(92, 204, 184),
];

/// What the diagram shows of the keyboard.
pub(super) struct View {
    pub layer: usize,
    pub numpad: bool,
    /// "Find by pressing" was clicked.
    pub find: bool,
    /// The keyboard's size (`gear::SIZES`), and whether the mouse has buttons at the thumb.
    pub size: usize,
    pub thumb: bool,
    /// The highest the picture may be, so that what is under it stays in sight.
    pub most: f32,
}
impl Default for View {
    fn default() -> Self {
        // On foot first: with every layer at once a key has more to say than fits on it.
        Self { layer: 1, numpad: false, find: false, size: 0, thumb: true, most: f32::INFINITY }
    }
}
impl View {
    /// Whether the player's own keyboard and mouse have this input.
    pub fn reaches(&self, k: &str) -> bool {
        if matches!(k, "MOUSE4" | "MOUSE5") { self.thumb } else { gear::has(self.size, k) }
    }
    /// Whether an action is bound, but to nothing the player's devices have.
    pub fn out_of_reach(&self, keys: &str) -> bool {
        let mut any = false;
        for k in keys.split(',').map(str::trim).filter(|k| !k.eq_ignore_ascii_case("none")) {
            if self.reaches(k) {
                return false;
            }
            any = true;
        }
        any
    }
}
/// 0 on foot (and shared), 1 driving, 2 flying.
pub(super) fn group(i: usize) -> usize {
    match CLASSIC[i].0 {
        k if k.starts_with("flight_") => 2,
        "radio_wheel" | "horn" | "headlights" | "handbrake" => 1,
        _ => 0,
    }
}
fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}
fn actions(l: &Layout, d: usize, k: &str) -> Vec<usize> {
    if d != 2 {
        return (0..16).filter(|&i| (if d == 0 { X } else { PS })[l.pad[i] as usize] == k).collect();
    }
    (0..44).filter(|&i| l.keys[i].split(',').any(|v| v.trim().eq_ignore_ascii_case(k))).collect()
}
/// The actions of a key in one layer, the one to print on it first.
fn in_layer(l: &Layout, k: &str, layer: usize) -> Vec<usize> {
    let mut a = actions(l, 2, k);
    a.retain(|&i| match layer {
        1 => group(i) == 0,
        2 => group(i) != 2,
        3 => group(i) == 2,
        _ => true,
    });
    if layer == 2 {
        a.sort_by_key(|&i| group(i) != 1);
    }
    a
}
/// The game's own actions of the mouse, which cannot be moved.
fn fixed(d: usize, k: &str) -> Option<&'static str> {
    match k {
        "MOUSE1" if d == 2 => Some("Fire"),
        "MOUSE2" if d == 2 => Some("Aim"),
        _ => None,
    }
}
fn describe(l: &Layout, d: usize, k: &str) -> String {
    let a: Vec<String> = fixed(d, k).map(|f| say(f).to_string()).into_iter().chain(actions(l, d, k).into_iter().map(|i| action_name(d, i))).collect();
    if a.is_empty() { say("Unassigned").into() } else { a.join("  ·  ") }
}
/// A key's name as people read it.
pub(super) fn cap(k: &str) -> String {
    match k {
        "none" => say("Not set"),
        "BACKSPACE" => "Backspace",
        "CAPSLOCK" => "Caps Lock",
        "SPACE" => "Space",
        "SHIFT" => "Shift",
        "CTRL" => "Ctrl",
        "ALT" => "Alt",
        "LSHIFT" => "L Shift",
        "RSHIFT" => "R Shift",
        "LCTRL" => "L Ctrl",
        "RCTRL" => "R Ctrl",
        "LALT" => "L Alt",
        "RALT" => "R Alt",
        "TAB" => "Tab",
        "ENTER" => "Enter",
        "ESC" => "Esc",
        "INSERT" => "Ins",
        "DELETE" => "Del",
        "HOME" => "Home",
        "END" => "End",
        "PAGEUP" => "PgUp",
        "PAGEDOWN" => "PgDn",
        "MOUSE1" => say("Left click"),
        "MOUSE2" => say("Right click"),
        "MOUSE3" => say("Wheel click"),
        "MOUSE4" => "Mouse 4",
        "MOUSE5" => "Mouse 5",
        "MINUS" => "-",
        "EQUALS" => "=",
        "GRAVE" => "`",
        "SEMICOLON" => ";",
        "QUOTE" => "'",
        "LBRACKET" => "[",
        "RBRACKET" => "]",
        "BACKSLASH" => "\\",
        "COMMA" => ",",
        "PERIOD" => ".",
        "SLASH" => "/",
        "LEFT" => "←",
        "RIGHT" => "→",
        "UP" => "↑",
        "DOWN" => "↓",
        "NUMADD" => "Num +",
        "NUMSUBTRACT" => "Num -",
        "NUMDIVIDE" => "Num /",
        "NUMMULTIPLY" => "Num *",
        "NUMDECIMAL" => "Num .",
        _ => match k.strip_prefix("NUM") {
            Some(n) if n.len() == 1 => return format!("Num {n}"),
            _ => k,
        },
    }
    .into()
}
/// The drawing of a device, decoded once.
fn art(ctx: &egui::Context, which: usize) -> egui::TextureHandle {
    let id = egui::Id::unique(("controls art", which));
    if let Some(t) = ctx.data(|m| m.get_temp::<egui::TextureHandle>(id)) {
        return t;
    }
    let bytes: &[u8] = match which {
        0 => include_bytes!("../assets/controls/xbox.webp"),
        1 => include_bytes!("../assets/controls/dualsense.webp"),
        2 => include_bytes!("../assets/controls/mouse.webp"),
        _ => include_bytes!("../assets/controls/mouse3.webp"),
    };
    let img = image::load_from_memory(bytes).expect("the built-in drawing").into_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let options = egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };
    let t = ctx.load_texture(format!("controls {which}"), egui::ColorImage::from_rgba_unmultiplied(size, &img), options);
    ctx.data_mut(|m| m.insert_temp(id, t.clone()));
    t
}
fn picture(p: &egui::Painter, t: &egui::TextureHandle, r: Rect) {
    p.image(t.id(), r, Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), Col::WHITE);
}
/// Text cut with an ellipsis where it would leave `width`.
fn clipped(p: &egui::Painter, at: Pos2, anchor: Align2, s: &str, font: FontId, color: Col, width: f32) {
    let mut job = egui::text::LayoutJob::simple_singleline(s.into(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    let g = p.layout_job(job);
    let r = anchor.anchor_size(at, g.size());
    p.galley(r.min, g, color);
}
/// The soft light a device lies in, so that it belongs to the panel.
fn light(p: &egui::Painter, at: Pos2, size: egui::Vec2) {
    let mut m = egui::Mesh::default();
    m.colored_vertex(at, Col::from_white_alpha(20));
    for ring in 1..=6u32 {
        let t = ring as f32 / 6.;
        let a = 20. * (0.5 + 0.5 * (std::f32::consts::PI * t).cos());
        for n in 0..48u32 {
            let (y, x) = (n as f32 / 48. * std::f32::consts::TAU).sin_cos();
            m.colored_vertex(at + vec2(x * size.x, y * size.y) * t, Col::from_white_alpha(a as u8));
            let (i, j) = (1 + (ring - 1) * 48 + n, 1 + (ring - 1) * 48 + (n + 1) % 48);
            if ring == 1 {
                m.add_triangle(0, i, j);
            } else {
                m.add_triangle(i - 48, i, j);
                m.add_triangle(i - 48, j, j - 48);
            }
        }
    }
    p.add(egui::Shape::mesh(m));
}
/// A key's action: smaller where it is long for the key, and only then cut.
fn fitted(p: &egui::Painter, at: Pos2, s: &str, font: FontId, color: Col, width: f32) {
    let long = p.layout_no_wrap(s.into(), font.clone(), color).size().x;
    let size = if long > width { (font.size * width / long).max(7.5) } else { font.size };
    clipped(p, at, Align2::LEFT_CENTER, s, FontId { size, ..font }, color, width + 1.);
}
enum Mark {
    Round(Pos2, f32),
    Box(Rect, f32),
    Line(Vec<Pos2>),
}
/// A lit outline.
fn glow(p: &egui::Painter, m: &Mark, color: Col, strength: f32) {
    for (w, a) in [(10., 0.10), (6., 0.22), (2.2, 1.)] {
        let st = Stroke::new(w, color.gamma_multiply(a * strength));
        match m {
            Mark::Round(at, r) => {
                p.circle_stroke(*at, *r, st);
            }
            Mark::Box(r, round) => {
                p.rect_stroke(*r, *round, st, StrokeKind::Middle);
            }
            Mark::Line(pts) => {
                p.add(egui::Shape::closed_line(pts.clone(), st));
            }
        }
    }
    let tint = color.gamma_multiply(0.16 * strength);
    match m {
        Mark::Round(at, r) => {
            p.circle_filled(*at, *r, tint);
        }
        Mark::Box(r, round) => {
            p.rect_filled(*r, *round, tint);
        }
        Mark::Line(_) => {}
    }
}
/// A controller button's own sign, drawn rather than typed.
pub(super) fn glyph(p: &egui::Painter, at: Pos2, d: usize, i: usize, size: f32, plain: Col) {
    let r = size * 0.42;
    let color = match (d, i) {
        (0, 2..=5) => FACE[i - 2],
        (_, 2..=5) => FACE_PS[i - 2],
        _ => plain,
    };
    let st = Stroke::new((size * 0.12).max(1.5), color);
    match (d, i) {
        (1, 2) => {
            p.line_segment([at + vec2(-r, -r) * 0.85, at + vec2(r, r) * 0.85], st);
            p.line_segment([at + vec2(r, -r) * 0.85, at + vec2(-r, r) * 0.85], st);
        }
        (1, 3) => {
            p.circle_stroke(at, r, st);
        }
        (1, 4) => {
            p.rect_stroke(Rect::from_center_size(at, vec2(r, r) * 1.75), 1, st, StrokeKind::Middle);
        }
        (1, 5) => {
            p.add(egui::Shape::closed_line(vec![at + vec2(0., -r), at + vec2(r, r * 0.8), at + vec2(-r, r * 0.8)], st));
        }
        (_, 6..=9) => {
            let v = [vec2(0., -1.), vec2(0., 1.), vec2(-1., 0.), vec2(1., 0.)][i - 6];
            let q = vec2(v.y, v.x);
            let tip = at + v * r * 0.75;
            p.add(egui::Shape::convex_polygon(vec![tip, tip - v * r * 1.4 + q * r * 0.95, tip - v * r * 1.4 - q * r * 0.95], color, Stroke::NONE));
        }
        _ => {
            let s = [X, PS][d.min(1)][i];
            let f = if s.len() > 2 { size * 0.72 } else { size * 0.95 };
            p.text(at, Align2::CENTER_CENTER, s, bold(f), color);
        }
    }
}
struct Hits<'a> {
    ui: &'a Ui,
    l: &'a Layout,
    d: usize,
    selected: &'a mut String,
    before: String,
    now: String,
}
impl Hits<'_> {
    /// Makes `b` a button for `k`; how strongly it is lit (chosen, pointed at, neither).
    fn click(&mut self, k: &str, b: Rect, id: usize) -> f32 {
        let resp = self
            .ui
            .interact(b, self.ui.scope_id().with((self.d, k, id)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(format!("{}  ·  {}", if self.d == 2 { cap(k) } else { k.into() }, describe(self.l, self.d, k)));
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{k}: {}", describe(self.l, self.d, k))));
        if resp.clicked() {
            *self.selected = k.into();
        }
        if resp.hovered() || resp.has_focus() {
            self.now = k.into();
        }
        if self.selected == k {
            1.
        } else if self.before == k {
            0.55
        } else {
            0.
        }
    }
}

pub(super) fn show(ui: &mut Ui, d: usize, l: &mut Layout, selected: &mut String, view: &mut View, live: &Live) {
    let names = if d == 0 { X } else { PS };
    if selected.is_empty() {
        *selected = if d == 2 { "W" } else { names[2] }.into()
    }
    box_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        if d == 2 {
            toolbar(ui, l, view);
        }
        let high = if d == 2 { 318. } else { 346. };
        let s = (ui.available_width() / 1040.).min(1.2).min(view.most / high);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), s * high), Sense::hover());
        let p = ui.painter_at(r.expand(6.));
        let origin = pos2(r.center().x - 520. * s, r.top());
        let id = ui.scope_id().with(("pointed", d));
        // The keys and the pad stay as they are under the hand, in every language.
        let from = crate::rtl::mark(&p);
        let mut hits = Hits { ui, l, d, selected, before: ui.data(|m| m.get_temp(id)).unwrap_or_default(), now: String::new() };
        if d < 2 { pad(&p, origin, s, &mut hits, live) } else { keyboard(&p, origin, s, &mut hits, view) }
        crate::rtl::keep(&p, from, r, true);
        let (now, changed) = (hits.now.clone(), hits.now != hits.before);
        if changed {
            ui.data_mut(|m| m.insert_temp(id, now));
            ui.ctx().request_repaint();
        }
        ui.add_space(4.);
        inspector(ui, d, l, selected);
    });
}

fn toolbar(ui: &mut Ui, l: &Layout, view: &mut View) {
    let others = say(if view.size == 0 { "Numpad & more" } else { "Other keys" });
    // (All on one line also where it is a little short for them: a second one pushes what is under the picture out
    // of a small window.)
    let tabs: f32 = LAYERS.iter().map(|name| say(name)).chain([say("Main keys"), others]).map(|name| knobs::wide(ui, name) + 24.).sum();
    let gaps = 8. * ui.spacing().item_spacing.x + 2. * 6. + knobs::wide(ui, say("Find by pressing")) + 26.;
    let k = ((ui.available_width() - gaps - 2.) / tabs).clamp(0.76, 1.);
    ui.horizontal_wrapped(|ui| {
        for (i, name) in LAYERS.iter().enumerate() {
            if knobs::tab(ui, ("layer", i), say(name), view.layer == i, if i > 0 { tone(i - 1) } else { c::SUB() }, k).clicked() {
                view.layer = i;
            }
        }
        ui.separator();
        if knobs::tab(ui, "main keys", say("Main keys"), !view.numpad, c::SUB(), k).clicked() {
            view.numpad = false;
        }
        if knobs::tab(ui, "other keys", others, view.numpad, c::SUB(), k)
            .on_hover_text(say("The numpad, navigation and function keys, and the left and right modifiers. Outlined in yellow: bound, but not on your keyboard."))
            .clicked()
        {
            view.numpad = true;
        }
        ui.separator();
        view.find = knobs::button(ui, "find", say("Find by pressing"), c::TEXT()).on_hover_text(say("Press any key or mouse button to select it here")).clicked();
        // On the line of the tools, where there is room for it: the picture below does not move
        // when a smaller keyboard is chosen.
        let far: Vec<String> = (0..44).filter(|&i| view.out_of_reach(&l.keys[i])).map(key_label).collect();
        if !far.is_empty() {
            let some = far.iter().take(4).cloned().collect::<Vec<_>>().join(", ");
            let more = if far.len() > 4 { format!(" +{}", far.len() - 4) } else { String::new() };
            let all = say("Not on your keyboard or mouse without Fn: {0}").replace("{0}", &format!("{some}{more}"));
            let res = knobs::button(ui, "far", &format!("\u{26a0}  {}", far.len()), c::WARN()).on_hover_text(all);
            if res.clicked() {
                view.numpad = true;
            }
        }
    });
    ui.add_space(3.);
}

fn pad(p: &egui::Painter, origin: Pos2, s: f32, hits: &mut Hits, live: &Live) {
    let (d, l) = (hits.d, hits.l);
    let names = if d == 0 { X } else { PS };
    let stage = |x: f32, y: f32| origin + vec2(x, y) * s;
    // The drawing's own units: 474 wide, from 6 above its zero.
    let at = |x: f32, y: f32| stage(283. + x, 6. + y);
    light(p, stage(520., 170.), vec2(330., 190.) * s);
    picture(p, &art(p.ctx(), d), Rect::from_min_max(at(0., -6.), at(474., 340.)));
    let coords: [(f32, f32); 16] = if d == 0 {
        [
            (269.5, 107.5), (204.5, 107.5), (351., 139.), (382., 109.5), (321., 109.), (351., 79.),
            (181., 158.), (181., 202.), (159., 180.), (203., 180.), (80., 58.), (394., 58.),
            (124., 107.), (292., 180.), (100., 22.), (374., 22.),
        ]
    } else {
        [
            (341.5, 71.3), (132.5, 71.3), (375., 152.5), (407.5, 119.5), (342.5, 119.5), (375., 86.5),
            (98.5, 95.5), (98.5, 144.5), (74., 120.), (123., 120.), (72., 54.), (402., 54.),
            (164.5, 179.5), (309.5, 179.5), (84., 30.), (390., 30.),
        ]
    };
    let sides = if d == 0 { [o::X_LB, o::X_RB, o::X_LT, o::X_RT] } else { [o::P_LB, o::P_RB, o::P_LT, o::P_RT] };
    let mark = |i: usize| {
        let (x, y) = coords[i];
        let b = |w: f32, h: f32, r: f32| Mark::Box(Rect::from_center_size(at(x, y), vec2(w, h) * s), r * s);
        match i {
            10 | 11 | 14 | 15 => Mark::Line(sides[if i < 12 { i - 10 } else { i - 12 }].iter().map(|v| at(v[0], v[1])).collect()),
            12 | 13 => Mark::Round(at(x, y), 27. * s),
            2..=5 => Mark::Round(at(x, y), 15. * s),
            6 | 7 => b(22., if d == 0 { 21. } else { 24. }, 3.),
            8 | 9 => b(if d == 0 { 21. } else { 24. }, 22., 3.),
            _ if d == 0 => Mark::Round(at(x, y), 11.5 * s),
            _ => b(12., 23., 6.),
        }
    };
    // Triggers first: the bumpers lie in front of them.
    let mut lit = [0f32; 16];
    for i in [14, 15, 10, 11, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 12, 13] {
        let b = match mark(i) {
            Mark::Round(c, r) => Rect::from_center_size(c, vec2(2., 2.) * r),
            Mark::Box(r, _) => r,
            Mark::Line(v) => Rect::from_points(&v),
        };
        lit[i] = hits.click(names[i], b, 0);
    }
    for (side, ids) in [(-1f32, [14, 10, 1, 12, 6, 8, 9, 7]), (1., [15, 11, 0, 5, 4, 3, 2, 13])] {
        for (row, i) in ids.into_iter().enumerate() {
            let y = 23. + row as f32 * 42.6;
            let b = Rect::from_center_size(stage(520. + side * 391., y), vec2(258., 36.) * s);
            let on = hits.click(names[i], b, 1).max(lit[i]);
            lit[i] = on;
            if on > 0. {
                let (x, y0) = coords[i];
                let end = at(x, y0);
                let from = pos2(if side < 0. { b.right() } else { b.left() }, b.center().y);
                let bend = pos2(from.x + -side * 16. * s, from.y);
                let away = (bend - end).normalized() * if matches!(i, 12 | 13) { 28. } else if i >= 10 { 2. } else { 16. } * s;
                let color = c::FOCUS().gamma_multiply(on);
                p.add(egui::Shape::line(vec![from, bend, end + away], Stroke::new(1.6, color)));
                p.circle_filled(end + away, 3., color);
            }
            let list = actions(l, d, names[i]);
            p.rect_filled(b, 8, if on > 0. { c::CORAL().gamma_multiply(0.22 * on) } else { c::haze(18) });
            p.rect_stroke(b, 8, Stroke::new(1. + on * 0.5, if on > 0. { c::FOCUS().gamma_multiply(on) } else { c::haze(28) }), StrokeKind::Inside);
            let badge = Rect::from_min_size(b.min + vec2(5., 5.) * s, vec2(56., 26.) * s);
            // (A piece of the device, and as dark as that.)
            p.rect_filled(badge, 6, Col::from_rgb(12, 12, 14));
            glyph(p, badge.center(), d, i, 17. * s, Col::from_rgb(246, 245, 243));
            let text = match list.len() {
                0 => say("Unassigned").into(),
                1 => say(LABELS[list[0]]).to_string(),
                n => format!("{}  +{}", say(LABELS[list[0]]), n - 1),
            };
            let color = if list.is_empty() { c::DIM() } else if list.len() > 1 { c::WARN() } else { c::TEXT() };
            clipped(p, pos2(badge.right() + 12. * s, b.center().y), Align2::LEFT_CENTER, &text, bold((14.5 * s).max(11.)), color, b.right() - badge.right() - 20. * s);
        }
    }
    for i in 0..16 {
        if live.down[i] {
            glow(p, &mark(i), c::GOOD(), 1.);
        } else if lit[i] > 0. {
            glow(p, &mark(i), c::FOCUS(), lit[i]);
        }
    }
    for (i, v) in [12, 13].into_iter().zip(live.sticks) {
        if v[0].hypot(v[1]) > 0.12 {
            let (x, y) = coords[i];
            p.circle_filled(at(x + v[0] * 18., y - v[1] * 18.), 5. * s, c::GOOD());
        }
    }
}

fn key(p: &egui::Painter, hits: &mut Hits, k: &str, b: Rect, s: f32, view: &View) {
    let on = hits.click(k, b, 0);
    let ids = in_layer(hits.l, k, view.layer);
    let first = ids.first().copied();
    let tint = first.map_or(c::DIM(), |i| tone(group(i)));
    let absent = !view.reaches(k);
    // The cap: its skirt, then the lit top face.
    p.rect_filled(b, 6. * s, Col::from_gray(if first.is_some() { 30 } else { 20 }));
    let face = Rect::from_min_max(b.min + vec2(2., 1.5) * s, b.max - vec2(2., 5.) * s);
    p.rect_filled(face, 5. * s, if on > 0. { c::FIELD_DOWN() } else { Col::from_gray(if first.is_some() { 56 } else { 32 }) });
    p.line_segment([face.left_top() + vec2(5. * s, 0.6), face.right_top() + vec2(-5. * s, 0.6)], Stroke::new(1., Col::from_white_alpha(if first.is_some() { 38 } else { 14 })));
    if absent && first.is_some() {
        p.rect_stroke(b.shrink(0.5), 6. * s, Stroke::new(1.2, c::WARN().gamma_multiply(0.75)), StrokeKind::Inside);
    }
    if on > 0. {
        glow(p, &Mark::Box(b.shrink(1.), 6. * s), c::FOCUS(), on);
    }
    let name = cap(k);
    let name = name.strip_prefix("Num ").unwrap_or(&name);
    let w = face.width() - 9. * s;
    let left = face.left() + 5. * s;
    fitted(p, pos2(left, face.top() + 11. * s), name, bold((if name.chars().count() > 2 { 11.5 } else { 14. } * s).max(9.5)), if first.is_some() { c::WHITE } else { c::DIM() }, w + 2. * s);
    if let Some(i) = first {
        fitted(p, pos2(left, face.bottom() - 9.5 * s), say(SHORT[i]), FontId::proportional((11. * s).max(9.)), tint, w + 3. * s);
        if ids.len() > 1 {
            // More actions than the one printed: a dot in the colour of each further group.
            let mut seen = vec![];
            for &j in &ids[1..] {
                if !seen.contains(&group(j)) {
                    p.circle_filled(face.right_top() + vec2(-6. - seen.len() as f32 * 7., 6.5) * s, 2.3 * s, tone(group(j)));
                    seen.push(group(j));
                }
            }
        }
    }
}

fn keyboard(p: &egui::Painter, origin: Pos2, s: f32, hits: &mut Hits, view: &View) {
    // The keys and the mouse are dark by day too, and so is all that is written on them.
    let _look = super::super::dark_look();
    let stage = |x: f32, y: f32| origin + vec2(x, y) * s;
    let cell = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(stage(x, y), vec2(w, h) * s);
    let rows = gear::rows(view.size);
    let units: f32 = gear::keys(rows[1]).map(|k| k.1).sum();
    let unit = 756. / units;
    let pitch = (unit * 1.12).min(50.4);
    let tall = if view.numpad { 316. } else { pitch * rows.len() as f32 + 19. };
    let top = (316. - tall) / 2.;
    let plate = cell(0., top, 776., tall);
    p.rect_filled(plate.translate(vec2(0., 3.)), 14. * s, Col::from_black_alpha(110));
    p.rect_filled(plate, 14. * s, Col::from_gray(14));
    p.rect_stroke(plate, 14. * s, Stroke::new(1., Col::from_gray(58)), StrokeKind::Inside);
    if !view.numpad {
        for (row, line) in rows.iter().enumerate() {
            let mut x = 10.;
            for (k, n) in gear::keys(line) {
                let w = n * unit;
                let b = cell(x + 1.5, top + 9. + row as f32 * pitch, w - 3., pitch - 3.);
                if let Some(name) = k.strip_prefix('@') {
                    p.rect_filled(b, 6. * s, Col::from_gray(19));
                    fitted(p, b.left_center() + vec2(6. * s, 0.), name, FontId::proportional((10.5 * s).max(8.5)), Col::from_gray(92), b.width() - 9. * s);
                } else if k != "-" {
                    key(p, hits, k, b, s, view);
                }
                x += w;
            }
        }
    } else {
        for (title, x) in [("NAVIGATION", 24.), ("LEFT / RIGHT MODIFIERS", 230.), ("NUMPAD", 488.)] {
            p.text(stage(x + 3., 24.), Align2::LEFT_CENTER, say(title), bold((11. * s).max(9.)), c::DIM());
        }
        // Column, row, width and height in keys.
        for n in 0..12 {
            const F: [&str; 12] = ["F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12"];
            key(p, hits, F[n], cell(230. + (n % 6) as f32 * 36. + 1.5, 211. + (n / 6) as f32 * 49., 33., 46.), s, view);
        }
        for (k, x0, x, y, w, h) in [
            ("INSERT", 24., 0., 0., 1., 1.), ("HOME", 24., 1., 0., 1., 1.), ("PAGEUP", 24., 2., 0., 1., 1.),
            ("DELETE", 24., 0., 1., 1., 1.), ("END", 24., 1., 1., 1., 1.), ("PAGEDOWN", 24., 2., 1., 1., 1.),
            ("UP", 24., 1., 3., 1., 1.), ("LEFT", 24., 0., 4., 1., 1.), ("DOWN", 24., 1., 4., 1., 1.), ("RIGHT", 24., 2., 4., 1., 1.),
            ("LSHIFT", 230., 0., 0., 2., 1.), ("RSHIFT", 230., 2., 0., 2., 1.),
            ("LCTRL", 230., 0., 1., 2., 1.), ("RCTRL", 230., 2., 1., 2., 1.),
            ("LALT", 230., 0., 2., 2., 1.), ("RALT", 230., 2., 2., 2., 1.), ("GRAVE", 24., 0., 3., 1., 1.),
            ("NUMDIVIDE", 488., 1., 0., 1., 1.), ("NUMMULTIPLY", 488., 2., 0., 1., 1.), ("NUMSUBTRACT", 488., 3., 0., 1., 1.),
            ("NUM7", 488., 0., 1., 1., 1.), ("NUM8", 488., 1., 1., 1., 1.), ("NUM9", 488., 2., 1., 1., 1.), ("NUMADD", 488., 3., 1., 1., 2.),
            ("NUM4", 488., 0., 2., 1., 1.), ("NUM5", 488., 1., 2., 1., 1.), ("NUM6", 488., 2., 2., 1., 1.),
            ("NUM1", 488., 0., 3., 1., 1.), ("NUM2", 488., 1., 3., 1., 1.), ("NUM3", 488., 2., 3., 1., 1.),
            ("NUM0", 488., 0., 4., 2., 1.), ("NUMDECIMAL", 488., 2., 4., 1., 1.),
        ] {
            const V: f32 = 54.;
            key(p, hits, k, cell(x0 + x * V + 1.5, 40. + y * V, w * V - 3., h * V - 4.), s, view);
        }
    }

    // The mouse, 210 by 340 in its own units.
    let (mx, m) = (846., 0.925);
    let at = |x: f32, y: f32| stage(mx + x * m, 1. + y * m);
    light(p, at(107., 175.), vec2(118., 175.) * s);
    picture(p, &art(p.ctx(), if view.thumb { 2 } else { 3 }), Rect::from_min_max(at(0., 0.), at(210., 340.)));
    let buttons = [
        ("MOUSE1", o::M_1, (75., 94.), None),
        ("MOUSE2", o::M_2, (142., 94.), None),
        ("MOUSE3", o::M_3, (108., 188.), Some((108., 118.))),
        ("MOUSE5", o::M_5, (-22., 128.), Some((41., 134.))),
        ("MOUSE4", o::M_4, (-22., 188.), Some((38., 184.))),
    ];
    for (k, line, (x, y), lead) in buttons {
        if !view.reaches(k) {
            continue;
        }
        let pts: Vec<Pos2> = line.iter().map(|v| at(v[0], v[1])).collect();
        let mut on = hits.click(k, Rect::from_points(&pts), 0);
        let label = Rect::from_center_size(at(x, y), vec2(62., 38.) * s);
        if lead.is_some() {
            on = on.max(hits.click(k, label, 1));
        }
        let ids = in_layer(hits.l, k, view.layer);
        let bound = fixed(2, k).or(ids.first().map(|&i| SHORT[i]));
        let tint = if fixed(2, k).is_some() { tone(0) } else { ids.first().map_or(c::DIM(), |&i| tone(group(i))) };
        if on > 0. {
            glow(p, &Mark::Line(pts), c::FOCUS(), on);
        }
        if let Some((lx, ly)) = lead {
            let to = at(lx, ly);
            let from = if x < 0. { pos2(label.right(), label.center().y) } else { label.center_top() };
            let color = if on > 0. { c::FOCUS() } else { Col::from_gray(120) };
            p.line_segment([from, to], Stroke::new(1.2, color));
            p.circle_filled(to, 2.4 * s, color);
            p.rect_filled(label, 7, if on > 0. { c::FIELD_DOWN() } else { Col::from_gray(24) });
            p.rect_stroke(label, 7, Stroke::new(1., if on > 0. { c::FOCUS() } else { Col::from_gray(66) }), StrokeKind::Inside);
        }
        let name = match k {
            "MOUSE1" => say("Left"),
            "MOUSE2" => say("Right"),
            "MOUSE3" => say("Wheel click"),
            "MOUSE4" => "M4",
            _ => "M5",
        };
        let center = at(x, y);
        p.text(center - vec2(0., 8. * s), Align2::CENTER_CENTER, name, bold((12. * s).max(9.5)), c::WHITE);
        p.text(center + vec2(0., 8. * s), Align2::CENTER_CENTER, say(bound.unwrap_or("Free")), FontId::proportional((11.5 * s).max(9.)), tint);
    }
}

/// What the chosen button does, and the ways to change it.
fn inspector(ui: &mut Ui, d: usize, l: &mut Layout, selected: &str) {
    let names = if d == 0 { X } else { PS };
    ui.horizontal_wrapped(|ui| {
        let name = if d == 2 { cap(selected) } else { selected.into() };
        let index = names.iter().position(|n| *n == selected).filter(|_| d < 2);
        let wide = if d == 2 { ui.painter().layout_no_wrap(name.clone(), bold(15.), c::TEXT()).size().x + 26. } else { 46. };
        let (b, _) = ui.allocate_exact_size(vec2(wide.max(42.), 32.), Sense::hover());
        // (Dark by day too, as the device it is on.)
        let ink = Col::from_rgb(246, 245, 243);
        ui.painter().rect(b, 7, Col::from_rgb(12, 12, 14), Stroke::new(1.5, c::FOCUS()), StrokeKind::Inside);
        match index {
            Some(i) => glyph(ui.painter(), b.center(), d, i, 17., ink),
            None => {
                ui.painter().text(b.center(), Align2::CENTER_CENTER, &name, bold(15.), ink);
            }
        }
        if let Some(f) = fixed(d, selected) {
            ui.label(RichText::new(say(f)).strong());
            ui.colored_label(c::DIM(), say("(fixed by the game)"));
        }
        let list = actions(l, d, selected);
        if list.is_empty() && fixed(d, selected).is_none() {
            ui.colored_label(c::DIM(), say("Unassigned"));
        }
        for i in list {
            let color = if d == 2 { tone(group(i)) } else { c::TEXT() };
            if knobs::button(ui, ("unbind", i), &format!("{}   ×", action_name(d, i)), color).on_hover_text(say("Remove this binding")).clicked() {
                if d == 2 {
                    let rest: Vec<_> = l.keys[i].split(',').map(str::trim).filter(|v| !v.eq_ignore_ascii_case(selected)).collect();
                    l.keys[i] = if rest.is_empty() { "none".into() } else { rest.join(", ") };
                } else {
                    l.pad[i] = 16;
                }
            }
        }
        let assign = knobs::picker(ui, ("assign", d), say("Assign action"));
        knobs::list(&assign, 220., |ui| {
            for g in 0..if d == 2 { 3 } else { 1 } {
                if d == 2 {
                    ui.colored_label(tone(g), say(LAYERS[g + 1]));
                }
                for i in (0..if d == 2 { 44 } else { 16 }).filter(|&i| d != 2 || group(i) == g) {
                    if ui.selectable_label(false, action_name(d, i)).clicked() {
                        if d == 2 {
                            l.keys[i] = selected.into()
                        } else if let Some(src) = index {
                            if let Some(j) = l.pad.iter().position(|&v| v as usize == src) { l.pad.swap(i, j) } else { l.pad[i] = src as u8 }
                        }
                        ui.close();
                    }
                }
            }
        });
        ui.colored_label(c::DIM(), say(if d == 2 { "Replaces the action's keys." } else { "Swaps with the button that has it now." }));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn context() -> egui::Context {
        let ctx = egui::Context::default();
        crate::ui::fonts(&ctx);
        ctx
    }
    fn draw(ctx: &egui::Context, d: usize, l: &mut Layout, key: &mut String, view: &mut View) {
        let mut out = ctx.run_ui(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| show(ui, d, l, key, view, &Live::default()));
        });
        out.textures_delta.clear();
    }
    #[test]
    fn diagram_tracks_edits() {
        let mut l = Layout::default();
        for (d, names) in [X, PS].iter().enumerate() {
            for (i, k) in names[..16].iter().enumerate() {
                assert_eq!(actions(&l, d, k), vec![i]);
                assert_eq!(describe(&l, d, k), LABELS[i]);
            }
        }
        l.pad.swap(3, 2);
        assert_eq!(describe(&l, 0, "B"), LABELS[2]);
        assert_eq!(describe(&l, 1, PS[2]), LABELS[3]);
        for (i, v) in l.keys.iter().enumerate() {
            for k in v.split(',') {
                assert!(actions(&l, 2, k.trim()).contains(&i))
            }
        }
        l.keys[0] = "F12".into();
        assert!(describe(&l, 2, "F12").contains("Move up"));
        assert!(!actions(&l, 2, "W").contains(&0));
    }
    #[test]
    fn layers_put_their_own_action_first() {
        let l = Layout::default();
        let first = |k, layer| in_layer(&l, k, layer).first().map(|&i| SHORT[i]);
        assert_eq!([1, 2, 3].map(|n| first("SPACE", n)), [Some("Jump"), Some("Brake"), Some("Fire")]);
        assert_eq!([1, 2, 3].map(|n| first("G", n)), [Some("Walk"), Some("Horn"), Some("Gear")]);
        assert_eq!(first("NUM8", 1), None);
        assert_eq!(first("NUM8", 3), Some("Dive"));
    }
    #[test]
    fn render_every_device() {
        let ctx = context();
        for d in 0..3 {
            for (numpad, size) in [false, true].into_iter().flat_map(|n| (0..gear::SIZES.len()).map(move |s| (n, s))) {
                let mut layout = Layout::default();
                let mut key = String::new();
                draw(&ctx, d, &mut layout, &mut key, &mut View { numpad, size, ..Default::default() });
                assert_eq!(key, ["A", PS[2], "W"][d]);
                assert_eq!(layout, Layout::default());
            }
        }
    }
    /// Every key the game accepts is somewhere on the diagram, and a click there selects it.
    fn sweep(d: usize, size: usize) {
        for width in [815., 1078.] {
            let mut found = std::collections::BTreeSet::new();
            for numpad in [false, true] {
                let ctx = context();
                ctx.enable_accesskit();
                let mut l = Layout::default();
                let mut view = View { numpad, size, ..Default::default() };
                let mut run = |chosen: &mut String, events| {
                    let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 850.))), events, ..Default::default() };
                    let mut out = ctx.run_ui(input, |ui| show(ui, d, &mut l, chosen, &mut view, &Live::default()));
                    out.textures_delta.clear();
                    out.platform_output.accesskit_update
                };
                run(&mut String::new(), vec![]);
                let nodes = run(&mut String::new(), vec![]).expect("accesskit is on").nodes;
                // Each button of the diagram names its key first, as `Hits::click` has it.
                for (key, at) in nodes.iter().filter_map(|(_, n)| Some((n.label()?.split_once(": ")?.0.to_owned(), n.bounds()?))) {
                    let pos = pos2((at.x0 + at.x1) as f32 / 2., (at.y0 + at.y1) as f32 / 2.);
                    let mut chosen = "-".to_owned();
                    run(&mut chosen, vec![egui::Event::PointerMoved(pos)]);
                    for pressed in [true, false] {
                        run(&mut chosen, vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]);
                    }
                    if chosen == key {
                        found.insert(chosen);
                    }
                }
            }
            let all: Vec<&str> = if d == 2 { KEYS.split_whitespace().skip(1).collect() } else { [X, PS][d][..16].to_vec() };
            let lost: Vec<_> = all.iter().filter(|k| !found.contains(**k)).collect();
            assert!(lost.is_empty(), "width {width}, device {d}: {lost:?}");
        }
    }
    #[test]
    fn every_xbox_button_can_be_clicked() {
        sweep(0, 0);
    }
    #[test]
    fn every_dualsense_button_can_be_clicked() {
        sweep(1, 0);
    }
    #[test]
    fn every_key_can_be_clicked_on_a_full_keyboard() {
        sweep(2, 0);
    }
    #[test]
    fn every_key_can_be_clicked_on_a_60_percent_keyboard() {
        sweep(2, 4);
    }
    #[test]
    fn a_small_keyboard_says_what_it_cannot_reach() {
        let l = Layout::default();
        let far = |v: &View| (0..44).filter(|&i| v.out_of_reach(&l.keys[i])).map(|i| CLASSIC[i].0).collect::<Vec<_>>();
        assert!(far(&View::default()).is_empty());
        // Up is on T too; the flight keys have twins among the letters.
        assert_eq!(far(&View { size: 4, ..Default::default() }), ["dpad_down", "dpad_left", "dpad_right"]);
        assert_eq!(far(&View { thumb: false, ..Default::default() }), ["left_stick_drag"]);
    }
}
