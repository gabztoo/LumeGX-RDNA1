#[path = "visual.rs"]
mod visual;
#[path = "deck_texts.rs"]
mod deck_texts;
use super::c;
use crate::{gear, paths, play, settings::Settings, texts::Lang};
use eframe::egui::{self, RichText, Ui};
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
const PAD: [&str; 2] = ["xbox", "dualsense"];
const DEVICES: [&str; 3] = ["Xbox", "PS5 / DualSense", "Keyboard & mouse"];
const X: [&str; 17] = [
    "Menu", "View", "A", "B", "X", "Y", "↑", "↓", "←", "→", "LB", "RB", "LS", "RS", "LT", "RT",
    "None",
];
const PS: [&str; 17] = [
    "Options",
    "Create",
    "× Cross",
    "○ Circle",
    "□ Square",
    "△ Triangle",
    "↑",
    "↓",
    "←",
    "→",
    "L1",
    "R1",
    "L3",
    "R3",
    "L2",
    "R2",
    "None",
];
const LABELS: [&str; 16] = [
    "Menu",
    "View",
    "Jump / confirm",
    "Crouch / cancel",
    "Melee",
    "Enter / exit",
    "D-pad up",
    "D-pad down",
    "D-pad left",
    "D-pad right",
    "Weapon wheel",
    "Cover",
    "Sprint",
    "Look behind",
    "Aim / brake",
    "Fire / accelerate",
];
const ORDER: [usize; 16] = [2, 3, 4, 5, 10, 11, 14, 15, 12, 13, 6, 7, 8, 9, 1, 0];
const TUNE: [&str; 3] = ["Stick deadzone", "Trigger deadzone", "Sensitivity"];
const KEYS: &str = "none MOUSE1 MOUSE2 MOUSE3 MOUSE4 MOUSE5 SPACE SHIFT CTRL ALT TAB ENTER ESC BACKSPACE UP DOWN LEFT RIGHT CAPSLOCK INSERT DELETE HOME END PAGEUP PAGEDOWN A B C D E F G H I J K L M N O P Q R S T U V W X Y Z 0 1 2 3 4 5 6 7 8 9 NUM0 NUM1 NUM2 NUM3 NUM4 NUM5 NUM6 NUM7 NUM8 NUM9 NUMADD NUMSUBTRACT NUMDIVIDE NUMMULTIPLY NUMDECIMAL MINUS EQUALS COMMA PERIOD SLASH SEMICOLON LBRACKET RBRACKET BACKSLASH GRAVE QUOTE F1 F2 F3 F4 F5 F6 F7 F8 F9 F10 F11 F12 LSHIFT RSHIFT LCTRL RCTRL LALT RALT";
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
struct Layout {
    pad: [u8; 16],
    tune: [u8; 6],
    keys: Vec<String>,
    mouse: usize,
    invert: bool,
}
impl Default for Layout {
    fn default() -> Self {
        Self {
            pad: std::array::from_fn(|i| i as u8),
            tune: [0, 0, 0, 0, 100, 100],
            keys: CLASSIC.iter().map(|x| x.1.into()).collect(),
            mouse: 2,
            invert: false,
        }
    }
}
impl Layout {
    fn valid(&self) -> bool {
        self.pad.iter().all(|n| *n <= 16)
            && self.keys.len() == CLASSIC.len()
            && self.mouse < 6
            && self.tune[..4].iter().all(|n| *n <= 90)
            && self.tune[4..].iter().all(|n| (10..=200).contains(n))
            && self.keys.iter().all(|v| !v.contains(['\n', '\r']))
    }
    fn load(root: &Path, d: usize, s: &Settings) -> Self {
        let mut a = Self::default();
        if d == 2 {
            let vals = play::ini_values(&root.join("controls.ini"));
            for (i, (k, _)) in CLASSIC.iter().enumerate() {
                if let Some(v) = vals.get(*k) {
                    a.keys[i] = v.clone()
                }
            }
            a.mouse = play::MOUSE_SENS
                .iter()
                .position(|v| *v == s.get("mouse_sens"))
                .unwrap_or(2);
            a.invert = s.on("invert_y");
        } else if let Some(v) = play::ini_values(&root.join("gamepads.ini")).get(PAD[d]) {
            if let Ok(nums) = v
                .split_whitespace()
                .map(str::parse)
                .collect::<Result<Vec<u8>, _>>()
                && nums.len() == 22
            {
                a.pad.copy_from_slice(&nums[..16]);
                a.tune.copy_from_slice(&nums[16..]);
            }
        }
        if a.valid() { a } else { Self::default() }
    }
    fn apply(&self, root: &Path, d: usize, s: &mut Settings) -> io::Result<()> {
        if !self.valid() {
            return Err(io::Error::other("Invalid control profile"));
        }
        if d == 2 {
            let mut values: play::Values = CLASSIC
                .iter()
                .zip(&self.keys)
                .map(|((k, _), v)| (*k, v.clone()))
                .collect();
            // The game also accepts older names and prioritizes these aliases.
            let existing = play::ini_values(&root.join("controls.ini"));
            for (alias, canonical) in [
                ("a", "sprint"),
                ("b", "reload"),
                ("x", "jump"),
                ("y", "enter_vehicle"),
                ("lb", "weapon_wheel"),
                ("rb", "cover"),
                ("lt", "aim_key"),
                ("rt", "shoot_key"),
                ("ls", "crouch"),
                ("rs", "look_behind"),
                ("moveup", "move_up"),
                ("movedown", "move_down"),
                ("moveleft", "move_left"),
                ("moveright", "move_right"),
                ("dpadup", "dpad_up"),
                ("dpaddown", "dpad_down"),
                ("dpadleft", "dpad_left"),
                ("dpadright", "dpad_right"),
                ("rightstickmouse", "right_stick_mouse"),
            ] {
                if existing.contains_key(alias)
                    && let Some((_, v)) = values.iter().find(|(k, _)| *k == canonical)
                {
                    values.push((alias, v.clone()));
                }
            }
            let sense = play::MOUSE_SENS[self.mouse];
            values.extend([
                ("profile", "custom".into()),
                ("sensitivity", sense.into()),
                ("invert_y", (self.invert as u8).to_string()),
            ]);
            play::set_ini_values(&root.join("controls.ini"), &values)?;
            s.set("keyboard", "custom");
            s.set("mouse_sens", sense);
            s.set("invert_y", if self.invert { "on" } else { "off" });
        } else {
            let data = self
                .pad
                .iter()
                .chain(&self.tune)
                .map(u8::to_string)
                .collect::<Vec<_>>()
                .join(" ");
            play::set_ini_values(&root.join("gamepads.ini"), &vec![(PAD[d], data)])?;
        }
        if (s.get("input") == "mnk" && d != 2) || (s.get("input") == "pad" && d == 2) {
            s.set("input", "auto");
        }
        Ok(())
    }
    fn conflict(&self, d: usize, i: usize) -> Option<usize> {
        if d < 2 {
            return (0..16).find(|&j| i != j && self.pad[i] != 16 && self.pad[i] == self.pad[j]);
        }
        (0..self.keys.len()).find(|&j| {
            i != j
                && visual::group(i) == visual::group(j)
                && self.keys[i].split(',').any(|v| {
                    !v.trim().eq_ignore_ascii_case("none")
                        && self.keys[j]
                            .split(',')
                            .any(|w| v.trim().eq_ignore_ascii_case(w.trim()))
                })
        })
    }
}
/// Puts `k` in the first or second place of an action's keys.
fn set_slot(l: &mut Layout, i: usize, slot: usize, k: &str) {
    let mut ks: Vec<String> = l.keys[i].split(',').map(|v| v.trim().to_string()).collect();
    ks.resize(ks.len().max(2), "none".into());
    if one_key(i) {
        ks.truncate(1);
    }
    let slot = slot.min(ks.len() - 1);
    ks[slot] = k.into();
    let mut kept: Vec<String> = vec![];
    for v in ks {
        if !v.eq_ignore_ascii_case("none") && !kept.contains(&v) {
            kept.push(v);
        }
    }
    l.keys[i] = if kept.is_empty() { "none".into() } else { kept.join(", ") };
}
/// Actions the game reads a single key for.
fn one_key(i: usize) -> bool {
    matches!(CLASSIC[i].0, "aim_key" | "shoot_key" | "handbrake" | "right_stick_mouse")
}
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
/// The Windows code of an input of `KEYS`. The left and right modifiers answer as the plain ones.
fn vk(k: &str) -> Option<i32> {
    let b = k.as_bytes();
    Some(match k {
        "MOUSE1" => 1,
        "MOUSE2" => 2,
        "MOUSE3" => 4,
        "MOUSE4" => 5,
        "MOUSE5" => 6,
        "BACKSPACE" => 8,
        "TAB" => 9,
        "ENTER" => 13,
        "SHIFT" => 16,
        "CTRL" => 17,
        "ALT" => 18,
        "CAPSLOCK" => 20,
        "ESC" => 27,
        "SPACE" => 32,
        "PAGEUP" => 33,
        "PAGEDOWN" => 34,
        "END" => 35,
        "HOME" => 36,
        "LEFT" => 37,
        "UP" => 38,
        "RIGHT" => 39,
        "DOWN" => 40,
        "INSERT" => 45,
        "DELETE" => 46,
        "NUMMULTIPLY" => 106,
        "NUMADD" => 107,
        "NUMSUBTRACT" => 109,
        "NUMDECIMAL" => 110,
        "NUMDIVIDE" => 111,
        "SEMICOLON" => 186,
        "EQUALS" => 187,
        "COMMA" => 188,
        "MINUS" => 189,
        "PERIOD" => 190,
        "SLASH" => 191,
        "GRAVE" => 192,
        "LBRACKET" => 219,
        "BACKSLASH" => 220,
        "RBRACKET" => 221,
        "QUOTE" => 222,
        _ if b.len() == 1 => b[0] as i32,
        _ if k.starts_with("NUM") && b.len() == 4 => 96 + (b[3] - b'0') as i32,
        _ if b[0] == b'F' => 111 + k[1..].parse::<i32>().ok()?,
        _ => return None,
    })
}
/// The first input held down now. Only asked while the player was told to press one.
fn held() -> Option<&'static str> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    KEYS.split_whitespace().skip(1).find(|k| vk(k).is_some_and(|v| unsafe { GetAsyncKeyState(v) } < 0))
}
type Shelf = BTreeMap<String, Layout>;
#[derive(Default)]
pub(super) struct Deck {
    selected: [String; 3],
    draft: [Layout; 3],
    books: [Shelf; 3],
    device: usize,
    name: [String; 3],
    note: String,
    loaded: bool,
    last: Option<Instant>,
    online: [bool; 2],
    general: bool,
    filter: String,
    broken: bool,
    /// What the game's files hold: the draft differs from it until Apply.
    base: [Layout; 3],
    view: visual::View,
    watch: gear::Watch,
    desk: Desk,
    live: visual::Live,
    listen: Option<Listen>,
    /// The key just taken may still arrive as an event of the window.
    quiet: Option<Instant>,
}
fn key_label(i: usize) -> String {
    say(match CLASSIC[i].0 {
        "sprint" => "Jump / climb",
        "jump" => "Melee",
        "crouch" => "Sprint",
        "reload" => "Crouch",
        "interact" => "D-pad right shortcut",
        "aim_key" => "Aim / brake",
        "shoot_key" => "Fire / accelerate",
        "enter_vehicle" => "Interact / vehicle",
        k => {
            let mut l = k.replace("dpad", "D-pad").replace('_', " ");
            l[..1].make_ascii_uppercase();
            return say(&l).into();
        }
    })
    .into()
}
#[link(name = "xinput")]
unsafe extern "system" {
    fn XInputGetState(id: u32, state: *mut [u32; 4]) -> u32;
}
/// The first controller of XInput, as `X` lists its buttons.
fn read_pad() -> Option<visual::Live> {
    let mut w = [0u32; 4];
    (0..4).find(|&i| unsafe { XInputGetState(i, &mut w) } == 0)?;
    Some(decode_pad(w))
}
fn decode_pad(w: [u32; 4]) -> visual::Live {
    const BITS: [u32; 14] = [0x10, 0x20, 0x1000, 0x2000, 0x4000, 0x8000, 1, 2, 4, 8, 0x100, 0x200, 0x40, 0x80];
    let mut down = [false; 16];
    for (on, bit) in down.iter_mut().zip(BITS) {
        *on = w[1] & bit != 0;
    }
    down[14] = (w[1] >> 16) & 255 > 40;
    down[15] = w[1] >> 24 > 40;
    let axis = |v: u32| v as u16 as i16 as f32 / 32768.;
    visual::Live { down, sticks: [w[2], w[3]].map(|v| [axis(v), axis(v >> 16)]) }
}
fn probe() -> [bool; 2] {
    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct Raw {
        handle: usize,
        kind: u32,
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetRawInputDeviceList(list: *mut Raw, n: *mut u32, sz: u32) -> u32;
        fn GetRawInputDeviceInfoW(handle: usize, query: u32, data: *mut core::ffi::c_void, len: *mut u32) -> u32;
    }
    // Query only device identifiers. No keyboard or mouse event capture.
    let mut n = 0;
    let size = std::mem::size_of::<Raw>() as u32;
    unsafe {
        let xbox = (0..4).any(|i| XInputGetState(i, &mut [0; 4]) == 0);
        GetRawInputDeviceList(std::ptr::null_mut(), &mut n, size);
        let mut list = vec![Raw::default(); n.min(4096) as usize];
        n = list.len() as u32;
        if n > 0 && GetRawInputDeviceList(list.as_mut_ptr(), &mut n, size) != u32::MAX {
            for r in list.iter().filter(|r| r.kind == 2) {
                let mut buf = [0u16; 1024];
                let mut count = 1024;
                let k = GetRawInputDeviceInfoW(r.handle, 0x20000007, buf.as_mut_ptr().cast(), &mut count);
                if k <= 1024 {
                    let name = String::from_utf16_lossy(&buf[..k as usize]).to_ascii_lowercase();
                    if name.contains("054c")
                        && ["0ce6", "0df2", "0e5f"].iter().any(|p| name.contains(p))
                    {
                        return [xbox, true];
                    }
                }
            }
        }
        [xbox, false]
    }
}
fn box_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(c::CARD())
        .stroke(egui::Stroke::new(1., c::CARD_LINE()))
        .corner_radius(10)
        .inner_margin(14)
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
    fn save(&mut self, root: &Path) -> io::Result<()> {
        let d = self.device;
        let name = self.name[d].trim();
        if self.broken || name.is_empty() {
            return Err(io::Error::other(
                say("Give the profile a name first."),
            ));
        }
        let mut books = self.books.clone();
        books[d].insert(name.to_string(), self.draft[d].clone());
        paths::write_whole(
            &root.join("input-profiles.json"),
            serde_json::to_vec_pretty(&books)?,
        )?;
        self.books = books;
        Ok(())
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
                        egui::ComboBox::from_id_salt(("device", mouse)).selected_text(&d.name).show_ui(ui, |ui| {
                            for (n, o) in of.iter().enumerate() {
                                ui.push_id(n, |ui| {
                                    let id = if mouse { &mut self.desk.mouse } else { &mut self.desk.keyboard };
                                    if ui.selectable_label(o.id == d.id, &o.name).clicked() {
                                        *id = o.id.clone();
                                    }
                                });
                            }
                        });
                    }
                }
                let id = now.map_or(String::new(), |d| d.id.clone());
                if mouse {
                    let thumb = self.desk.thumb(now);
                    egui::ComboBox::from_id_salt("thumb")
                        .width(112.)
                        .selected_text(say(if thumb { "5 buttons" } else { "3 buttons" }))
                        .show_ui(ui, |ui| {
                            for (v, name) in [(true, "5 buttons (thumb buttons)"), (false, "3 buttons")] {
                                if ui.selectable_label(thumb == v, say(name)).clicked() {
                                    self.desk.devices.entry(id.clone()).or_default().thumb = Some(v);
                                }
                            }
                        })
                        .response
                        .on_hover_text(say("Windows passes five mouse buttons to games. Set any further ones to a key in the mouse's own software, then bind that key here."));
                } else {
                    let size = self.desk.size(now);
                    egui::ComboBox::from_id_salt("size")
                        .width(112.)
                        .selected_text(say(size.map_or("Choose size", |s| gear::SIZES[s])))
                        .show_ui(ui, |ui| {
                            for (n, name) in gear::SIZES.iter().enumerate() {
                                if ui.selectable_label(size == Some(n), say(name)).clicked() {
                                    self.desk.devices.entry(id.clone()).or_default().size = Some(n);
                                }
                            }
                        })
                        .response
                        .on_hover_text(say(if size.is_some() { "Recognized by its model. Change it here if it is wrong." } else { "This model is not known: choose its size once, and it is remembered." }));
                }
            }
        });
        if self.desk != before {
            let kept = serde_json::to_vec_pretty(&self.desk).map_err(io::Error::from).and_then(|b| paths::write_whole(&root.join("input-devices.json"), b));
            if let Err(e) = kept {
                self.note = e.to_string();
            }
        }
        self.view.size = self.desk.size(self.desk.pick(&self.watch.devices, false)).unwrap_or(0);
        self.view.thumb = self.desk.thumb(self.desk.pick(&self.watch.devices, true));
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
                    ui.button(say("Cancel"))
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
    pub(super) fn show(&mut self, ui: &mut Ui, root: &Path, s: &mut Settings, lang: Lang) -> bool {
        LANG.set(lang);
        if self
            .last
            .is_none_or(|t| t.elapsed() > Duration::from_millis(1000))
        {
            self.online = probe();
            self.watch.look();
            // What the game or the options beside this have written since; not over open changes.
            if self.loaded {
                for i in 0..3 {
                    if self.draft[i] == self.base[i] {
                        self.base[i] = Layout::load(root, i, s);
                        self.draft[i] = self.base[i].clone();
                    }
                }
            }
            self.last = Some(Instant::now());
        }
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
        ui.horizontal_wrapped(|ui| {
            for (i, name) in DEVICES.iter().enumerate() {
                if ui
                    .selectable_label(
                        !self.general && self.device == i,
                        RichText::new(say(name)).strong(),
                    )
                    .clicked()
                {
                    self.device = i;
                    self.general = false;
                    self.filter.clear();
                    self.note.clear();
                }
            }
            if ui.selectable_label(self.general, say("Game options")).clicked() {
                self.general = true
            }
            if !self.general && self.device < 2 {
                let on = self.online.contains(&true);
                let color = if on { c::GOOD() } else { c::DIM() };
                ui.add_space(14.);
                let (dot, _) = ui.allocate_exact_size(egui::vec2(9., 32.), egui::Sense::hover());
                ui.painter().circle_filled(dot.center(), 4., color);
                ui.colored_label(
                    color,
                    say(match self.online {
                        [true, true] => "Xbox and DualSense connected",
                        [true, false] => "Xbox / XInput connected",
                        [false, true] => "DualSense connected",
                        _ => "No controller detected",
                    }),
                );
            }
        });
        ui.add_space(8.);
        if self.general {
            return true;
        }
        let d = self.device;
        let glyph = if d == 1 { PS } else { X };
        if d == 1 && self.online[0] {
            ui.colored_label(c::WARN(), say("If Steam Input or DS4Windows runs your DualSense, the game sees an Xbox controller: use the Xbox layout then."));
            ui.add_space(6.);
        }
        if d == 2 {
            self.gear_bar(ui, root);
            ui.add_space(6.);
        }
        // A held controller lights the diagram, and a press selects the button.
        if d < 2 && self.online[0] && ui.input(|i| i.focused) {
            let now = read_pad().unwrap_or_default();
            if let Some(i) = (0..16).find(|&i| now.down[i] && !self.live.down[i]) {
                self.selected[d] = glyph[i].into();
            }
            self.live = now;
            ui.ctx().request_repaint_after(Duration::from_millis(16));
        } else {
            self.live = Default::default();
        }
        let dirty = self.draft[d] != self.base[d];
        box_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                let name = &mut self.name[d];
                ui.add(
                    egui::TextEdit::singleline(name)
                        .desired_width(132.)
                        .char_limit(30)
                        .hint_text(say("Profile name")),
                );
                if ui
                    .button(if self.books[d].contains_key(name.trim()) {
                        say("Overwrite")
                    } else {
                        say("Save profile")
                    })
                    .clicked()
                {
                    self.note = match self.save(root) {
                        Ok(()) => say("Saved. Select Apply to use it in the game.").into(),
                        Err(e) => e.to_string(),
                    }
                }
                egui::ComboBox::from_id_salt(("saved", d))
                    .width(105.)
                    .selected_text(say("Load profile"))
                    .show_ui(ui, |ui| {
                        if self.books[d].is_empty() {
                            ui.label(say("No saved profiles"));
                        }
                        for (name, l) in &self.books[d] {
                            if ui.button(name).clicked() {
                                self.draft[d] = l.clone();
                                self.name[d] = name.clone();
                                self.note = say("Loaded. Select Apply to use it in the game.").into();
                                ui.close();
                            }
                        }
                    });
                if ui.button(say("Reset defaults")).clicked() {
                    self.draft[d] = Layout::default();
                    self.note = say("Defaults are back. Select Apply to use them in the game.").into()
                }
                if ui.add_enabled(dirty, egui::Button::new(say("Discard changes"))).clicked() {
                    self.draft[d] = self.base[d].clone();
                    self.note.clear();
                }
                let apply = egui::Button::new(RichText::new(say(if dirty { "Apply changes" } else { "Apply" })).strong());
                if ui.add(if dirty { apply.fill(c::ACCENT()) } else { apply }).on_hover_text(say("Used from the next game start")).clicked() {
                    self.note = match self.draft[d].apply(root, d, s) {
                        Ok(()) => {
                            self.base[d] = self.draft[d].clone();
                            say("Applied. Used from the next game start.").into()
                        }
                        Err(e) => e.to_string(),
                    }
                }
                if dirty {
                    ui.colored_label(c::WARN(), say("Unapplied changes"));
                }
            });
            if !self.note.is_empty() {
                ui.label(&self.note);
            }
            if self.broken {
                ui.colored_label(c::WARN(), say("The saved profiles cannot be read. Saving is off."));
            }
        });
        ui.add_space(8.);
        let l = &mut self.draft[d];
        visual::show(ui, d, l, &mut self.selected[d], &mut self.view, &self.live);
        if std::mem::take(&mut self.view.find) {
            self.listen = Some(Listen { target: None, armed: false });
        }
        ui.add_space(8.);
        box_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            if d == 2 {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(say("Mouse sensitivity"));
                    for (i, v) in play::MOUSE_SENS.iter().enumerate() {
                        ui.selectable_value(&mut l.mouse, i, *v);
                    }
                    ui.checkbox(&mut l.invert, say("Invert Y"));
                });
                ui.label(
                    RichText::new(
                        say("Apply selects Custom keyboard. Some actions support a second key."),
                    )
                    .color(c::SUB()),
                );
            } else {
                let count = if ui.available_width() >= 575. { 2 } else { 1 };
                ui.columns(count, |cols| {
                    for side in 0..2 {
                        let u = &mut cols[side % count];
                        u.horizontal(|ui| {
                            let (b, _) = ui.allocate_exact_size(egui::vec2(92., 116.), egui::Sense::hover());
                            let p = ui.painter();
                            let (at, r) = (b.center() - egui::vec2(0., 8.), 38.);
                            p.circle(at, r, c::PAGE(), egui::Stroke::new(1.5, c::FIELD_LINE()));
                            for v in [egui::vec2(r, 0.), egui::vec2(0., r)] {
                                p.line_segment([at - v, at + v], egui::Stroke::new(1., c::LINE()));
                            }
                            let dead = r * l.tune[side] as f32 / 100.;
                            p.circle(at, dead, c::ACCENT().gamma_multiply(0.35), egui::Stroke::new(1., c::FOCUS()));
                            let v = self.live.sticks[side];
                            p.circle_filled(at + egui::vec2(v[0], -v[1]) * r, 5., if v[0].hypot(v[1]) * 100. > l.tune[side] as f32 { c::GOOD() } else { c::SUB() });
                            p.text(egui::pos2(b.center().x, b.bottom() - 7.), egui::Align2::CENTER_CENTER, say(["Left", "Right"][side]), egui::FontId::proportional(13.), c::SUB());
                            ui.vertical(|ui| {
                                for (row, name) in TUNE.iter().enumerate() {
                                    let v = &mut l.tune[row * 2 + side];
                                    let range = if row < 2 { 0..=90 } else { 10..=200 };
                                    ui.horizontal(|ui| {
                                        let (r, _) = ui.allocate_exact_size(egui::vec2(122., 32.), egui::Sense::hover());
                                        ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, say(name), egui::FontId::proportional(14.), c::TEXT());
                                        ui.spacing_mut().slider_width = (ui.available_width() - 74.).clamp(60., 240.);
                                        ui.add(egui::Slider::new(v, range).trailing_fill(true).suffix("%"));
                                    });
                                }
                            });
                        });
                    }
                });
            }
        });
        ui.add_space(9.);
        let total = if d == 2 { CLASSIC.len() } else { 16 };
        let warnings = (0..total).filter(|i| l.conflict(d, *i).is_some()).count();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(say("Bindings")).size(17.).strong());
            ui.add(
                egui::TextEdit::singleline(&mut self.filter)
                    .desired_width(155.)
                    .hint_text(say("Filter actions")),
            );
            if warnings > 0 {
                ui.colored_label(c::WARN(), say("Shared bindings: {0}").replace("{0}", &warnings.to_string()));
            } else {
                ui.colored_label(c::SUB(), say("No conflicts"));
            }
        });
        ui.add_space(4.);
        let pattern = self.filter.trim().to_lowercase();
        let ids: Vec<_> = (0..total)
            .map(|k| if d == 2 { k } else { ORDER[k] })
            .filter(|&i| {
                if d == 2 {
                    key_label(i)
                } else {
                    say(LABELS[i]).to_string()
                }
                .to_lowercase()
                .contains(&pattern)
            })
            .collect();
        let n = if ui.available_width() > if d == 2 { 900. } else { 610. } {
            2
        } else {
            1
        };
        let mut ask = None;
        let sections = if d == 2 { 3 } else { 1 };
        for section in 0..sections {
        let ids: Vec<_> = ids.iter().copied().filter(|&i| d != 2 || visual::group(i) == section).collect();
        if d == 2 && !ids.is_empty() {
            ui.add_space(4.);
            ui.label(RichText::new(say(visual::LAYERS[section + 1])).strong().color(c::SUB()));
        }
        for chunk in ids.chunks(n) {
            ui.columns(n, |cols| {
                for (ui, &i) in cols.iter_mut().zip(chunk) {
                    ui.push_id((d, i), |ui| {
                        let conflict = l.conflict(d, i);
                        egui::Frame::new()
                            .fill(c::CARD())
                            .corner_radius(8)
                            .inner_margin(8)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal_wrapped(|ui| {
                                    if d == 2 {
                                        let (r, _) = ui.allocate_exact_size(egui::vec2(172., 32.), egui::Sense::hover());
                                        ui.painter().text(r.left_center() + egui::vec2(6., 0.), egui::Align2::LEFT_CENTER, key_label(i), egui::FontId::proportional(14.), c::TEXT());
                                        for slot in 0..if one_key(i) { 1 } else { 2 } {
                                            let k = l.keys[i].split(',').nth(slot).map_or("none", str::trim).to_string();
                                            let name = RichText::new(visual::cap(&k));
                                            let name = if k.eq_ignore_ascii_case("none") { name.color(c::DIM()) } else { name.strong() };
                                            if ui.add_sized([100., 32.], egui::Button::new(name)).on_hover_text(say("Click, then press the new key")).clicked() {
                                                ask = Some((i, slot));
                                            }
                                            ui.scope(|ui| {
                                                ui.spacing_mut().item_spacing.x = 3.;
                                                egui::ComboBox::from_id_salt((i, slot)).width(30.).selected_text("").show_ui(ui, |ui| {
                                                    ui.set_min_width(120.);
                                                    for v in KEYS.split_whitespace() {
                                                        if ui.selectable_label(k == v, visual::cap(v)).clicked() {
                                                            set_slot(l, i, slot, v);
                                                            ui.close();
                                                        }
                                                    }
                                                });
                                            });
                                        }
                                    } else {
                                        let (r, _) = ui.allocate_exact_size(egui::vec2(66., 32.), egui::Sense::hover());
                                        let now = l.pad[i] as usize;
                                        if now < 16 {
                                            visual::glyph(ui.painter(), r.center(), d, now, 17., c::TEXT());
                                        }
                                        ui.label(say(LABELS[i]));
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                egui::ComboBox::from_id_salt(("button", d, i))
                                                    .width(100.)
                                                    .selected_text(say(glyph[l.pad[i] as usize]))
                                                    .show_ui(ui, |ui| {
                                                        for (k, v) in glyph.iter().enumerate() {
                                                            ui.selectable_value(
                                                                &mut l.pad[i],
                                                                k as u8,
                                                                say(v),
                                                            );
                                                        }
                                                    });
                                            },
                                        );
                                    }
                                });
                                if d == 2 && self.view.out_of_reach(&l.keys[i]) {
                                    ui.colored_label(c::WARN(), say("Not on your keyboard or mouse without Fn"));
                                }
                                if let Some(j) = conflict {
                                    ui.colored_label(
                                        c::WARN(),
                                        say("Also bound to {0}").replace("{0}", &if d == 2 {
                                                key_label(j)
                                            } else {
                                                say(LABELS[j]).into()
                                            }),
                                    );
                                }
                            });
                    });
                }
            });
        }
        }
        if ask.is_some() {
            self.listen = Some(Listen { target: ask, armed: false });
        }
        if ids.is_empty() {
            ui.label(say("No matching actions"));
        }
        false
    }
}

