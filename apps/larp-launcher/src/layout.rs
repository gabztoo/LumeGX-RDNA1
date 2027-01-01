//! A layout of the Controls page: which key or button does what, and the files the game reads it
//! from (`controls.ini` for the keyboard, `gamepads.ini` for the controllers).
use super::{say, visual};
use crate::{play, settings::Settings};
use serde::{Deserialize, Serialize};
use std::{io, path::Path};

pub const PAD: [&str; 2] = ["xbox", "dualsense"];
pub const X: [&str; 17] = [
    "Menu", "View", "A", "B", "X", "Y", "↑", "↓", "←", "→", "LB", "RB", "LS", "RS", "LT", "RT",
    "None",
];
pub const PS: [&str; 17] = [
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
pub const LABELS: [&str; 16] = [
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
/// The buttons as `gamepads.ini` names them, in the order of `X`. An action is named by the button
/// it is on in the default layout: `xbox.a = b` puts A's action on B.
const BUTTONS: [&str; 17] = ["menu", "view", "a", "b", "x", "y", "up", "down", "left", "right", "lb", "rb", "ls", "rs", "lt", "rt", "none"];
/// `Layout::tune` as `gamepads.ini` names it, in percent.
const TUNING: [&str; 6] = ["left_stick_dead_zone", "right_stick_dead_zone", "left_trigger_dead_zone", "right_trigger_dead_zone", "left_stick_sensitivity", "right_stick_sensitivity"];
pub const TUNE: [&str; 3] = ["Stick deadzone", "Trigger deadzone", "Sensitivity"];
pub const KEYS: &str = "none MOUSE1 MOUSE2 MOUSE3 MOUSE4 MOUSE5 SPACE SHIFT CTRL ALT TAB ENTER ESC BACKSPACE UP DOWN LEFT RIGHT CAPSLOCK INSERT DELETE HOME END PAGEUP PAGEDOWN A B C D E F G H I J K L M N O P Q R S T U V W X Y Z 0 1 2 3 4 5 6 7 8 9 NUM0 NUM1 NUM2 NUM3 NUM4 NUM5 NUM6 NUM7 NUM8 NUM9 NUMADD NUMSUBTRACT NUMDIVIDE NUMMULTIPLY NUMDECIMAL MINUS EQUALS COMMA PERIOD SLASH SEMICOLON LBRACKET RBRACKET BACKSLASH GRAVE QUOTE F1 F2 F3 F4 F5 F6 F7 F8 F9 F10 F11 F12 LSHIFT RSHIFT LCTRL RCTRL LALT RALT";
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
pub struct Layout {
    pub pad: [u8; 16],
    pub tune: [u8; 6],
    pub keys: Vec<String>,
    pub mouse: usize,
    pub invert: bool,
}
/// The least and the most of `Layout::tune`'s `i`: a dead zone, or a sensitivity.
pub fn range(i: usize) -> (u8, u8) {
    if i < 4 { (0, 90) } else { (10, 200) }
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
    pub fn valid(&self) -> bool {
        self.pad.iter().all(|n| *n <= 16)
            && self.keys.len() == CLASSIC.len()
            && self.mouse < 6
            && self.tune.iter().enumerate().all(|(i, n)| (range(i).0..=range(i).1).contains(n))
            && self.keys.iter().all(|v| !v.contains(['\n', '\r']))
    }
    pub fn load(root: &Path, d: usize, s: &Settings) -> Self {
        let mut a = Self::default();
        if d == 2 {
            // The keys PLAY will give the game, though the file may still have another scheme's.
            let scheme = s.get("keyboard");
            let vals = play::controls_under(scheme, &root.join("controls.ini"));
            // A key that Custom's file leaves out is the game's own, which is Modern PC's.
            if matches!(scheme, "modern" | "custom") || play::profile_in(&vals) == Some("custom") {
                a.keys = preset("modern").unwrap_or(a.keys);
            }
            a.take_keys(&vals);
            a.mouse = play::MOUSE_SENS
                .iter()
                .position(|v| *v == s.get("mouse_sens"))
                .unwrap_or(2);
            a.invert = s.on("invert_y");
        } else {
            // Each by its name: one that is missing, or not known here, leaves the others alone.
            let vals = play::ini_values(&root.join("gamepads.ini"));
            let of = |name: &str| vals.get(&format!("{}.{name}", PAD[d]));
            for (to, name) in a.pad.iter_mut().zip(BUTTONS) {
                if let Some(n) = of(name).and_then(|v| BUTTONS.iter().position(|b| b.eq_ignore_ascii_case(v))) {
                    *to = n as u8;
                }
            }
            for (i, name) in TUNING.iter().enumerate() {
                let (least, most) = range(i);
                if let Some(n) = of(name).and_then(|v| v.parse().ok()).filter(|n| (least..=most).contains(n)) {
                    a.tune[i] = n;
                }
            }
        }
        if a.valid() { a } else { Self::default() }
    }
    /// The keys that a `controls.ini`'s values name; the others stay.
    fn take_keys(&mut self, vals: &std::collections::HashMap<String, String>) {
        for (i, (k, _)) in CLASSIC.iter().enumerate() {
            // A line under the older name is the one the game goes by.
            let older = ALIASES.iter().filter(|(_, canonical)| canonical == k).find_map(|(alias, _)| vals.get(*alias));
            // For Menu and View the game puts the canonical name first.
            let fallback = || match *k {
                // (Its flight keys may be written without the lines between the words.)
                k if k.starts_with("flight_") => vals.get(&k.replace('_', "")),
                "menu" => vals.get("start"),
                "view" => vals.get("back").or_else(|| vals.get("select")),
                _ => None,
            };
            if let Some(v) = older.or_else(|| vals.get(*k)).or_else(fallback) {
                self.keys[i] = v.clone()
            }
        }
    }
    /// The player's own keys that made room for others ([`play::kept_keys`]), each as the whole layout `now` with them.
    pub fn kept(root: &Path, now: &Self) -> Vec<(String, Self)> {
        play::kept_keys(&root.join("controls.ini"))
            .into_iter()
            .filter_map(|(at, vals)| {
                let mut a = Self { keys: preset("modern")?, ..now.clone() };
                a.take_keys(&vals);
                let at = at.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
                a.valid().then(|| (crate::paths::local_time(at as i64), a))
            })
            .collect()
    }
    pub fn apply(&self, root: &Path, d: usize, s: &mut Settings) -> io::Result<()> {
        if !self.valid() {
            return Err(io::Error::other("Invalid control profile"));
        }
        if d == 2 {
            let mut values: play::Values = CLASSIC
                .iter()
                .zip(&self.keys)
                .map(|((k, _), v)| (*k, v.clone()))
                .collect();
            // The scheme chosen is put in place first, as PLAY would: the player's own keys are then kept beside the
            // file, or taken back from there, before one of them is changed.
            let path = root.join("controls.ini");
            // (A file that names no scheme has the player's keys already: they are what is shown and changed here, but
            // for Modern PC, which shows its own.)
            if s.get("keyboard") == "modern" || play::ini_values(&path).contains_key("profile") {
                play::apply_scheme(s.get("keyboard"), &path)?;
            }
            // The game also accepts older names and prioritizes these aliases.
            let existing = play::ini_values(&path);
            for (alias, canonical) in ALIASES {
                if existing.contains_key(alias)
                    && let Some((_, v)) = values.iter().find(|(k, _)| *k == canonical)
                {
                    values.push((alias, v.clone()));
                }
            }
            let sense = play::MOUSE_SENS[self.mouse];
            values.push(("profile", "custom".into()));
            // The mouse's two only where they were changed here: a sensitivity set in the game
            // (F10) to a value that is none of these choices is not put back to 1.0 by a key.
            let sensed = s.get("mouse_sens") != sense;
            let inverted = s.on("invert_y") != self.invert;
            if sensed {
                values.push(("sensitivity", sense.into()));
            }
            if inverted {
                values.push(("invert_y", (self.invert as u8).to_string()));
            }
            // What the player wrote behind a line's value stays there.
            for (k, v) in &mut values {
                if let Some(note) = existing.get(*k).and_then(|was| Some(&was[was.find([';', '#'])?..])) {
                    *v = format!("{v} {note}");
                }
            }
            play::set_ini_values(&path, &values)?;
            s.set("keyboard", "custom");
            if sensed {
                s.set("mouse_sens", sense);
            }
            if inverted {
                s.set("invert_y", if self.invert { "on" } else { "off" });
            }
        } else {
            let mut values: Vec<(String, String)> = BUTTONS.iter().zip(&self.pad).map(|(name, &on)| (format!("{}.{name}", PAD[d]), BUTTONS[usize::from(on)].into())).collect();
            values.extend(TUNING.iter().zip(&self.tune).map(|(name, v)| (format!("{}.{name}", PAD[d]), v.to_string())));
            let path = root.join("gamepads.ini");
            play::set_ini_values(&path, &values)?;
            // The game reads this one as UTF-8 alone, whatever an editor made of it.
            play::as_utf8(&path)?;
        }
        if (s.get("input") == "mnk" && d != 2) || (s.get("input") == "pad" && d == 2) {
            s.set("input", "auto");
        }
        Ok(())
    }
    pub fn conflict(&self, d: usize, i: usize) -> Option<usize> {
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
pub fn set_slot(l: &mut Layout, i: usize, slot: usize, k: &str) {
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
/// The keys of a built-in scheme, in `CLASSIC`'s order: Classic's own, or Modern PC's, which are
/// the ones the game has with no key line in `controls.ini` (`build_bindings` in the layer's
/// `gameinput/mouse.rs`: every action not named here has no key there).
pub fn preset(scheme: &str) -> Option<Vec<String>> {
    const MODERN: &[(&str, &str)] = &[
        ("move_up", "W"),
        ("move_down", "S"),
        ("move_left", "A"),
        ("move_right", "D"),
        ("sprint", "SHIFT"),
        ("jump", "SPACE"),
        ("crouch", "CTRL"),
        ("reload", "R"),
        ("enter_vehicle", "F"),
        ("interact", "E"),
        ("weapon_wheel", "TAB"),
        ("cover", "Q"),
        ("look_behind", "C"),
        ("focus", "CAPSLOCK"),
        ("confirm", "ENTER"),
        ("cancel", "BACKSPACE"),
        ("view", "V"),
        ("menu", "ESC"),
        ("pause", "P"),
        ("map", "M"),
        ("dpad_up", "UP"),
        ("dpad_down", "DOWN"),
        ("dpad_left", "LEFT"),
        ("dpad_right", "RIGHT"),
        ("aim_key", "Z"),
        ("shoot_key", "X"),
        ("handbrake", "SPACE"),
        ("right_stick_mouse", "ALT"),
    ];
    match scheme {
        "classic" => Some(CLASSIC.iter().map(|x| x.1.into()).collect()),
        "modern" => Some(CLASSIC.iter().map(|(k, _)| MODERN.iter().find(|(m, _)| m == k).map_or("none", |m| m.1).into()).collect()),
        _ => None,
    }
}
pub fn one_key(i: usize) -> bool {
    matches!(CLASSIC[i].0, "aim_key" | "shoot_key" | "handbrake" | "right_stick_mouse")
}
/// The Windows code of an input of `KEYS`. The left and right modifiers answer as the plain ones.
pub fn vk(k: &str) -> Option<i32> {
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
pub fn held() -> Option<&'static str> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    KEYS.split_whitespace().skip(1).find(|k| vk(k).is_some_and(|v| unsafe { GetAsyncKeyState(v) } < 0))
}
pub fn key_label(i: usize) -> String {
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
/// The older names `controls.ini` may have for an action, which the game reads before the newer.
const ALIASES: [(&str, &str); 19] = [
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
];
pub const CLASSIC: &[(&str, &str)] = &[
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
