//! The editors the Controls page opens: of the keys, and of a controller's buttons. The device is drawn
//! with what every button does, and what changes it; the same as a list is a view beside it. A change is
//! saved as it is made, like every other of the launcher's.
//!
//! What they are drawn with is the kit's (`kit.rs`): a module below `ui` sees its free functions, and
//! `knobs.rs` gives them the names and the readers' words this one uses.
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
use super::{field_box, Align2, Rect, c, cell, cut, face, fit, heading, pos2, slot, vec2};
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
const DEVICES: [&str; 2] = ["Xbox", "PS5 / DualSense"];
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
    /// The player's keys that made room for others, by when they were last changed: read as the list of layouts opens.
    kept: Vec<(String, Layout)>,
    /// `input-profiles.json` is there and cannot be read: nothing is written over it.
    broken: bool,
    device: usize,
    loaded: bool,
    /// An Open action from search may arrive before the first Controls frame.
    pending_editor: Option<bool>,
    /// Consent to replace this particular layout, for this visit to the editor.
    own_keys: Option<String>,
    /// The keyboard's scheme as the page last saw it, and the built-in one a change of a key
    /// made Custom from: with its keys back, it is the scheme again.
    scheme: String,
    based_on: Option<String>,
    /// What was just done to a whole layout, and the layout there was before it.
    undo: Option<(String, Layout)>,
    /// The layouts there were before each change saved, to step back to (Ctrl+Z), and those
    /// stepped back from; and the devices whose next save is such a step, not a change.
    steps: Vec<(usize, Layout)>,
    again: Vec<(usize, Layout)>,
    stepped: [bool; 3],
    /// Why the last change is not saved, and when that was tried.
    trouble: Option<(String, Instant)>,
    last: Option<Instant>,
    /// An Xbox controller there is, and a DualSense.
    online: [bool; 2],
    sense: Option<pads::Sense>,
    filter: String,
    /// Every action as a list is shown, in place of the picture.
    listed: bool,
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
    Kept(usize),
    Save(String),
    Rename(String, String),
    Delete(String),
}
fn action_name(d: usize, i: usize) -> String {
    if d == 2 { key_label(i) } else { say(LABELS[i]).into() }
}
fn box_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(c::well(62))
        .stroke(Stroke::new(1., c::haze(24)))
        .corner_radius(12)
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
        if !self.loaded {
            self.init(root, s);
        }
        self.pending_editor = None;
        self.device = device;
    }
    /// A new visit must not inherit a pending binding or permission to replace a layout.
    pub(super) fn leave_editor(&mut self) {
        self.own_keys = None;
        self.pending_editor = None;
        self.listen = None;
        self.undo = None;
    }
    /// Takes the last change of a layout back, or makes it again.
    pub(super) fn step(&mut self, back: bool) {
        let Some((d, l)) = (if back { self.steps.pop() } else { self.again.pop() }) else { return };
        let was = std::mem::replace(&mut self.draft[d], l);
        if back { self.again.push((d, was)) } else { self.steps.push((d, was)) }
        (self.stepped[d], self.undo, self.device, self.listen) = (true, None, d, None);
    }
    /// Whether the one edited is the keyboard.
    pub(super) fn on_keys(&self) -> bool {
        self.device == 2
    }
    /// "Find by pressing" was pressed.
    #[cfg(test)]
    pub(super) fn ask_for_a_key(&mut self) {
        self.listen = Some(Listen { target: None, armed: false });
    }
    /// One of the views of `snapshots`, by its picture's name.
    #[cfg(test)]
    pub(super) fn pose(&mut self, name: &str) {
        self.listed = name.ends_with("-list");
        self.view.numpad = name.ends_with("-numpad");
        if name.ends_with("-all") {
            self.view.layer = 0;
        }
        if name.ends_with("-changed") {
            self.draft[2].keys[5] = "N".into();
        }
    }
    /// The controller there is, by its name; none: "".
    pub(super) fn connected(&self) -> &'static str {
        match self.online {
            [true, true] => "Xbox + DualSense",
            [true, false] => "Xbox",
            [false, true] => "DualSense",
            _ => "",
        }
    }
    /// The editor: of the keys, or of the controller there is.
    pub(super) fn edit(&mut self, keys: bool) {
        self.leave_editor();
        if !self.loaded {
            self.pending_editor = Some(keys);
            return;
        }
        self.device = if keys { 2 } else { usize::from(self.online[1] && !self.online[0]) };
        (self.last, self.listed) = (None, false);
        self.filter.clear();
    }
    /// The keys played with are not those shown here, and the player has not asked to edit these.
    fn others(&self, s: &Settings) -> bool {
        let scheme = s.get("keyboard");
        scheme == "darner" && self.own_keys.as_deref() != Some(scheme)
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
        // Keys that no layout has are kept before a whole other layout takes their place.
        if d == 2 && matches!(pick, Pick::Default | Pick::Load(_) | Pick::Kept(_)) && self.unsaved() {
            play::keep_own_keys(&root.join("controls.ini"))?;
        }
        match pick {
            Pick::Default => {
                self.put(Layout::default(), say("The default layout is back."));
                return Ok(());
            }
            Pick::Load(name) => {
                self.put(self.books[d][&name].clone(), &say("Layout loaded: {0}").replace("{0}", &name));
                self.name[d] = name;
                return Ok(());
            }
            Pick::Kept(i) => {
                let Some((when, l)) = self.kept.get(i).cloned() else { return Ok(()) };
                self.put(l, &say("Layout loaded: {0}").replace("{0}", &when));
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
    /// The layout is neither the default one nor a saved profile.
    fn unsaved(&self) -> bool {
        let l = &self.draft[self.device];
        // A built-in scheme's keys are nobody's to save.
        if self.device == 2 && layout::preset(&self.scheme).is_some_and(|keys| keys == l.keys) {
            return false;
        }
        *l != Layout::default() && !self.books[self.device].values().any(|b| b == l)
    }
    /// The layout's name and, behind it, everything about profiles.
    fn profiles(&mut self, ui: &mut Ui, r: Rect, root: &Path) {
        let d = self.device;
        let default = self.draft[d] == Layout::default();
        let current = self.books[d].iter().find(|(_, l)| **l == self.draft[d]).map(|(name, _)| name.clone());
        // The keys of a scheme are that scheme's, by its name.
        let scheme = (d == 2 && layout::preset(&self.scheme).is_some_and(|keys| keys == self.draft[d].keys)).then_some(if self.scheme == "modern" { "Modern PC" } else { "Classic PC" });
        let label = scheme.map(str::to_owned).or_else(|| current.clone()).unwrap_or_else(|| say(if default { "Default layout" } else { "Custom layout" }).into());
        // Choosing a profile and keeping profiles are two things: the list under its name, and
        // saving, renaming and deleting behind the button beside it.
        // A layout not yet kept says so: the same button, by its name.
        let unsaved = current.is_none() && !default && scheme.is_none() && !self.broken;
        let more = Rect::from_min_max(pos2(r.right() - if unsaved { knobs::wide(ui, say("Save layout")) + 26. } else { 34. }, r.top()), r.max);
        let r = Rect::from_min_max(r.min, pos2(more.left() - 6., r.bottom()));
        let res = knobs::picker_at(ui, r, ("profiles", d), &label);
        let keep = if unsaved {
            knobs::button_at(ui, more, ("profiles_keep", d), say("Save layout"), c::CORAL())
        } else {
            let keep = ui.interact(more, ui.scope_id().with(("profiles_keep", d)), egui::Sense::click()).on_hover_text(say("Save layout"));
            ui.painter().rect_filled(more, 8., c::raised(if keep.hovered() { 42 } else { 20 }));
            ui.painter().rect_stroke(more, 8., egui::Stroke::new(1., c::haze(34)), egui::StrokeKind::Inside);
            for i in -1..=1 {
                ui.painter().circle_filled(more.center() + vec2(5. * i as f32, 0.), 1.6, c::TEXT());
            }
            keep
        };
        let mut pick = None;
        if res.clicked() {
            self.kept = if d == 2 { Layout::kept(root, &self.draft[d]) } else { Vec::new() };
            // (Those in use, or saved under a name, are there already.)
            self.kept.retain(|(_, l)| l.keys != self.draft[d].keys && !self.books[d].values().any(|b| b.keys == l.keys));
        }
        egui::Popup::menu(&res).align(egui::RectAlign::BOTTOM_END).width(300.).frame(super::menu_frame()).show(|ui| {
            super::page_words(ui, 1.);
            egui::containers::menu::menu_style(ui.style_mut());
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
                for (i, (when, _)) in self.kept.iter().enumerate() {
                    if ui.selectable_label(false, format!("{} · {when}", say("Custom layout"))).clicked() {
                        pick = Some(Pick::Kept(i));
                        ui.close();
                    }
                }
            });
        });
        egui::Popup::menu(&keep).align(egui::RectAlign::BOTTOM_END).width(300.).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).frame(super::menu_frame()).show(|ui| {
            super::page_words(ui, 1.);
            ui.set_min_width(284.);
            ui.spacing_mut().button_padding = vec2(10., 6.);
            if self.broken {
                small(ui, say("The saved layouts cannot be read. Saving is off."), c::WARN());
                return;
            }
            ui.add(egui::TextEdit::singleline(&mut self.name[d]).desired_width(f32::INFINITY).char_limit(30).hint_text(say("Layout name")));
            let name = self.name[d].trim().to_owned();
            let known = self.books[d].contains_key(&name);
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(!name.is_empty(), |ui| {
                    if knobs::button(ui, "save", say(if known { "Overwrite" } else { "Save layout" }), if name.is_empty() { c::DIM() } else { c::TEXT() }).clicked() {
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
    /// The controllers, or none for the keys; the picture or the list; and, at the right, the layout in
    /// use. In a low window its end is the pop-up's x's, and what was just done stands in it.
    fn header(&mut self, ui: &mut Ui, root: &Path, s: &Settings, low: bool) {
        let pads = if self.device == 2 { &DEVICES[..0] } else { &DEVICES[..] };
        let views = [say("Picture"), say("List")];
        let widths: Vec<f32> = pads.iter().copied().chain(views).map(|n| knobs::wide(ui, n) + 26.).collect();
        let mut row = slot(ui, knobs::TALL);
        row.max.x -= if low { 34. } else { 0. };
        let mut x = row.left();
        let k = ((row.width() - 24.) / widths.iter().sum::<f32>()).min(1.);
        for (i, name) in pads.iter().enumerate() {
            let r = Rect::from_min_size(pos2(x, row.top()), vec2(widths[i] * k, row.height()));
            x = r.right() + 6.;
            let on = self.device == i;
            if knobs::tab_at(ui, r, ("device", i), name, on, c::TEXT()).clicked() && !on {
                self.leave_editor();
                self.device = i;
                self.filter.clear();
                // The page may have changed what the layout holds: read again before anything is.
                self.last = None;
            }
        }
        if !pads.is_empty() {
            ui.painter().vline(x + 4., row.y_range().shrink(6.), Stroke::new(1., c::haze(40)));
            x += 14.;
        }
        for (i, name) in views.into_iter().enumerate() {
            let r = Rect::from_min_size(pos2(x, row.top()), vec2(widths[pads.len() + i] * k, row.height()));
            x = r.right() + 6.;
            if knobs::tab_at(ui, r, ("view", i), name, self.listed == (i == 1), c::TEXT()).clicked() {
                self.listed = i == 1;
            }
        }
        if self.device == 2 && self.others(s) {
            return;
        }
        if row.right() - x < 170. {
            row = slot(ui, knobs::TALL);
            x = row.left();
        }
        let wide = (row.right() - x - 10.).min(if self.unsaved() && !low { 360. } else { 250. });
        if low && (self.undo.is_some() || self.trouble.is_some()) && let Some((text, ink)) = self.urgent(false) {
            self.told(ui, Rect::from_min_max(pos2(x + 8., row.top()), pos2(row.right() - wide - 10., row.bottom())), &text, ink);
        }
        self.profiles(ui, Rect::from_min_max(pos2(row.right() - wide, row.top()), row.max), root);
    }
    /// What went wrong, what was just done to a whole layout, or something to mind; else none, and the
    /// line has only when a change counts to say.
    fn urgent(&self, running: bool) -> Option<(String, egui::Color32)> {
        if let Some((why, _)) = &self.trouble {
            Some((say("Not saved: {0}").replace("{0}", why), c::BAD()))
        } else if let Some((said, _)) = &self.undo {
            Some((said.clone(), c::INK()))
        } else if running {
            Some((say("The game is running: restart it to use what you change here.").into(), c::WARN()))
        } else if self.device == 1 && self.online[0] {
            Some((say("If Steam Input or DS4Windows runs your DualSense, the game sees an Xbox controller: use the Xbox layout then.").into(), c::WARN()))
        } else {
            None
        }
    }
    /// One line of what there is to know: always as high, so that nothing under it moves.
    fn notes(&mut self, ui: &mut Ui, running: bool) {
        let d = self.device;
        let (text, ink) = self.urgent(running).unwrap_or_else(|| {
            let saved = say("Changes are saved as you make them, and used from the next game start.");
            let first = if d < 2 {
                say(match self.online {
                    [true, true] => "Xbox and DualSense connected",
                    [true, false] => "Xbox / XInput connected",
                    [false, true] => "DualSense connected",
                    _ => "No controller detected",
                })
                .to_owned()
            } else if let Some(name) = match self.scheme.as_str() {
                "modern" => Some("Modern PC"),
                "classic" => Some("Classic PC"),
                _ => None,
            } {
                // Which keys these are: the ones played with.
                say("{0} keys: changing one makes a Custom layout.").replace("{0}", name)
            } else {
                return (saved.to_owned(), c::SUB());
            };
            (format!("{first}  \u{b7}  {saved}"), c::SUB())
        });
        let r = slot(ui, 26.);
        self.told(ui, r, &text, ink);
    }
    /// A line of words in `r`, the whole of them under the pointer; with "Undo" while there is something
    /// to take back.
    fn told(&mut self, ui: &Ui, r: Rect, text: &str, ink: egui::Color32) {
        let back = self.trouble.is_none() && self.undo.is_some();
        let undo = knobs::wide(ui, say("Undo")) + 22.;
        let words = cut(ui.painter(), r.with_max_x(r.right() - if back { undo + 12. } else { 0. }), Align2::LEFT_CENTER, text, super::desc(), ink);
        ui.interact(words, ui.scope_id().with("notes"), egui::Sense::hover()).on_hover_text(text);
        let b = Rect::from_min_size(pos2(words.right() + 12., r.center().y - 13.), vec2(undo, 26.));
        if back && knobs::button_at(ui, b, "undo", say("Undo"), c::CORAL()).clicked() && let Some((_, before)) = self.undo.take() {
            self.draft[self.device] = before;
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
        // A key there is can be taken away here too.
        let set = l.target.filter(|&(i, slot)| self.draft[2].keys[i].split(',').nth(slot).is_some_and(|k| !k.trim().eq_ignore_ascii_case("none")));
        let ctx = ui.ctx().clone();
        ctx.request_repaint_after(Duration::from_millis(10));
        let title = match l.target {
            Some((i, _)) => say("Press a key for \u{201c}{0}\u{201d}").replace("{0}", &key_label(i)),
            None => say("Press a key to find it").into(),
        };
        let cancel = egui::Modal::new(egui::Id::unique("press a key"))
            .frame(super::pop_frame().inner_margin(14))
            .show(&ctx, |ui| {
                super::page_words(ui, 1.);
                ui.set_width(330.);
                ui.vertical_centered(|ui| {
                    ui.add_space(8.);
                    ui.label(RichText::new(title).size(18.).strong());
                    ui.colored_label(c::SUB(), say("Any key or mouse button, Esc included"));
                    ui.add_space(10.);
                    let wide = if set.is_some() { 228. } else { 110. };
                    ui.allocate_ui_with_layout(vec2(wide, 34.), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let cancel = super::button(ui, say("Cancel"), false, 110., 34.);
                        (cancel, set.map(|_| super::button(ui, say("Clear"), false, 110., 34.)))
                    })
                    .inner
                })
                .inner
            })
            .inner;
        let (cancel, clear) = cancel;
        let on_cancel = ctx.pointer_latest_pos().is_some_and(|p| cancel.rect.contains(p) || clear.as_ref().is_some_and(|c| c.rect.contains(p)));
        if let (Some((i, slot)), true) = (set, clear.is_some_and(|c| c.clicked())) {
            set_slot(&mut self.draft[2], i, slot, "none");
            self.listen = None;
            self.quiet = Some(Instant::now());
            return;
        }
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
    /// The sticks' and triggers' dead zones and speed, or which keyboard and mouse are drawn.
    fn tuning(&mut self, ui: &mut Ui, root: &Path) {
        let d = self.device;
        box_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            if d == 2 {
                // (The mouse's speed and its vertical axis are rows of the page itself.)
                self.gear_bar(ui, root);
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
                        knobs::slider(ui, line, ("tune", i), say(name), &mut l.tune[i], range(i), Layout::default().tune[i], i >= 4);
                    }
                }
            }
            small(ui, say("The game already ignores about the first quarter of a stick's way, at 0% too. Raise its dead zone only if it still drifts."), c::SUB());
        });
    }
    /// Every action with what it is on, in a list `tall` high at most.
    fn bindings(&mut self, ui: &mut Ui, tall: f32) {
        let d = self.device;
        let total = if d == 2 { CLASSIC.len() } else { 16 };
        let warnings = (0..total).filter(|i| self.draft[d].conflict(d, *i).is_some()).count();
        ui.horizontal(|ui| {
            let field = field_box(ui, vec2(232., 34.));
            ui.put(field, egui::TextEdit::singleline(&mut self.filter).frame(egui::Frame::NONE).align(Align2::LEFT_CENTER).desired_width(field.width()).hint_text(say("Filter actions")));
            ui.add_space(6.);
            if warnings > 0 {
                small(ui, &say("Shared bindings: {0}").replace("{0}", &warnings.to_string()), c::WARN());
            } else {
                small(ui, say("No conflicts"), c::SUB());
            }
        });
        ui.add_space(4.);
        let pattern = self.filter.trim().to_lowercase();
        let ids: Vec<_> = (0..total).map(|k| if d == 2 { k } else { ORDER[k] }).filter(|&i| action_name(d, i).to_lowercase().contains(&pattern)).collect();
        if ids.is_empty() {
            small(ui, say("No matching actions"), c::SUB());
        }
        egui::ScrollArea::vertical().id_salt(("bindings", d)).max_height((tall - 42.).max(120.)).auto_shrink([false, true]).show(ui, |ui| {
            ui.set_width(ui.available_width() - 12.);
            ui.spacing_mut().item_spacing.y = 0.;
            let n = if ui.available_width() > 700. { 2 } else { 1 };
            for section in 0..if d == 2 { 3 } else { 1 } {
                let ids: Vec<_> = ids.iter().copied().filter(|&i| d != 2 || visual::group(i) == section).collect();
                if d == 2 && !ids.is_empty() {
                    heading(ui, say(visual::LAYERS[section + 1]), "");
                }
                for pair in ids.chunks(n) {
                    let warned: Vec<_> = pair.iter().map(|&i| self.warning(i)).collect();
                    let row = slot(ui, if warned.iter().any(Option::is_some) { 62. } else { 44. });
                    for (at, (&i, warned)) in pair.iter().zip(warned).enumerate() {
                        self.binding(ui, cell(row, at, n), i, warned);
                    }
                }
                ui.add_space(8.);
            }
        });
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
        ui.painter().hline(r.x_range(), r.bottom(), Stroke::new(1., c::haze(20)));
        let line = Rect::from_min_size(r.min + vec2(0., 6.), vec2(r.width(), knobs::TALL));
        if let Some(text) = &warned {
            fit(ui.painter(), Rect::from_min_max(pos2(r.left() + 6., line.bottom() + 1.), r.max - vec2(8., 4.)), Align2::LEFT_CENTER, text, super::desc(), c::WARN());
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
                // A key is asked for by pressing it. A place without one is only a sign to add one,
                // and the second waits for the first.
                let k = l.keys[i].split(',').nth(slot).map_or("none", str::trim).to_string();
                let at = take(92.);
                let res = if !k.eq_ignore_ascii_case("none") {
                    knobs::button_at(ui, at, ("key", i, slot), &visual::cap(&k), c::TEXT()).on_hover_text(say("Click, then press the new key"))
                } else if slot == 0 || !l.keys[i].trim().eq_ignore_ascii_case("none") {
                    knobs::ghost_at(ui, at, ("key", i, slot), say("Add a key")).on_hover_text(say("Add a key"))
                } else {
                    continue;
                };
                if res.clicked() {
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
        let mut left = line.left() + 6.;
        if d < 2 {
            if l.pad[i] < 16 {
                visual::glyph(ui.painter(), pos2(left + 14., line.center().y), d, l.pad[i].into(), 17., c::TEXT());
            }
            left += 40.;
        }
        fit(ui.painter(), Rect::from_min_max(pos2(left, line.top()), pos2(right - 4., line.bottom())), Align2::LEFT_CENTER, &action_name(d, i), face("semibold", 14.), c::INK());
    }
    /// Writes what was changed. PLAY asks for it too: the game reads the files as it starts.
    pub(super) fn keep(&mut self, root: &Path, s: &mut Settings) -> io::Result<()> {
        for d in 0..3 {
            if d == 2 && self.others(s) {
                // PLAY also comes through here, possibly after a change outside Controls.
                self.draft[2].clone_from(&self.base[2]);
                continue;
            }
            if self.draft[d] != self.base[d] {
                let was = s.get("keyboard").to_owned();
                // The keys of the scheme they were made from, put back: that scheme again.
                if d == 2
                    && was == "custom"
                    && let Some(scheme) = self.based_on.clone()
                    && layout::preset(&scheme).is_some_and(|keys| keys == self.draft[2].keys)
                    && (self.draft[2].mouse, self.draft[2].invert) == (self.base[2].mouse, self.base[2].invert)
                {
                    // In the file too, which is read again, and where PLAY would keep the keys taken back as the player's own.
                    self.draft[d].apply(root, d, s)?;
                    play::set_ini_values(&root.join("controls.ini"), &vec![("profile", scheme.clone())])?;
                    s.set("keyboard", scheme);
                    (self.based_on, self.undo) = (None, None);
                    self.stepped[d] = false;
                    self.base[d] = self.draft[d].clone();
                    continue;
                }
                self.draft[d].apply(root, d, s)?;
                if d == 2 && matches!(was.as_str(), "modern" | "classic") && self.draft[2].keys != self.base[2].keys {
                    let name = if was == "modern" { "Modern PC" } else { "Classic PC" };
                    self.undo = Some((say("Keys are now Custom, based on {0}.").replace("{0}", name), self.base[2].clone()));
                    self.based_on = Some(was);
                }
                if !std::mem::take(&mut self.stepped[d]) {
                    self.steps.push((d, self.base[d].clone()));
                    self.steps.drain(..self.steps.len().saturating_sub(40));
                    self.again.clear();
                }
                if d == 2 {
                    self.own_keys = None;
                }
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
    /// Keeps up with the devices and the files, whether an editor is open or not. The first time, which
    /// editor the launcher was started with: true for the keys'.
    pub(super) fn tend(&mut self, ctx: &egui::Context, root: &Path, s: &Settings, lang: Lang) -> Option<bool> {
        LANG.set(lang);
        if self.own_keys.as_deref().is_some_and(|scheme| scheme != s.get("keyboard")) {
            self.leave_editor();
        }
        self.look(root, s);
        ctx.request_repaint_after(Duration::from_secs(1));
        if self.loaded {
            return None;
        }
        self.init(root, s);
        if self.online[1] && !self.online[0] {
            self.device = 1
        }
        // For screenshots and support: the editor, and the part of the keyboard, it opens on.
        let mut started = None;
        for arg in std::env::args().skip(1) {
            let device = match arg.as_str() {
                "--controls-tab=xbox" => 0,
                "--controls-tab=dualsense" => 1,
                "--controls-tab=keyboard" => 2,
                "--controls-tab=numpad" => {
                    (self.view.numpad, self.view.layer) = (true, 3);
                    2
                }
                _ => continue,
            };
            started = Some(device);
        }
        started.map(|device| {
            self.device = device;
            device == 2
        })
    }
    /// An editor, in a pop-up `tall` points high at most, under its `name`. `running`: the game is.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn show(&mut self, ui: &mut Ui, root: &Path, s: &mut Settings, name: &str, lang: Lang, running: bool, tall: f32) {
        LANG.set(lang);
        if !self.loaded {
            self.init(root, s);
        }
        if self.listening() {
            ui.ctx().input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Key { .. } | egui::Event::Text(_))));
        }
        self.hear(ui, held);
        if let Some(keys) = self.pending_editor.take() {
            self.edit(keys);
            self.look(root, s);
        }
        ui.spacing_mut().item_spacing.y = 4.;
        let top = ui.cursor().top();
        self.scheme = s.get("keyboard").to_owned();
        // In a low window the picture has the room: the name is left out, and the line goes under it.
        let low = tall < 520.;
        if !low {
            let r = slot(ui, 26.);
            cut(ui.painter(), r.with_max_x(r.right() - 34.), Align2::LEFT_CENTER, name, face("semibold", 18.), c::INK());
        }
        if !low {
            self.notes(ui, running);
        }
        self.header(ui, root, s, low);
        let d = self.device;
        if d == 2 && self.others(s) {
            ui.horizontal_wrapped(|ui| {
                let name = "Darner";
                small(ui, &say("You play with the {0} keys. The ones shown here are the Classic keys: editing them makes a Custom layout from these, used in place of {0}.").replace("{0}", name), c::WARN());
                if knobs::button(ui, "own_keys", say("Edit these keys"), c::CORAL()).clicked() {
                    self.own_keys = Some(s.get("keyboard").to_owned());
                }
            });
            if self.others(s) {
                ui.disable();
            }
        }
        ui.add_space(2.);
        self.fit_view();
        self.follow(ui);
        let left = tall - (ui.cursor().top() - top);
        if self.listed {
            self.bindings(ui, left);
        } else {
            // Over what is chosen on it, and its tools: those are always in sight.
            self.view.most = (left - 24. - 40. - if d == 2 { 38. } else { 0. }).max(170.);
            visual::show(ui, d, &mut self.draft[d], &mut self.selected[d], &mut self.view, &self.live);
            if std::mem::take(&mut self.view.find) {
                self.listen = Some(Listen { target: None, armed: false });
            }
            ui.add_space(2.);
            self.tuning(ui, root);
        }
        if low {
            self.notes(ui, running);
        }
        self.save(ui, root, s);
    }
}
/// A stick where it is held, in its dead zone or out of it.
fn stick(ui: &Ui, b: Rect, side: usize, dead: u8, v: [f32; 2]) {
    let p = ui.painter();
    let (at, r) = (b.center() - vec2(0., 8.), 38.);
    let from = crate::rtl::mark(p);
    p.circle(at, r, c::PAGE(), Stroke::new(1.5, c::FIELD_LINE()));
    for v in [vec2(r, 0.), vec2(0., r)] {
        p.line_segment([at - v, at + v], Stroke::new(1., c::LINE()));
    }
    p.circle(at, r * f32::from(dead) / 100., c::ACCENT().gamma_multiply(0.35), Stroke::new(1., c::FOCUS()));
    p.circle_filled(at + vec2(v[0], -v[1]) * r, 5., if v[0].hypot(v[1]) * 100. > f32::from(dead) { c::GOOD() } else { c::SUB() });
    crate::rtl::keep(p, from, Rect::from_center_size(at, vec2(2. * r, 2. * r)), false);
    p.text(pos2(b.center().x, b.bottom() - 7.), Align2::CENTER_CENTER, say(["Left", "Right"][side]), super::desc(), c::SUB());
}
#[cfg(test)]
mod deck_tests {
    use super::*;

    /// Whatever is chosen and changed, in any order: keys that were the player's as a scheme or another layout took their
    /// place are still in one of the files, and those last in use are what Custom has back.
    #[test]
    fn no_order_of_schemes_and_changes_loses_the_players_keys() {
        const DOES: [&str; 5] = ["classic", "modern", "custom", "change", "default"];
        let has = |p: &Path, key: &str| play::ini_values(p).get("move_down").is_some_and(|v| v == key);
        let all_after = |first: &'static str| {
            let dir = std::env::temp_dir().join(format!("keys-orders-{first}-{}", std::process::id()));
            let path = dir.join("controls.ini");
            for order in 0..DOES.len().pow(3) {
                let _ = std::fs::remove_dir_all(&dir);
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(&path, "profile = custom\nmove_down = J\n").unwrap();
                let mut s = Settings::default();
                s.set("keyboard", "custom");
                let steps: Vec<&str> = std::iter::once(first).chain((0..3).map(|i| DOES[order / DOES.len().pow(i) % DOES.len()])).collect();
                let (mut mine, mut left) = ("J".to_owned(), Vec::<String>::new());
                for (i, step) in steps.iter().enumerate() {
                    match *step {
                        "change" | "default" => {
                            let mut deck = Deck::default();
                            deck.init(&dir, &s);
                            deck.device = 2;
                            deck.scheme = s.get("keyboard").to_owned();
                            // (A key changed under Custom is the player's change of that same layout.)
                            if *step == "change" {
                                deck.draft[2].keys[1] = format!("F{}", i + 1);
                            } else {
                                deck.profile(&dir, Pick::Default).unwrap();
                                // (The default layout itself is nobody's to keep.)
                                left.extend((mine != "S").then(|| mine.clone()));
                            }
                            let changed = deck.draft[2] != deck.base[2];
                            deck.keep(&dir, &mut s).unwrap();
                            if changed {
                                mine = deck.draft[2].keys[1].clone();
                            }
                        }
                        scheme => {
                            s.set("keyboard", scheme);
                            play::apply_scheme(scheme, &path).unwrap();
                            if scheme == "custom" {
                                assert!(has(&path, &mine), "{steps:?} at {i}: not {mine}");
                            } else if !left.contains(&mine) {
                                left.push(mine.clone());
                            }
                        }
                    }
                    let files: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).collect();
                    for key in &left {
                        assert!(files.iter().any(|p| has(p, key)), "{steps:?} at {i}: {key} is gone");
                    }
                }
            }
            std::fs::remove_dir_all(&dir).unwrap();
        };
        std::thread::scope(|scope| DOES.map(|first| scope.spawn(move || all_after(first))).map(|t| t.join().unwrap()));
    }

    /// Two layouts of the player's own: Custom has the last one back, the other is in the list, once, and comes back too.
    #[test]
    fn an_earlier_layout_is_in_the_list_and_comes_back() {
        let dir = std::env::temp_dir().join(format!("keys-earlier-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("controls.ini");
        std::fs::write(&path, "profile = custom\nmove_down = J\n").unwrap();
        let mut s = Settings::default();
        s.set("keyboard", "modern");
        let mut layout = Layout::load(&dir, 2, &s);
        layout.keys[0] = "T".into();
        layout.apply(&dir, 2, &mut s).unwrap();
        for _ in 0..3 {
            play::apply_scheme("classic", &path).unwrap();
            play::apply_scheme("custom", &path).unwrap();
            let now = play::ini_values(&path);
            assert_eq!((now["move_up"].as_str(), now["move_down"].as_str()), ("T", "S"), "the last ones in use");
        }
        let mut deck = Deck { device: 2, scheme: "custom".into(), ..Default::default() };
        deck.init(&dir, &s);
        deck.kept = Layout::kept(&dir, &deck.draft[2]);
        let keys: Vec<_> = deck.kept.iter().map(|(_, l)| (l.keys[0].clone(), l.keys[1].clone())).collect();
        assert_eq!(keys, [("T".to_owned(), "S".to_owned()), ("W".to_owned(), "J".to_owned())]);
        deck.profile(&dir, Pick::Kept(1)).unwrap();
        deck.keep(&dir, &mut s).unwrap();
        assert_eq!(play::ini_values(&path)["move_down"], "J");
        assert_eq!(play::ini_values(&dir.join("controls.custom.ini"))["move_up"], "T", "and those it replaced are kept");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The same with the mouse: the list opened at the layout's name, and the earlier keys pressed in it.
    #[test]
    fn an_earlier_layout_is_chosen_in_the_list_with_the_mouse() {
        let dir = std::env::temp_dir().join(format!("keys-pressed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (file, down) in [("controls.ini", "K"), ("controls.custom.ini", "K"), ("controls.custom-2.ini", "J")] {
            std::fs::write(dir.join(file), format!("profile = custom\nmove_down = {down}\n")).unwrap();
        }
        let mut s = Settings::default();
        s.set("keyboard", "custom");
        let mut deck = Deck { device: 2, scheme: "custom".into(), ..Default::default() };
        deck.init(&dir, &s);
        let ctx = egui::Context::default();
        super::super::fonts(&ctx);
        ctx.enable_accesskit();
        let mut time = 0.;
        let mut frame = |deck: &mut Deck, events| {
            time += 0.2;
            let input = egui::RawInput { focused: true, time: Some(time), screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(800., 600.))), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| deck.profiles(ui, Rect::from_min_size(pos2(300., 20.), vec2(400., 34.)), &dir));
            out.textures_delta.clear();
            let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
            nodes.iter().filter_map(|(_, n)| Some((n.label()?.to_owned(), n.bounds()?))).map(|(l, b)| (l, pos2(((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32))).collect::<Vec<_>>()
        };
        let mut press = |deck: &mut Deck, at: egui::Pos2| {
            let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
            frame(deck, vec![egui::Event::PointerMoved(at)]);
            frame(deck, vec![button(true)]);
            frame(deck, vec![button(false)]);
            frame(deck, vec![]);
            frame(deck, vec![])
        };
        let list = press(&mut deck, pos2(320., 37.));
        let earlier: Vec<_> = list.iter().filter(|(l, _)| l.starts_with("Custom layout · ")).collect();
        assert_eq!(earlier.len(), 1, "the keys in use are not there twice: {list:?}");
        press(&mut deck, earlier[0].1);
        assert_eq!(deck.draft[2].keys[1], "J");
        assert!(deck.undo.is_some());
        deck.keep(&dir, &mut s).unwrap();
        assert_eq!(play::ini_values(&dir.join("controls.ini"))["move_down"], "J");
        assert_eq!(play::ini_values(&dir.join("controls.custom.ini"))["move_down"], "K");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The game reads `gamepads.ini` as UTF-8: one that Notepad saved as "Unicode" is made so with the next change.
    #[test]
    fn a_controllers_file_in_utf16_is_saved_as_the_game_reads_it() {
        let dir = std::env::temp_dir().join(format!("gamepads-utf16-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("gamepads.ini");
        let text = "; Configuração\r\nxbox.a = b\r\n";
        std::fs::write(&file, std::iter::once(0xfeffu16).chain(text.encode_utf16()).flat_map(u16::to_le_bytes).collect::<Vec<u8>>()).unwrap();
        let mut s = Settings::default();
        let mut layout = Layout::load(&dir, 0, &s);
        assert_eq!(layout.pad[2], 3);
        layout.pad[3] = 2;
        layout.apply(&dir, 0, &mut s).unwrap();
        let game = std::fs::read_to_string(&file).unwrap();
        assert!(game.starts_with("; Configuração") && game.contains("xbox.a = b") && game.contains("xbox.b = a"), "{game}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A file with keys and no profile has the player's own: an edit of Modern PC's before PLAY keeps them beside the
    /// file, as PLAY would.
    #[test]
    fn modern_edit_preserves_unlabelled_custom_keys() {
        let dir = std::env::temp_dir().join(format!("layout-legacy-modern-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("controls.ini");
        std::fs::write(&path, "move_down = J\n").unwrap();
        let mut s = Settings::default();
        s.set("keyboard", "modern");
        let mut layout = Layout::load(&dir, 2, &s);
        let up = CLASSIC.iter().position(|(key, _)| *key == "move_up").unwrap();
        layout.keys[up] = "T".into();
        layout.apply(&dir, 2, &mut s).unwrap();
        let now = play::ini_values(&path);
        let kept = play::ini_values(&dir.join("controls.custom.ini"));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(now["move_up"], "T");
        assert_eq!((now["move_down"].as_str(), kept.get("move_down").map(String::as_str)), ("S", Some("J")));
    }

    /// What Custom's file leaves out is the game's own key, and stays so when another one is changed.
    #[test]
    fn a_key_the_file_leaves_out_stays_the_games_own() {
        let vals = rebind_movement("sparse", "move_up = T\n");
        let value = |key: &str, default: &'static str| vals.get(key).map_or(default, String::as_str).to_string();
        assert_eq!((value("sprint", "SHIFT"), value("jump", "SPACE"), value("flight_fire", "none")), ("SHIFT".into(), "SPACE".into(), "none".into()));
    }

    /// Classic PC with one key changed and changed back is Classic PC, in the file too; the player's own keys, kept
    /// from before, are not replaced by it.
    #[test]
    fn a_key_put_back_in_classic_is_put_back_in_the_file() {
        let root = std::env::temp_dir().join(format!("layout-classic-back-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let mut s = Settings::default();
        s.set("keyboard", "classic");
        let mut deck = Deck::default();
        deck.init(&root, &s);
        deck.draft[2].keys[0] = "N".into();
        deck.keep(&root, &mut s).unwrap();
        // Another scheme chosen while the file still has the changed keys: they are not that scheme's.
        assert_eq!(Layout::load(&root, 2, &s).keys[0], "N");
        s.set("keyboard", "classic");
        assert_eq!(Layout::load(&root, 2, &s).keys[0], "W");
        s.set("keyboard", "custom");
        deck.step(true);
        deck.keep(&root, &mut s).unwrap();
        assert_eq!(s.get("keyboard"), "classic");
        assert_eq!(Layout::load(&root, 2, &s).keys[0], "W", "read again");
        let file = play::ini_values(&root.join("controls.ini"));
        assert_eq!((file["profile"].as_str(), file["move_up"].as_str()), ("classic", "W"));
        std::fs::remove_dir_all(&root).unwrap();
    }
    /// Back to Custom from another scheme, and a key changed before the next PLAY: the other keys are the player's own,
    /// not the scheme's the file still has. So they are where Classic is chosen and a key changed before PLAY.
    #[test]
    fn the_players_keys_outlive_a_scheme_chosen_and_edited_before_play() {
        let dir = std::env::temp_dir().join(format!("custom-return-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(dir.join("bin/larp.exe"), "fixture").unwrap();
        let path = dir.join("controls.ini");
        std::fs::write(&path, "profile = custom\nmove_up = Y\nmove_down = J\n").unwrap();
        let layer = crate::paths::Root::at(&dir).layer.unwrap();
        let mut s = Settings::default();
        s.set("keyboard", "classic");
        play::apply_keyboard(&s, &layer).unwrap();
        assert_eq!(play::ini_values(&dir.join("controls.custom.ini"))["move_down"], "J");
        s.set("keyboard", "custom");
        let mut layout = Layout::load(&dir, 2, &s);
        let up = CLASSIC.iter().position(|(k, _)| *k == "move_up").unwrap();
        layout.keys[up] = "T".into();
        layout.apply(&dir, 2, &mut s).unwrap();
        play::apply_keyboard(&s, &layer).unwrap();
        let vals = play::ini_values(&path);
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(vals["move_up"], "T");
        assert_eq!(vals["move_down"], "J");

        let dir = std::env::temp_dir().join(format!("custom-left-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("controls.ini"), "profile = custom\nmove_down = J\nsensitivity = 1.37\n").unwrap();
        s.set("keyboard", "classic");
        let mut layout = Layout::load(&dir, 2, &s);
        layout.keys[up] = "T".into();
        layout.apply(&dir, 2, &mut s).unwrap();
        let (now, kept) = (play::ini_values(&dir.join("controls.ini")), play::ini_values(&dir.join("controls.custom.ini")));
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!((now["move_up"].as_str(), now["move_down"].as_str(), now["sensitivity"].as_str()), ("T", "S", "1.37"), "Classic's, with one changed");
        assert_eq!(kept["move_down"], "J");
    }

    /// What stands behind a `;` is the player's note, not a key: it stays, behind the keys.
    #[test]
    fn a_note_behind_a_key_stays_behind_it() {
        let dir = std::env::temp_dir().join(format!("layout-comment-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("controls.ini");
        std::fs::write(&path, "profile = custom\nmove_up = W ; forward\nmove_down = S # back\n").unwrap();
        let mut s = Settings::default();
        s.set("keyboard", "custom");
        let mut layout = Layout::load(&dir, 2, &s);
        let up = CLASSIC.iter().position(|(k, _)| *k == "move_up").unwrap();
        set_slot(&mut layout, up, 1, "T");
        layout.apply(&dir, 2, &mut s).unwrap();
        let vals = play::ini_values(&path);
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!((vals["move_up"].as_str(), vals["move_down"].as_str()), ("W, T ; forward", "S # back"));
    }

    /// The game reads `flightfire` where there is no `flight_fire`: another key changed leaves it its key.
    #[test]
    fn flight_keys_under_their_shorter_names_stay() {
        let mut lost = vec![];
        for (key, _) in CLASSIC.iter().filter(|(key, _)| key.starts_with("flight_")) {
            let alias = key.replace('_', "");
            let vals = rebind_movement(&alias, &format!("{alias} = K\n"));
            // The game selects the canonical name first, then the alias.
            if vals.get(*key).or_else(|| vals.get(&alias)).map(String::as_str) != Some("K") {
                lost.push(alias);
            }
        }
        assert!(lost.is_empty(), "{lost:?}");
    }

    fn rebind_movement(name: &str, ini: &str) -> std::collections::HashMap<String, String> {
        let dir = std::env::temp_dir().join(format!("layout-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("controls.ini");
        std::fs::write(&path, format!("profile = custom\n{ini}")).unwrap();
        let mut s = Settings::default();
        s.set("keyboard", "custom");
        let mut layout = Layout::load(&dir, 2, &s);
        let up = CLASSIC.iter().position(|(name, _)| *name == "move_up").unwrap();
        layout.keys[up] = "Y".into();
        layout.apply(&dir, 2, &mut s).unwrap();
        let vals = play::ini_values(&path);
        std::fs::remove_dir_all(dir).unwrap();
        vals
    }

    #[test]
    fn review_320_preserves_lb_and_mouse() {
        let vals = rebind_movement("lb", "lb = K\nweapon_wheel = TAB\nsensitivity = 1.37\ninvert_y = 1\n");
        assert_eq!(vals["lb"], "K");
        assert_eq!(vals["weapon_wheel"], "K");
        assert_eq!(vals["sensitivity"], "1.37");
        assert_eq!(vals["invert_y"], "1");
    }

    #[test]
    fn canonical_menu_and_view_win_over_their_fallbacks() {
        let vals = rebind_movement("priority", "menu = K\nstart = J\nview = P\nback = U\nselect = I\n");
        assert_eq!(vals["menu"], "K");
        assert_eq!(vals["view"], "P");
    }

    #[test]
    fn review_320_preserves_start_back_and_select() {
        // The game checks menu before start, and view before back and select.
        for alias in ["back", "select"] {
            let vals = rebind_movement(alias, &format!("start = J\n{alias} = U\n"));
            let menu = vals.get("menu").or_else(|| vals.get("start")).map(String::as_str);
            let view = vals.get("view").or_else(|| vals.get(alias)).map(String::as_str);
            assert_eq!((menu, view), (Some("J"), Some("U")), "using {alias}");
        }
    }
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
        for text in (0..CLASSIC.len()).map(key_label).chain(LABELS.iter().chain(&TUNE).chain(&visual::LAYERS).chain(&visual::SHORT).map(|s| s.to_string())) {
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
    fn modern_pc_shows_its_own_keys_and_one_change_makes_custom_until_it_is_taken_back() {
        let root = std::env::temp_dir().join(format!("lumegx-deck-modern-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let mut s = Settings::default();
        s.set("keyboard", "modern");
        let mut deck = Deck::default();
        deck.init(&root, &s);
        let sprint = CLASSIC.iter().position(|(k, _)| *k == "sprint").unwrap();
        assert_eq!(deck.draft[2].keys[sprint], "SHIFT", "Modern PC's own key, not Classic's Space");
        assert_eq!(Some(deck.draft[2].keys.clone()), layout::preset("modern"));
        // One key changed: Custom, with every other key as it was.
        deck.draft[2].keys[sprint] = "N".into();
        deck.keep(&root, &mut s).unwrap();
        assert_eq!(s.get("keyboard"), "custom");
        let saved = Layout::load(&root, 2, &s);
        assert!(saved.keys.iter().zip(layout::preset("modern").unwrap()).enumerate().all(|(i, (a, b))| (i == sprint) == (*a != b)));
        assert!(deck.undo.as_ref().is_some_and(|(said, _)| said.contains("Modern PC")));
        // Taken back: Modern PC again.
        deck.step(true);
        deck.keep(&root, &mut s).unwrap();
        assert_eq!(s.get("keyboard"), "modern");
        let _ = std::fs::remove_dir_all(&root);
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