const CLASSIC: &[(&str, &str)] = &[
    ("move_up", "W"),
    ("move_down", "S"),
    ("move_left", "A"),
    ("move_right", "D"),
    ("walk", "G"),
    // Space -> A (jump / climb; handbrake in a vehicle): the ini's `sprint`.
    ("sprint", "SPACE"),
    // X is melee in the game's Default layout.
    ("jump", "B"),
    // Shift -> L3 (run). Not `sprint` (that is A).
    ("crouch", "SHIFT"),
    // Ctrl -> B (crouch / rest).
    ("reload", "CTRL"),
    // F / E -> Y (interact on foot, enter / exit vehicle).
    ("enter_vehicle", "F, E"),
    ("interact", "none"),
    ("weapon_wheel", "TAB"),
    // The middle button can press RB while the other hand holds Tab (LB).
    ("cover", "Q, MOUSE3"),
    ("look_behind", "C"),
    ("focus", "CAPSLOCK"),
    ("confirm", "ENTER"),
    ("cancel", "BACKSPACE"),
    ("view", "V, M"),
    ("menu", "ESC"),
    ("pause", "P"),
    ("map", "none"),
    ("dpad_up", "UP, T"),
    ("dpad_down", "DOWN"),
    ("dpad_left", "LEFT"),
    ("dpad_right", "RIGHT"),
    ("aim_key", "Z"),
    ("shoot_key", "X"),
    ("handbrake", "SPACE"),
    ("right_stick_mouse", "ALT"),
    ("horn", "G"),
    // Q in a vehicle -> D-pad Left (radio on foot; indicator / vehicle menu at the wheel).
    ("radio_wheel", "Q"),
    ("headlights", "H"),
    // Added after the profile shipped (see `PRESET_ADDITIONS`): puzzle drag
    // on the mouse's side buttons, and classic PC flight keys (pilot seat only).
    ("left_stick_drag", "MOUSE4"),
    ("right_stick_drag", "R, MOUSE5"),
    // W/S work the throttle, A/D the rudder. IJKL mirror the numpad pitch and roll
    // so the throttle and stick can be held together on any keyboard.
    ("flight_throttle_up", "W, NUMADD"),
    ("flight_throttle_down", "S, NUMSUBTRACT"),
    ("flight_yaw_left", "A, NUM7"),
    ("flight_yaw_right", "D, NUM9"),
    ("flight_pitch_down", "NUM8, I"),
    ("flight_pitch_up", "NUM5, K"),
    ("flight_roll_left", "NUM4, J"),
    ("flight_roll_right", "NUM6, L"),
    ("flight_fire", "SPACE, NUM0"),
    ("flight_gear", "G"),
];
#[cfg(test)]
mod deck_tests {
    use super::*;
    /// Every text of the page is in the table of its translations, and none is in it for nothing.
    #[test]
    fn every_text_of_the_page_is_translated() {
        let sources = [include_str!("deck.rs"), include_str!("visual.rs")].map(|s| s.replace("\\u{201c}", "\u{201c}").replace("\\u{201d}", "\u{201d}"));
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
            deck.name[d] = "Test".to_string();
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
            deck.save(&dir).unwrap();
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
        assert_eq!(text.trim(), "dualsense = 0 1 3 2 4 5 6 7 8 9 10 11 12 13 14 15 10 20 0 5 130 75");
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
    fn a_controller_state_is_read_as_the_diagram_lists_it() {
        let live = decode_pad([1, 0x1000 | 0x40 | 200 << 16, 0x8000_7fff, 0]);
        let down: Vec<_> = (0..16).filter(|&i| live.down[i]).map(|i| X[i]).collect();
        assert_eq!(down, ["A", "LS", "LT"]);
        assert!(live.sticks[0][0] > 0.99 && live.sticks[0][1] == -1.);
    }
    #[test]
    fn a_pressed_key_is_bound_once_the_click_that_asked_is_over() {
        let ctx = egui::Context::default();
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
