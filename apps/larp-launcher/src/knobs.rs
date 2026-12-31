//! The controls of the Controls page's editors, drawn by the kit's own (`kit.rs`): the same tabs and
//! buttons as on every page, with what egui's lists and sliders lack.
use super::super::{ease_hover, face, fit, hit, icon, paint_text, menu_frame, page_words, quiet_button, tab as kit_tab};
use super::c;
use eframe::egui::{self, Align2, Color32, EventFilter, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2};
use std::hash::Hash;

/// The height of every control.
pub const TALL: f32 = 32.;

fn words(size: f32) -> egui::FontId {
    face("semibold", size)
}
/// How wide `text` stands in a control.
pub fn wide(ui: &Ui, text: &str) -> f32 {
    ui.painter().layout_no_wrap(text.into(), words(13.5), c::TEXT()).size().x
}
fn told(res: Response, kind: Role, on: bool, name: &str) -> Response {
    res.widget_info(|| WidgetInfo::selected(kind, true, on, name));
    res
}
/// One of several, at `r`: a tab, a layer.
pub fn tab_at(ui: &Ui, r: Rect, id: impl Hash + std::fmt::Debug, label: &str, on: bool, tone: Color32) -> Response {
    told(kit_tab(ui, r, id, label, on, tone), Role::Tab, on, label)
}
/// `k`: the part of its width that it takes, 1 or a little less where a line is short.
pub fn tab(ui: &mut Ui, id: impl Hash + std::fmt::Debug, label: &str, on: bool, tone: Color32, k: f32) -> Response {
    let size = vec2((wide(ui, label) + 24.) * k, TALL);
    let (r, _) = ui.allocate_exact_size(size, Sense::hover());
    tab_at(ui, r, id, label, on, tone)
}
fn field(ui: &Ui, r: Rect, res: &Response, open: bool) {
    let f = if open { 1. } else { ease_hover(res) };
    ui.painter().rect_filled(r, 8., c::raised((20. + 22. * f) as u8));
    ui.painter().rect_stroke(r, 8., Stroke::new(1., if open { c::CORAL() } else { c::haze(34) }), StrokeKind::Inside);
}
/// A button at `r`.
pub fn button_at(ui: &Ui, r: Rect, id: impl Hash + std::fmt::Debug, label: &str, tone: Color32) -> Response {
    told(quiet_button(ui, r, id, label, tone, false, ui.is_enabled()), Role::Button, false, label)
}
pub fn button(ui: &mut Ui, id: impl Hash + std::fmt::Debug, label: &str, tone: Color32) -> Response {
    let size = vec2(wide(ui, label) + 26., TALL);
    let (r, _) = ui.allocate_exact_size(size, Sense::hover());
    button_at(ui, r, id, label, tone)
}
/// A place to add something, at `r`: only its sign until the pointer or the keyboard is on it.
pub fn ghost_at(ui: &Ui, r: Rect, id: impl Hash + std::fmt::Debug, name: &str) -> Response {
    let res = told(hit(ui, r, id), Role::Button, false, name);
    let f = ease_hover(&res).max(if res.has_focus() { 1. } else { 0. });
    let p = ui.painter();
    p.rect_filled(r, 8., c::haze((30. * f) as u8));
    p.rect_stroke(r, 8., Stroke::new(1., c::haze((14. + 24. * f) as u8)), StrokeKind::Inside);
    fit(p, r, Align2::CENTER_CENTER, "+", words(16.), c::DIM().lerp_to_gamma(c::TEXT(), f));
    res
}
/// What opens a list, at `r`; the list is `list`'s. Without a label, only its arrow.
pub fn picker_at(ui: &Ui, r: Rect, id: impl Hash + std::fmt::Debug, label: &str) -> Response {
    let res = told(hit(ui, r, id), Role::ComboBox, false, label);
    field(ui, r, &res, egui::Popup::menu(&res).is_open());
    let arrow = if label.is_empty() { r.center() } else { r.right_center() - vec2(15., 0.) };
    paint_text(ui, arrow, Align2::CENTER_CENTER, "\u{e70d}", icon(8.), c::SUB());
    fit(ui.painter(), Rect::from_min_max(r.min + vec2(11., 0.), r.max - vec2(26., 0.)), Align2::LEFT_CENTER, label, words(13.5), c::TEXT());
    res
}
pub fn picker(ui: &mut Ui, id: impl Hash + std::fmt::Debug, label: &str) -> Response {
    let size = vec2((wide(ui, label) + 40.).min(ui.available_width()), TALL);
    let (r, _) = ui.allocate_exact_size(size, Sense::hover());
    picker_at(ui, r, id, label)
}
/// The list a picker opens, as the other pages' lists.
pub fn list(of: &Response, width: f32, each: impl FnOnce(&mut Ui)) {
    egui::Popup::menu(of).width(width).frame(menu_frame()).show(|ui| {
        page_words(ui, 1.);
        egui::containers::menu::menu_style(ui.style_mut());
        ui.set_min_width(width - 16.);
        ui.spacing_mut().button_padding = vec2(10., 6.);
        egui::ScrollArea::vertical().max_height(275.).show(ui, each);
    });
}
/// A percentage on a track, with its name to the left and its value to the right. The arrow keys
/// move it by one. `home` is marked on the track: a double click goes back to it and, with
/// `snap`, the knob stops on it when dragged near.
pub fn slider(ui: &Ui, r: Rect, id: impl Hash + std::fmt::Debug, label: &str, value: &mut u8, (least, most): (u8, u8), home: u8, snap: bool) {
    let p = ui.painter();
    let side = (r.width() * 0.4).min(150.);
    fit(p, Rect::from_min_size(r.min, vec2(side - 8., r.height())), Align2::LEFT_CENTER, label, words(13.5), c::TEXT());
    let track = Rect::from_min_max(pos2(r.left() + side + 8., r.center().y - 2.5), pos2(r.right() - 58., r.center().y + 2.5));
    let res = ui.interact(track.expand2(vec2(10., 12.)), ui.scope_id().with(id), Sense::click_and_drag()).on_hover_text(super::say("Double-click to reset"));
    let span = f32::from(most - least);
    if res.double_clicked() {
        *value = home;
    } else if (res.dragged() || res.clicked()) && let Some(at) = res.interact_pointer_pos() {
        let v = least + (((at.x - track.left()) / track.width()).clamp(0., 1.) * span).round() as u8;
        *value = if snap && v.abs_diff(home) <= 3 { home } else { v };
    }
    if res.has_focus() {
        ui.memory_mut(|m| m.set_focus_lock_filter(res.id, EventFilter { horizontal_arrows: true, ..Default::default() }));
        let (up, down) = ui.input(|i| (i.num_presses(egui::Key::ArrowRight), i.num_presses(egui::Key::ArrowLeft)));
        *value = (i32::from(*value) + up as i32 - down as i32).clamp(i32::from(least), i32::from(most)) as u8;
    }
    let now = *value;
    res.widget_info(|| WidgetInfo::slider(true, f64::from(now), label));
    let f = ease_hover(&res).max(if res.has_focus() { 1. } else { 0. });
    let at = pos2(track.left() + track.width() * f32::from(now - least) / span, track.center().y);
    p.rect_filled(track, 2.5, c::OFF());
    p.rect_filled(Rect::from_min_max(track.min, pos2(at.x, track.bottom())), 2.5, c::CORAL());
    let mark = track.left() + track.width() * f32::from(home.clamp(least, most) - least) / span;
    p.rect_filled(Rect::from_center_size(pos2(mark, track.center().y), vec2(2., 12.)), 1., c::SUB());
    p.circle_filled(at, 7.5 + 1.2 * f, c::WHITE);
    p.circle_filled(at, 4.3 + 0.6 * f, c::CORAL());
    fit(p, Rect::from_min_max(pos2(r.right() - 46., r.top()), r.max), Align2::RIGHT_CENTER, &format!("{now}%"), words(13.5), c::INK());
}
