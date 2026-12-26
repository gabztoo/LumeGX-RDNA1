//! The Controls page: the device drawn with what every button does, and what changes it. A change
//! is saved as it is made, like every other of the launcher's.
#[path = "deck_texts.rs"]
mod deck_texts;
#[path = "knobs.rs"]
mod knobs;
#[path = "layout.rs"]
mod layout;
#[path = "pads.rs"]
mod pads;
#[path = "visual.rs"]
mod visual;
use super::{Align2, Rect, c, cell, fit, pos2, slot, vec2};
use crate::{gear, paths, play, settings::Settings, texts::Lang};
use eframe::egui::{self, RichText, Stroke, Ui};
use layout::*;
use pads::Live;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io,
    path::Path,
    time::{Duration, Instant},
};
thread_local! {
    static LANG: std::cell::Cell<Lang> = const { std::cell::Cell::new(Lang::En) };
}
/// A text of this page in the window's language.
fn say(en: &str) -> &str {
    deck_texts::find(LANG.get(), en).unwrap_or(en)
}
const DEVICES: [&str; 3] = ["Xbox", "PS5 / DualSense", "Keyboard & mouse"];
/// The controllers' actions as the list has them.
const ORDER: [usize; 16] = [2, 3, 4, 5, 10, 11, 14, 15, 12, 13, 6, 7, 8, 9, 1, 0];
/// The player's word on a device, over what was found.
#[derive(Default, Clone, Serialize, Deserialize, PartialEq, Debug)]
struct Choice {
    size: Option<usize>,
    thumb: Option<bool>,
}
/// `input-devices.json`: those, by the device's id, and which of several is drawn.
#[derive(Default, Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
struct Desk {
    devices: BTreeMap<String, Choice>,
    keyboard: String,
    mouse: String,
}
impl Desk {
    fn load(root: &Path) -> Self {
        let mut d: Self = std::fs::read(root.join("input-devices.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        d.devices.values_mut().for_each(|c| c.size = c.size.filter(|s| *s < gear::SIZES.len()));
        d
    }
    /// The keyboard or the mouse in use: the one chosen, else the first.
    fn pick<'a>(&self, all: &'a [gear::Device], mouse: bool) -> Option<&'a gear::Device> {
        let id = if mouse { &self.mouse } else { &self.keyboard };
        let mut of = all.iter().filter(|d| d.mouse == mouse);
        of.clone().find(|d| d.id == *id).or_else(|| of.next())
    }
    fn size(&self, d: Option<&gear::Device>) -> Option<usize> {
        d.and_then(|d| self.devices.get(&d.id).and_then(|c| c.size).or(d.size))
    }
    fn thumb(&self, d: Option<&gear::Device>) -> bool {
        // Where Windows says nothing, nothing is hidden.
        d.is_none_or(|d| self.devices.get(&d.id).and_then(|c| c.thumb).unwrap_or(d.buttons == 0 || d.buttons > 3))
    }
}
/// Waiting for a key: to put in an action's slot, or only to find it on the diagram.
struct Listen {
    target: Option<(usize, usize)>,
    /// Everything was let go of once, the click that started this included.
    armed: bool,
}
type Shelf = BTreeMap<String, Layout>;
#[derive(Default)]
pub(super) struct Deck {
    selected: [String; 3],
    draft: [Layout; 3],
    /// What the game's files hold: a draft differs from it only until it is saved, a moment later.
    base: [Layout; 3],
    /// The saved profiles of each device, and the name typed for one.
    books: [Shelf; 3],
    name: [String; 3],
    /// `input-profiles.json` is there and cannot be read: nothing is written over it.
    broken: bool,
    device: usize,
    general: bool,
    loaded: bool,
    /// What was just done to a whole layout, and the layout there was before it.
    undo: Option<(String, Layout)>,
    /// Why the last change is not saved, and when that was tried.
    trouble: Option<(String, Instant)>,
    last: Option<Instant>,
    /// An Xbox controller there is, and a DualSense.
    online: [bool; 2],
    sense: Option<pads::Sense>,
    filter: String,
    /// The list of a controller's actions is open: the diagram has them all already.
    unfolded: bool,
    view: visual::View,
    watch: gear::Watch,
    desk: Desk,
    live: Live,
    listen: Option<Listen>,
    /// The key just taken may still arrive as an event of the window.
    quiet: Option<Instant>,
}
/// What was chosen in the list of profiles.
enum Pick {
    Default,
    Load(String),
    Save(String),
    Rename(String, String),
    Delete(String),
}
fn action_name(d: usize, i: usize) -> String {
    if d == 2 { key_label(i) } else { say(LABELS[i]).into() }
}
fn box_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(c::CARD())
        .stroke(Stroke::new(1., c::CARD_LINE()))
        .corner_radius(11)
        .inner_margin(12)
}
/// A small text, on as many lines as it takes.
fn small(ui: &mut Ui, text: &str, color: egui::Color32) {
    ui.label(RichText::new(text).size(13.).color(color));
}
impl Deck {
    /// Opens on a device, for the pictures of `snapshots`.
    #[cfg(test)]
    pub(super) fn open_on(&mut self, root: &Path, s: &Settings, device: usize) {
        self.init(root, s);
        self.device = device;
    }
    fn init(&mut self, root: &Path, s: &Settings) {
        self.draft = std::array::from_fn(|i| Layout::load(root, i, s));
        self.base = self.draft.clone();
        self.desk = Desk::load(root);
        match std::fs::read(root.join("input-profiles.json")) {
            Ok(b) => match serde_json::from_slice::<[Shelf; 3]>(&b) {
                Ok(books) if books.iter().flat_map(|b| b.values()).all(Layout::valid) => {
                    self.books = books
                }
                _ => self.broken = true,
            },
            Err(e) => self.broken = e.kind() != io::ErrorKind::NotFound,
        }
        self.loaded = true;
    }
    fn write_books(&mut self, root: &Path, books: [Shelf; 3]) -> io::Result<()> {
        paths::write_whole(&root.join("input-profiles.json"), serde_json::to_vec_pretty(&books)?)?;
        self.books = books;
        Ok(())
    }
    /// A whole layout in place of the one there is, which `undo` brings back.
    fn put(&mut self, l: Layout, said: &str) {
        let before = std::mem::replace(&mut self.draft[self.device], l);
        self.undo = Some((said.into(), before));
    }
    fn profile(&mut self, root: &Path, pick: Pick) -> io::Result<()> {
        let d = self.device;
        let mut books = self.books.clone();
        match pick {
            Pick::Default => {
                self.put(Layout::default(), say("The default layout is back."));
                return Ok(());
            }
            Pick::Load(name) => {
                self.put(self.books[d][&name].clone(), &say("Profile loaded: {0}").replace("{0}", &name));
                self.name[d] = name;
                return Ok(());
            }
            Pick::Save(name) => {
                books[d].insert(name, self.draft[d].clone());
            }
            Pick::Rename(from, to) => {
                if let Some(l) = books[d].remove(&from) {
                    books[d].insert(to, l);
                }
            }
            Pick::Delete(name) => {
                books[d].remove(&name);
                self.name[d].clear();
            }
        }
        self.write_books(root, books)
    }
    /// The layout's name and, behind it, everything about profiles.
    fn profiles(&mut self, ui: &mut Ui, r: Rect, root: &Path) {
        let d = self.device;
        let default = self.draft[d] == Layout::default();
        let current = self.books[d].iter().find(|(_, l)| **l == self.draft[d]).map(|(name, _)| name.clone());
        let label = current.clone().unwrap_or_else(|| say(if default { "Default layout" } else { "Custom layout" }).into());
        let res = knobs::picker_at(ui, r, ("profiles", d), &format!("{}: {label}", say("Profile")));
        let mut pick = None;
        egui::Popup::menu(&res).align(egui::RectAlign::BOTTOM_END).width(300.).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_min_width(284.);
            ui.spacing_mut().button_padding = vec2(10., 6.);
            egui::ScrollArea::vertical().max_height(200.).show(ui, |ui| {
                if ui.selectable_label(default, say("Default layout")).clicked() {
                    pick = Some(Pick::Default);
                    ui.close();
                }
                for name in self.books[d].keys() {
                    if ui.selectable_label(!default && current.as_ref() == Some(name), name).clicked() {
                        pick = Some(Pick::Load(name.clone()));
                        ui.close();
                    }
                }
            });
            ui.separator();
            if self.broken {
                small(ui, say("The saved profiles cannot be read. Saving is off."), c::WARN());
                return;
            }
            ui.add(egui::TextEdit::singleline(&mut self.name[d]).desired_width(f32::INFINITY).char_limit(30).hint_text(say("Profile name")));
            let name = self.name[d].trim().to_owned();
            let known = self.books[d].contains_key(&name);
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(!name.is_empty(), |ui| {
                    if knobs::button(ui, "save", say(if known { "Overwrite" } else { "Save profile" }), if name.is_empty() { c::DIM() } else { c::TEXT() }).clicked() {
                        pick = Some(Pick::Save(name.clone()));
                        ui.close();
                    }
                });
                let Some(current) = current else { return };
                if !known && !name.is_empty() && knobs::button(ui, "rename", say("Rename"), c::TEXT()).clicked() {
                    pick = Some(Pick::Rename(current, name));
                    ui.close();
                } else if known && name == current && knobs::button(ui, "delete", say("Delete"), c::BAD()).clicked() {
                    pick = Some(Pick::Delete(current));
                    ui.close();
                }
            });
        });
        if let Some(pick) = pick
            && let Err(e) = self.profile(root, pick)
        {
            self.trouble = Some((e.to_string(), Instant::now()));
        }
    }
    /// The devices and, at the right, the profile in use.
    fn header(&mut self, ui: &mut Ui, root: &Path) {
        let names = [say(DEVICES[0]), say(DEVICES[1]), say(DEVICES[2]), say("Game options")];
        let widths = names.map(|n| knobs::wide(ui, n) + 24.);
        let mut row = slot(ui, knobs::TALL);
        let k = ((row.width() - 18.) / widths.iter().sum::<f32>()).min(1.);
        let mut x = row.left();
        for (i, name) in names.into_iter().enumerate() {
            let r = Rect::from_min_size(pos2(x, row.top()), vec2(widths[i] * k, row.height()));
            x = r.right() + 6.;
            let on = if i == 3 { self.general } else { !self.general && self.device == i };
            if knobs::tab_at(ui, r, ("device", i), name, on, c::SUB()).clicked() && !on {
                self.general = i == 3;
                if i < 3 {
                    self.device = i;
                }
                self.filter.clear();
                self.undo = None;
                // The options may have changed what the layout holds: read again before anything is.
                self.last = None;
            }
        }
        if self.general {
            return;
        }
        if row.right() - x < 170. {
            row = slot(ui, knobs::TALL);
            x = row.left();
        }
        let wide = (row.right() - x - 10.).min(250.);
        self.profiles(ui, Rect::from_min_max(pos2(row.right() - wide, row.top()), row.max), root);
    }
    /// What there is to know: the controller, when a change counts, and what went wrong.
    fn notes(&mut self, ui: &mut Ui, running: bool) {
        let d = self.device;
        ui.horizontal_wrapped(|ui| {
            if d < 2 {
                let on = self.online.contains(&true);
                small(
                    ui,
                    say(match self.online {
                        [true, true] => "Xbox and DualSense connected",
                        [true, false] => "Xbox / XInput connected",
                        [false, true] => "DualSense connected",
                        _ => "No controller detected",
                    }),
                    if on { c::GOOD() } else { c::DIM() },
                );
                small(ui, "\u{b7}", c::DIM());
            }
            if running {
                small(ui, say("The game is running: restart it to use what you change here."), c::WARN());
            } else {
                small(ui, say("Changes are saved as you make them, and used from the next game start."), c::SUB());
            }
        });
        if d == 1 && self.online[0] {
            small(ui, say("If Steam Input or DS4Windows runs your DualSense, the game sees an Xbox controller: use the Xbox layout then."), c::WARN());
        }
        if let Some((why, _)) = &self.trouble {
            small(ui, &say("Not saved: {0}").replace("{0}", why), c::BAD());
        }
        let mut back = false;
        if let Some((said, _)) = &self.undo {
            ui.horizontal(|ui| {
                small(ui, said, c::TEXT());
                back = knobs::button(ui, "undo", say("Undo"), c::CORAL()).clicked();
            });
        }
        if back && let Some((_, before)) = self.undo.take() {
            self.draft[d] = before;
        }
    }
    /// The size and the buttons the diagram draws: the player's word, or what was found.
    fn fit_view(&mut self) {
        self.view.size = self.desk.size(self.desk.pick(&self.watch.devices, false)).unwrap_or(0);
        self.view.thumb = self.desk.thumb(self.desk.pick(&self.watch.devices, true));
    }
    /// The keyboard and the mouse in use, and the player's corrections.
    fn gear_bar(&mut self, ui: &mut Ui, root: &Path) {
        let before = self.desk.clone();
        let all = &self.watch.devices;
        ui.horizontal_wrapped(|ui| {
            for mouse in [false, true] {
                if mouse {
                    ui.add_space(14.);
                }
                let of: Vec<_> = all.iter().filter(|d| d.mouse == mouse).collect();
                let now = self.desk.pick(all, mouse);
                ui.colored_label(c::DIM(), say(if mouse { "Mouse" } else { "Keyboard" }));
                match now {
                    None => {
                        ui.colored_label(c::SUB(), say("not detected"));
                    }
                    Some(d) if of.len() < 2 => {
                        ui.label(RichText::new(&d.name).strong());
                    }
                    Some(d) => {
                        let res = knobs::picker(ui, ("device", mouse), &d.name);
                        knobs::list(&res, 260., |ui| {
                            for (n, o) in of.iter().enumerate() {
                                ui.push_id(n, |ui| {
                                    let id = if mouse { &mut self.desk.mouse } else { &mut self.desk.keyboard };
                                    if ui.selectable_label(o.id == d.id, &o.name).clicked() {
                                        *id = o.id.clone();
                                        ui.close();
                                    }
                                });
                            }
                        });
                    }
                }
                let id = now.map_or(String::new(), |d| d.id.clone());
                if mouse {
                    let thumb = self.desk.thumb(now);
                    let res = knobs::picker(ui, "thumb", say(if thumb { "5 buttons" } else { "3 buttons" }))
                        .on_hover_text(say("Windows passes five mouse buttons to games. Set any further ones to a key in the mouse's own software, then bind that key here."));
                    knobs::list(&res, 220., |ui| {
                        for (v, name) in [(true, "5 buttons (thumb buttons)"), (false, "3 buttons")] {
                            if ui.selectable_label(thumb == v, say(name)).clicked() {
                                self.desk.devices.entry(id.clone()).or_default().thumb = Some(v);
                                ui.close();
                            }
                        }
                    });
                } else {
                    let size = self.desk.size(now);
                    let res = knobs::picker(ui, "size", say(size.map_or("Choose size", |s| gear::SIZES[s])))
                        .on_hover_text(say(if size.is_some() { "Recognized by its model. Change it here if it is wrong." } else { "This model is not known: choose its size once, and it is remembered." }));
                    knobs::list(&res, 160., |ui| {
                        for (n, name) in gear::SIZES.iter().enumerate() {
                            if ui.selectable_label(size == Some(n), say(name)).clicked() {
                                self.desk.devices.entry(id.clone()).or_default().size = Some(n);
                                ui.close();
                            }
                        }
                    });
                }
            }
        });
        if self.desk != before {
            let kept = serde_json::to_vec_pretty(&self.desk).map_err(io::Error::from).and_then(|b| paths::write_whole(&root.join("input-devices.json"), b));
            if let Err(e) = kept {
                self.trouble = Some((e.to_string(), Instant::now()));
            }
        }
    }
    /// Whether keys pressed now are for a binding, and not for the window (Enter is PLAY).
    pub(super) fn listening(&self) -> bool {
        self.listen.is_some() || self.quiet.is_some_and(|t| t.elapsed() < Duration::from_millis(500))
    }
    /// The question "press a key", and its answer.
    fn hear(&mut self, ui: &Ui, held: fn() -> Option<&'static str>) {
        let Some(l) = &mut self.listen else { return };
        let ctx = ui.ctx().clone();
        ctx.request_repaint_after(Duration::from_millis(10));
        let title = match l.target {
            Some((i, _)) => say("Press a key for \u{201c}{0}\u{201d}").replace("{0}", &key_label(i)),
            None => say("Press a key to find it").into(),
        };
        let cancel = egui::Modal::new(egui::Id::unique("press a key"))
            .show(&ctx, |ui| {
                ui.set_width(330.);
                ui.vertical_centered(|ui| {
                    ui.add_space(8.);
                    ui.label(RichText::new(title).size(18.).strong());
                    ui.colored_label(c::SUB(), say("Any key or mouse button, Esc included"));
                    ui.add_space(10.);
                    super::button(ui, say("Cancel"), false, 110., 34.)
                })
                .inner
            })
            .inner;
        let on_cancel = ctx.pointer_latest_pos().is_some_and(|p| cancel.rect.contains(p));
        if cancel.clicked() || !ctx.input(|i| i.focused) {
            self.listen = None;
            return;
        }
        let got = held();
        if !l.armed {
            l.armed = got.is_none();
            return;
        }
        let Some(k) = got.filter(|k| *k != "MOUSE1" || !on_cancel) else { return };
        if let Some((i, slot)) = l.target {
            set_slot(&mut self.draft[2], i, slot, k);
        }
        // Shown where that key is drawn: among the main ones, if the keyboard has it there.
        self.view.numpad = !k.starts_with("MOUSE") && !gear::rows(self.view.size).iter().any(|r| gear::keys(r).any(|(n, _)| n == k));
        self.selected[2] = k.into();
        self.listen = None;
        self.quiet = Some(Instant::now());
        ctx.request_repaint();
    }
    /// Once a second: which devices there are, and what the game or the options beside this have
    /// written since. (A keyboard or controller is asked its name only when one came or went.)
    fn look(&mut self, root: &Path, s: &Settings) {
        if self.last.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        self.last = Some(Instant::now());
        self.watch.look();
        self.online = [pads::xbox().is_some(), !self.watch.senses.is_empty()];
        self.sense = match self.watch.senses.first().filter(|_| self.device == 1) {
            None => None,
            Some(path) => self.sense.take().filter(|s| s.is_of(path) && s.live().is_some()).or_else(|| Some(pads::Sense::open(path))),
        };
        if self.loaded {
            for i in 0..3 {
                if self.draft[i] == self.base[i] {
                    self.base[i] = Layout::load(root, i, s);
                    self.draft[i] = self.base[i].clone();
                }
            }
        }
    }
    /// A held controller lights the diagram, and a press selects the button.
    fn follow(&mut self, ui: &Ui) {
        let d = self.device;
        let now = if d == 2 || !ui.input(|i| i.focused) {
            None
        } else {
            let own = self.sense.as_ref().filter(|_| d == 1).and_then(pads::Sense::live);
            own.or_else(|| self.online[0].then(pads::xbox).flatten())
        };
        if let Some(now) = &now {
            if let Some(i) = (0..16).find(|&i| now.down[i] && !self.live.down[i]) {
                self.selected[d] = [X, PS][d][i].into();
            }
            ui.ctx().request_repaint_after(Duration::from_millis(16));
        }
        self.live = now.unwrap_or_default();
    }
    /// The sticks' and triggers' dead zones and speed, or the mouse's.
    fn tuning(&mut self, ui: &mut Ui, root: &Path) {
        let d = self.device;
        box_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            if d == 2 {
                self.gear_bar(ui, root);
                let l = &mut self.draft[d];
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(c::DIM(), say("Mouse sensitivity"));
                    for (i, v) in play::MOUSE_SENS.iter().enumerate() {
                        if knobs::tab(ui, ("sense", i), v, l.mouse == i, c::SUB()).clicked() {
                            l.mouse = i;
                        }
                    }
                    ui.add_space(14.);
                    knobs::switch(ui, "invert", say("Invert Y"), &mut l.invert);
                });
                return;
            }
            let l = &mut self.draft[d];
            let count = if ui.available_width() >= 575. { 2 } else { 1 };
            for sides in [0, 1].chunks(count) {
                let row = slot(ui, 94.);
                for &side in sides {
                    let r = cell(row, side % count, count);
                    stick(ui, Rect::from_min_size(r.min, vec2(92., r.height())), side, l.tune[side], self.live.sticks[side]);
                    for (n, name) in TUNE.iter().enumerate() {
                        let i = n * 2 + side;
                        let line = Rect::from_min_max(pos2(r.left() + 106., r.top() + n as f32 * 31.), pos2(r.right(), r.top() + n as f32 * 31. + 30.));
                        knobs::slider(ui, line, ("tune", i), say(name), &mut l.tune[i], range(i));
                    }
                }
            }
            small(ui, say("The game already ignores about the first quarter of a stick's way, at 0% too. Raise its dead zone only if it still drifts."), c::SUB());
        });
    }
    /// Every action with what it is on. A controller's stand around its picture already: folded.
    fn bindings(&mut self, ui: &mut Ui) {
        let d = self.device;
        let total = if d == 2 { CLASSIC.len() } else { 16 };
        let warnings = (0..total).filter(|i| self.draft[d].conflict(d, *i).is_some()).count();
        ui.horizontal_wrapped(|ui| {
            if d == 2 {
                ui.label(RichText::new(say("Bindings")).size(17.).strong());
            } else {
                let name = format!("{}  {}", if self.unfolded { "\u{2212}" } else { "+" }, say("All bindings as a list"));
                if knobs::button(ui, "unfold", &name, c::TEXT()).clicked() {
                    self.unfolded = !self.unfolded;
                }
            }
            if d == 2 || self.unfolded {
                ui.add(egui::TextEdit::singleline(&mut self.filter).desired_width(155.).hint_text(say("Filter actions")));
            }
            if warnings > 0 {
                ui.colored_label(c::WARN(), say("Shared bindings: {0}").replace("{0}", &warnings.to_string()));
            } else {
                ui.colored_label(c::SUB(), say("No conflicts"));
            }
        });
        if d < 2 && !self.unfolded {
            return;
        }
        let pattern = self.filter.trim().to_lowercase();
        let ids: Vec<_> = (0..total).map(|k| if d == 2 { k } else { ORDER[k] }).filter(|&i| action_name(d, i).to_lowercase().contains(&pattern)).collect();
        if ids.is_empty() {
            ui.label(say("No matching actions"));
        }
        let n = if ui.available_width() > 760. { 2 } else { 1 };
        for section in 0..if d == 2 { 3 } else { 1 } {
            let ids: Vec<_> = ids.iter().copied().filter(|&i| d != 2 || visual::group(i) == section).collect();
            if d == 2 && !ids.is_empty() {
                ui.add_space(4.);
                ui.label(RichText::new(say(visual::LAYERS[section + 1])).strong().color(c::SUB()));
            }
            for pair in ids.chunks(n) {
                let warned: Vec<_> = pair.iter().map(|&i| self.warning(i)).collect();
                let row = slot(ui, if warned.iter().any(Option::is_some) { 66. } else { 48. });
                for (at, (&i, warned)) in pair.iter().zip(warned).enumerate() {
                    self.binding(ui, cell(row, at, n), i, warned);
                }
            }
        }
    }
    /// What is wrong with an action's keys, if anything.
    fn warning(&self, i: usize) -> Option<String> {
        let (d, l) = (self.device, &self.draft[self.device]);
        if d == 2 && self.view.out_of_reach(&l.keys[i]) {
            return Some(say("Not on your keyboard or mouse without Fn").into());
        }
        l.conflict(d, i).map(|j| say("Also bound to {0}").replace("{0}", &action_name(d, j)))
    }
    /// One action, and the buttons that change what it is on.
    fn binding(&mut self, ui: &Ui, r: Rect, i: usize, warned: Option<String>) {
        let d = self.device;
        knobs::card(ui, r, false);
        let line = Rect::from_min_size(r.min + vec2(0., 8.), vec2(r.width(), knobs::TALL));
        if let Some(text) = &warned {
            fit(ui.painter(), Rect::from_min_max(pos2(r.left() + 14., line.bottom() + 1.), r.max - vec2(8., 5.)), Align2::LEFT_CENTER, text, egui::FontId::proportional(12.5), c::WARN());
        }
        let l = &mut self.draft[d];
        let mut right = line.right() - 8.;
        let mut take = |width: f32| {
            let at = Rect::from_min_max(pos2(right - width, line.top()), pos2(right, line.bottom()));
            right = at.left() - 4.;
            at
        };
        if d == 2 {
            for slot in (0..if one_key(i) { 1 } else { 2 }).rev() {
                let k = l.keys[i].split(',').nth(slot).map_or("none", str::trim).to_string();
                let pick = knobs::picker_at(ui, take(28.), ("key list", i, slot), "");
                knobs::list(&pick, 170., |ui| {
                    for v in KEYS.split_whitespace() {
                        if ui.selectable_label(k == v, visual::cap(v)).clicked() {
                            set_slot(l, i, slot, v);
                            ui.close();
                        }
                    }
                });
                let tone = if k.eq_ignore_ascii_case("none") { c::DIM() } else { c::TEXT() };
                if knobs::button_at(ui, take(92.), ("key", i, slot), &visual::cap(&k), tone).on_hover_text(say("Click, then press the new key")).clicked() {
                    self.listen = Some(Listen { target: Some((i, slot)), armed: false });
                }
            }
        } else {
            let names = [X, PS][d];
            let pick = knobs::picker_at(ui, take(130.), ("button", d, i), say(names[usize::from(l.pad[i])]));
            knobs::list(&pick, 170., |ui| {
                for (k, v) in names.iter().enumerate() {
                    if ui.selectable_label(usize::from(l.pad[i]) == k, say(v)).clicked() {
                        l.pad[i] = k as u8;
                        ui.close();
                    }
                }
            });
        }
        let mut left = line.left() + 14.;
        if d < 2 {
            if l.pad[i] < 16 {
                visual::glyph(ui.painter(), pos2(left + 14., line.center().y), d, l.pad[i].into(), 17., c::TEXT());
            }
            left += 40.;
        }
        fit(ui.painter(), Rect::from_min_max(pos2(left, line.top()), pos2(right - 4., line.bottom())), Align2::LEFT_CENTER, &action_name(d, i), egui::FontId::proportional(14.), c::TEXT());
    }
    /// Writes what was changed. PLAY asks for it too: the game reads the files as it starts.
    pub(super) fn keep(&mut self, root: &Path, s: &mut Settings) -> io::Result<()> {
        for d in 0..3 {
            if self.draft[d] != self.base[d] {
                self.draft[d].apply(root, d, s)?;
                self.base[d] = self.draft[d].clone();
            }
        }
        Ok(())
    }
    /// [`Self::keep`], once the mouse lets go of what it changes; a failure is tried again.
    fn save(&mut self, ui: &Ui, root: &Path, s: &mut Settings) {
        let wait = self.trouble.as_ref().is_some_and(|(_, at)| at.elapsed() < Duration::from_secs(2));
        if self.draft == self.base || wait || ui.input(|i| i.pointer.any_down()) {
            return;
        }
        self.trouble = self.keep(root, s).err().map(|e| (e.to_string(), Instant::now()));
    }
    /// The page. True on its options' tab, which the caller draws. `running`: the game is.
    pub(super) fn show(&mut self, ui: &mut Ui, root: &Path, s: &mut Settings, lang: Lang, running: bool) -> bool {
        LANG.set(lang);
        self.look(root, s);
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        if self.listening() {
            ui.ctx().input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Key { .. } | egui::Event::Text(_))));
        }
        self.hear(ui, held);
        if !self.loaded {
            self.init(root, s);
            if self.online[1] && !self.online[0] {
                self.device = 1
            }
            // For screenshots and support: the tab, and the part of the keyboard, it opens on.
            for arg in std::env::args().skip(1) {
                match arg.as_str() {
                    "--controls-tab=xbox" => self.device = 0,
                    "--controls-tab=dualsense" => self.device = 1,
                    "--controls-tab=keyboard" => self.device = 2,
                    "--controls-tab=options" => self.general = true,
                    "--controls-tab=numpad" => (self.device, self.view.numpad, self.view.layer) = (2, true, 3),
                    _ => {}
                }
            }
        }
        self.header(ui, root);
        if self.general {
            ui.add_space(6.);
            return true;
        }
        let d = self.device;
        self.notes(ui, running);
        self.fit_view();
        self.follow(ui);
        visual::show(ui, d, &mut self.draft[d], &mut self.selected[d], &mut self.view, &self.live);
        if std::mem::take(&mut self.view.find) {
            self.listen = Some(Listen { target: None, armed: false });
        }
        ui.add_space(3.);
        self.tuning(ui, root);
        ui.add_space(6.);
        self.bindings(ui);
        self.save(ui, root, s);
        false
    }
}
/// A stick where it is held, in its dead zone or out of it.
fn stick(ui: &Ui, b: Rect, side: usize, dead: u8, v: [f32; 2]) {
    let p = ui.painter();
    let (at, r) = (b.center() - vec2(0., 8.), 38.);
    p.circle(at, r, c::PAGE(), Stroke::new(1.5, c::FIELD_LINE()));
    for v in [vec2(r, 0.), vec2(0., r)] {
        p.line_segment([at - v, at + v], Stroke::new(1., c::LINE()));
    }
    p.circle(at, r * f32::from(dead) / 100., c::ACCENT().gamma_multiply(0.35), Stroke::new(1., c::FOCUS()));
    p.circle_filled(at + vec2(v[0], -v[1]) * r, 5., if v[0].hypot(v[1]) * 100. > f32::from(dead) { c::GOOD() } else { c::SUB() });
    p.text(pos2(b.center().x, b.bottom() - 7.), Align2::CENTER_CENTER, say(["Left", "Right"][side]), egui::FontId::proportional(13.), c::SUB());
}
#[cfg(test)]
mod deck_tests {
    use super::*;
    /// Every text of the page is in the table of its translations, and none is in it for nothing.
    #[test]
    fn every_text_of_the_page_is_translated() {
        let sources = [include_str!("deck.rs"), include_str!("layout.rs"), include_str!("visual.rs")].map(|s| s.replace("\\u{201c}", "\u{201c}").replace("\\u{201d}", "\u{201d}"));
        for (en, all) in deck_texts::TEXTS {
            assert_eq!(deck_texts::TEXTS.iter().filter(|t| t.0 == *en).count(), 1, "{en}");
            assert!(all.iter().all(|s| !s.is_empty() && s.contains("{0}") == en.contains("{0}")), "{en}");
        }
        let known = |en: &str| deck_texts::find(Lang::De, en).is_some();
        for source in &sources {
            for text in source.split("say(\"").skip(1).map(|s| s.split('"').next().unwrap()) {
                assert!(known(text), "{text}");
            }
        }
        LANG.set(Lang::En);
        for text in (0..CLASSIC.len()).map(key_label).chain(LABELS.iter().chain(&TUNE).chain(&visual::LAYERS).chain(&visual::SHORT).chain(&DEVICES[2..]).map(|s| s.to_string())) {
            assert!(known(&text), "{text}");
        }
    }
    #[test]
    fn all_bindings_and_named_profiles_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "deck-roundtrip-{}-{}",
            std::process::id(),
            crate::paths::unix_now()
        ));
        std::fs::create_dir(&dir).unwrap();
        let mut s = Settings::default();
        let mut deck = Deck::default();
        deck.init(&dir, &s);
        for d in 0..3 {
            deck.device = d;
            let l = &mut deck.draft[d];
            if d == 2 {
                std::fs::write(dir.join("controls.ini"), "custom_keep = untouched\n").unwrap();
                for i in 0..CLASSIC.len() {
                    l.keys[i] = "MOUSE1, K".into();
                    l.apply(&dir, d, &mut s).unwrap();
                    assert_eq!(Layout::load(&dir, d, &s), *l);
                }
                assert_eq!(s.get("keyboard"), "custom");
                assert!(l.conflict(2, 0).is_some());
                for k in KEYS.split_whitespace() {
                    l.keys[0] = k.into();
                    l.apply(&dir, d, &mut s).unwrap();
                    assert_eq!(Layout::load(&dir, d, &s), *l);
                }
                for n in 0..6 {
                    l.mouse = n;
                    l.invert = !l.invert;
                    l.apply(&dir, d, &mut s).unwrap();
                    assert_eq!(Layout::load(&dir, d, &s), *l);
                }
                assert_eq!(
                    play::ini_values(&dir.join("controls.ini"))["custom_keep"],
                    "untouched"
                );
            } else {
                for i in 0..16 {
                    l.pad[i] = ((i + 1) % 16) as u8;
                    if i == 0 {
                        assert!(l.conflict(d, 0).is_some())
                    }
                }
                l.tune = [10 + d as u8, 20, 30, 40, 130, 75];
                l.apply(&dir, d, &mut s).unwrap();
            }
            deck.profile(&dir, Pick::Save("Test".into())).unwrap();
        }
        let mut fresh = Deck::default();
        fresh.init(&dir, &s);
        for d in 0..3 {
            assert_eq!(fresh.draft[d], deck.draft[d]);
            assert_eq!(fresh.books[d]["Test"], deck.draft[d]);
            Layout::default().apply(&dir, d, &mut s).unwrap();
            assert_eq!(Layout::load(&dir, d, &s), Layout::default());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
    /// The very line larp's `profiles.rs` is tested with: what is saved here is what it reads.
    #[test]
    fn a_controller_layout_is_saved_as_the_game_reads_it() {
        let dir = std::env::temp_dir().join(format!("deck-line-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut l = Layout::default();
        l.pad.swap(2, 3);
        l.tune = [10, 20, 0, 5, 130, 75];
        l.apply(&dir, 1, &mut Settings::default()).unwrap();
        let text = std::fs::read_to_string(dir.join("gamepads.ini")).unwrap();
        assert_eq!(text.replace("\r\n", "\n"), include_str!("../../../crates/larp-hle/src/modules/gameinput/gamepads_test.ini").replace("\r\n", "\n"));
        // A file with less in it, with more, or with a value that makes no sense: the rest is read.
        std::fs::write(dir.join("gamepads.ini"), "dualsense.a = b\ndualsense.new_thing = 7\ndualsense.b = nonsense\ndualsense.left_stick_dead_zone = 95\ndualsense.right_stick_dead_zone = 12\n").unwrap();
        let mut want = Layout::default();
        (want.pad[2], want.tune[1]) = (3, 12);
        assert_eq!(Layout::load(&dir, 1, &Settings::default()), want);
        std::fs::remove_dir_all(dir).unwrap();
    }
    /// There is no Apply: the page writes a change by itself, once the mouse button is up.
    #[test]
    fn a_change_is_saved_without_being_asked() {
        let dir = std::env::temp_dir().join(format!("deck-saves-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = egui::Context::default();
        super::super::fonts(&ctx);
        let (mut deck, mut s) = (Deck::default(), Settings::default());
        deck.init(&dir, &s);
        let mut frame = |deck: &mut Deck, events| {
            let input = egui::RawInput { focused: true, events, ..Default::default() };
            ctx.run_ui(input, |ui| deck.save(ui, &dir, &mut s)).textures_delta.clear();
        };
        let button = |pressed| egui::Event::PointerButton { pos: pos2(5., 5.), button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let file = dir.join("gamepads.ini");
        frame(&mut deck, vec![]);
        assert!(!file.exists(), "nothing changed, nothing written");
        frame(&mut deck, vec![egui::Event::PointerMoved(pos2(5., 5.)), button(true)]);
        deck.draft[1].tune[0] = 25;
        frame(&mut deck, vec![]);
        assert!(!file.exists(), "a slider still held");
        frame(&mut deck, vec![button(false)]);
        assert_eq!(Layout::load(&dir, 1, &Settings::default()).tune[0], 25);
        assert_eq!(deck.draft, deck.base);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn every_key_has_a_code_of_its_own() {
        let mut seen = BTreeMap::new();
        for k in KEYS.split_whitespace().skip(1) {
            match vk(k) {
                Some(v) => assert_eq!(seen.insert(v, k), None, "{k}"),
                None => assert!(["LSHIFT", "RSHIFT", "LCTRL", "RCTRL", "LALT", "RALT"].contains(&k), "{k}"),
            }
        }
        assert_eq!([vk("F1"), vk("F12"), vk("NUM0"), vk("NUM9"), vk("A"), vk("0")], [Some(112), Some(123), Some(96), Some(105), Some(65), Some(48)]);
    }
    #[test]
    fn a_slot_takes_a_key_without_losing_the_other() {
        let at = |k: &str| CLASSIC.iter().position(|v| v.0 == k).unwrap();
        let mut l = Layout::default();
        let i = at("view");
        set_slot(&mut l, i, 1, "F5");
        assert_eq!(l.keys[i], "V, F5");
        set_slot(&mut l, i, 0, "F5");
        assert_eq!(l.keys[i], "F5");
        set_slot(&mut l, i, 0, "none");
        assert_eq!(l.keys[i], "none");
        set_slot(&mut l, at("handbrake"), 1, "B");
        assert_eq!(l.keys[at("handbrake")], "B");
    }
    #[test]
    fn a_pressed_key_is_bound_once_the_click_that_asked_is_over() {
        let ctx = egui::Context::default();
        super::super::fonts(&ctx);
        let mut deck = Deck::default();
        let i = CLASSIC.iter().position(|v| v.0 == "horn").unwrap();
        let hear = |deck: &mut Deck, held: fn() -> Option<&'static str>| {
            let input = egui::RawInput { focused: true, ..Default::default() };
            ctx.run_ui(input, |ui| deck.hear(ui, held)).textures_delta.clear();
        };
        deck.listen = Some(Listen { target: Some((i, 1)), armed: false });
        // The mouse button of that click, still down, is no answer.
        hear(&mut deck, || Some("MOUSE1"));
        assert_eq!(deck.draft[2], Layout::default());
        hear(&mut deck, || None);
        assert!(deck.listening());
        hear(&mut deck, || Some("ENTER"));
        assert_eq!(deck.draft[2].keys[i], "G, ENTER");
        assert_eq!(deck.selected[2], "ENTER");
        // The window must not take that Enter for PLAY.
        assert!(deck.listen.is_none() && deck.listening());
        deck.listen = Some(Listen { target: None, armed: true });
        hear(&mut deck, || Some("NUM8"));
        assert!(deck.view.numpad && deck.selected[2] == "NUM8");
        assert_eq!(deck.draft[2].keys[i], "G, ENTER");
    }
    #[test]
    fn the_players_word_on_a_device_is_kept_and_wins() {
        let dev = |id: &str, mouse, buttons, size| gear::Device { id: id.into(), name: id.into(), mouse, buttons, size };
        let all = [dev("k1", false, 0, Some(4)), dev("k2", false, 0, None), dev("m1", true, 3, None), dev("m2", true, 5, None)];
        let mut desk = Desk::default();
        assert_eq!(desk.size(desk.pick(&all, false)), Some(4));
        assert!(!desk.thumb(desk.pick(&all, true)) && desk.thumb(None));
        desk.keyboard = "k2".into();
        assert_eq!(desk.size(desk.pick(&all, false)), None);
        desk.devices.entry("k2".into()).or_default().size = Some(1);
        desk.devices.entry("m1".into()).or_default().thumb = Some(true);
        assert_eq!(desk.size(desk.pick(&all, false)), Some(1));
        assert!(desk.thumb(desk.pick(&all, true)));
        let back: Desk = serde_json::from_slice(&serde_json::to_vec(&desk).unwrap()).unwrap();
        assert_eq!(back, desk);
        // The one chosen is unplugged: the other is drawn.
        assert_eq!(desk.pick(&all[..1], false).unwrap().id, "k1");
    }
}
