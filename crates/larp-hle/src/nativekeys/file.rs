//! The key file of `LARP_CONTROLS=native`: which keys fire which of the title's actions, by the
//! title's own names.
//!
//! ```text
//! PAD_RLEFT = Space            every action the title has on that pad button
//! PAD_LX = -A, D               a stick: `-` before the keys of its negative half
//! INPUT_RELOAD = R             one action, in place of its pad button's keys
//! 0x8BB791AC = CapsLock        an action whose name is not known, by its hash
//! INPUT_DANCE = none           no key
//! ```
//!
//! A line that cannot be read is left out and named; the others stand.

use std::collections::{BTreeMap, HashMap};

/// The keys of an action or a pad source, first choice first.
pub(crate) type Binding = Vec<Key>;

/// A source of keyboard or mouse, and whether it stands for the negative half of an axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    pub(crate) source: u32,
    pub(crate) negative: bool,
}

impl Key {
    /// Whether it is down or up: no wheel, no motion of the mouse.
    fn is_held(self) -> bool {
        matches!(self.source, 0..=0xFF | 0x1000..=0x1004)
    }
}

/// The two ways the camera turns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Axis {
    Across,
    Up,
}

/// The title's actions for them, and the pad sources they are on.
const LOOK: [(Axis, &str, u32); 2] = [(Axis::Across, "INPUT_LOOK_LR", 0x3012), (Axis::Up, "INPUT_LOOK_UD", 0x3013)];

/// While one of its keys is held the mouse moves the pad's right stick.
const STICK: &str = "MOUSE_TO_STICK";
const PAD_CLASS: u32 = 0x3000;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct KeyFile {
    /// By pad source (`PAD_*`).
    pad: HashMap<u32, Binding>,
    /// By the hash of an action's name.
    actions: HashMap<u32, Binding>,
    pub(crate) stick: Vec<u32>,
    /// The actions named, by their hashes.
    names: BTreeMap<u32, String>,
}

/// The hash the title names its actions by: Jenkins' one at a time over the lower-case name.
pub(crate) fn hash(name: &str) -> u32 {
    let mut h = 0u32;
    for byte in name.bytes() {
        h = h.wrapping_add(u32::from(byte.to_ascii_lowercase()));
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// Names for keys besides the title's own (`KEY_*`, `MOUSE_*`).
const PLAIN: [(&str, u32); 65] = [
    ("Enter", 0x0D),
    ("Return", 0x0D),
    ("Backspace", 0x08),
    ("Tab", 0x09),
    ("Space", 0x20),
    ("Esc", 0x1B),
    ("Escape", 0x1B),
    ("MenuEsc", super::codes::MENU_ESCAPE as u32),
    ("CapsLock", 0x14),
    ("Caps", 0x14),
    ("Shift", 0xA0),
    ("LShift", 0xA0),
    ("RShift", 0xA1),
    ("Ctrl", 0xA2),
    ("LCtrl", 0xA2),
    ("RCtrl", 0xA3),
    ("Alt", 0xA4),
    ("LAlt", 0xA4),
    ("RAlt", 0xA5),
    ("Up", 0x26),
    ("Down", 0x28),
    ("Left", 0x25),
    ("Right", 0x27),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("Home", 0x24),
    ("End", 0x23),
    ("Insert", 0x2D),
    ("Delete", 0x2E),
    ("Pause", 0x13),
    ("NumLock", 0x90),
    ("ScrollLock", 0x91),
    ("NumEnter", 0xFD),
    ("NumPlus", 0x6B),
    ("NumMinus", 0x6D),
    ("NumMultiply", 0x6A),
    ("NumDivide", 0x6F),
    ("NumDecimal", 0x6E),
    ("Semicolon", 0xBA),
    ("Equals", 0xBB),
    ("Comma", 0xBC),
    ("Minus", 0xBD),
    ("Period", 0xBE),
    ("Slash", 0xBF),
    ("Grave", 0xC0),
    ("LBracket", 0xDB),
    ("Backslash", 0xDC),
    ("RBracket", 0xDD),
    ("Apostrophe", 0xDE),
    ("Mouse1", 0x1000),
    ("Mouse2", 0x1001),
    ("Mouse3", 0x1002),
    ("Mouse4", 0x1003),
    ("Mouse5", 0x1004),
    ("LMB", 0x1000),
    ("RMB", 0x1001),
    ("MMB", 0x1002),
    ("MouseLeft", 0x1000),
    ("MouseRight", 0x1001),
    ("MouseMiddle", 0x1002),
    ("WheelUp", 0x1008),
    ("WheelDown", 0x1009),
    ("MouseX", 0x100A),
    ("MouseY", 0x100B),
    ("Less", 0xE2),
];

/// The source a key's name stands for: keyboard or mouse only.
pub(crate) fn key_by_name(name: &str) -> Option<u32> {
    if let Some((_, source)) = PLAIN.iter().find(|(plain, _)| plain.eq_ignore_ascii_case(name)) {
        return Some(*source);
    }
    let upper = name.to_ascii_uppercase();
    if let [one] = upper.as_bytes()
        && one.is_ascii_alphanumeric()
    {
        return Some(u32::from(*one));
    }
    if let Some(n) = upper.strip_prefix('F').and_then(|n| n.parse::<u32>().ok())
        && (1..=24).contains(&n)
    {
        return Some(0x6F + n);
    }
    if let Some(n) = upper.strip_prefix("NUM").and_then(|n| n.parse::<u32>().ok())
        && n <= 9
    {
        return Some(0x60 + n);
    }
    crate::inputnames::param_by_name(&upper).filter(|p| *p <= 0xFF || p & 0xF000 == 0x1000)
}

fn binding(text: &str) -> Result<Binding, String> {
    let mut keys = Binding::new();
    if text.eq_ignore_ascii_case("none") {
        return Ok(keys);
    }
    for part in text.split(',').map(str::trim) {
        let (negative, name) = match part.strip_prefix('-') {
            Some(rest) if !rest.is_empty() => (true, rest.trim()),
            _ => (false, part),
        };
        if name.is_empty() {
            return Err("a key is missing".to_owned());
        }
        let source = key_by_name(name).ok_or_else(|| format!("no key is called {name:?}"))?;
        let key = Key { source, negative };
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    Ok(keys)
}

impl KeyFile {
    /// `text` over what is there: its lines take the place of the same names' lines. The lines
    /// left out, each with its number and why.
    pub(crate) fn read(&mut self, text: &str) -> Vec<String> {
        let mut left_out = Vec::new();
        for (at, line) in text.trim_start_matches('\u{FEFF}').lines().enumerate() {
            let line = line.split(['#', ';']).next().unwrap_or_default().trim();
            if line.is_empty() || line.starts_with('[') {
                continue;
            }
            if let Err(why) = self.line(line) {
                left_out.push(format!("line {}: {why}", at + 1));
            }
        }
        left_out
    }

    fn line(&mut self, line: &str) -> Result<(), String> {
        let (name, keys) = line.split_once('=').ok_or("no = in it")?;
        let name = name.trim();
        let keys = binding(keys.trim())?;
        if name.eq_ignore_ascii_case(STICK) {
            self.stick = keys.iter().map(|k| k.source).collect();
        } else if name.get(..4).is_some_and(|start| start.eq_ignore_ascii_case("PAD_")) {
            let source = crate::inputnames::param_by_name(&name.to_ascii_uppercase())
                .filter(|p| p & 0xF000 == PAD_CLASS)
                .ok_or_else(|| format!("no pad source is called {name:?}"))?;
            self.pad.insert(source, keys);
        } else {
            let hash = if let Some(hex) = name.strip_prefix("0x").or_else(|| name.strip_prefix("0X")) {
                u32::from_str_radix(hex, 16).map_err(|_| format!("{name:?} is no hash"))?
            } else if !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                hash(name)
            } else {
                return Err(format!("{name:?} is no action's name"));
            };
            self.names.insert(hash, name.to_owned());
            self.actions.insert(hash, keys);
        }
        Ok(())
    }

    /// The keys a line of its own gives an action.
    pub(crate) fn action(&self, hash: u32) -> Option<&Binding> {
        self.actions.get(&hash)
    }

    /// The keys that stand for a pad source.
    pub(crate) fn pad(&self, source: u32) -> &[Key] {
        self.pad.get(&source).map_or(&[], Vec::as_slice)
    }

    /// The keys that turn the camera: they push the stand-in pad's right stick
    /// (`gameinput::mouse::native_pad`), which leaves out those that fly while the player does.
    pub(crate) fn look(&self) -> impl Iterator<Item = (Axis, Key)> + '_ {
        LOOK.into_iter().flat_map(|(axis, action, pad)| {
            let keys = self.action(hash(action)).map_or_else(|| self.pad(pad), Vec::as_slice);
            keys.iter().filter(|key| key.is_held()).map(move |&key| (axis, key))
        })
    }

    /// Whether a key is one of [`KeyFile::look`]'s by the line that names it: of the action `hash`
    /// itself, or (`None`) of the pad source `pad`. The title gets no mapping of it.
    pub(crate) fn is_look(hash_of: Option<u32>, pad: u32, key: Key) -> bool {
        key.is_held()
            && match hash_of {
                Some(action) => LOOK.iter().any(|l| hash(l.1) == action),
                None => LOOK.iter().any(|l| l.2 == pad),
            }
    }

    /// What prompts show for a pad source. The right stick's keys as they come are left out: the
    /// camera is the mouse's first.
    pub(crate) fn pad_shown(&self, source: u32) -> &[Key] {
        static COMES: std::sync::LazyLock<KeyFile> = std::sync::LazyLock::new(defaults);
        let keys = self.pad(source);
        if LOOK.iter().any(|l| l.2 == source) && keys == COMES.pad(source) { &[] } else { keys }
    }

    /// Whether a key flies an aircraft.
    pub(crate) fn flies(&self, source: u32) -> bool {
        const FLYING: [&str; 6] = [
            "INPUT_VEH_FLY_THROTTLE_UP",
            "INPUT_VEH_FLY_THROTTLE_DOWN",
            "INPUT_VEH_FLY_YAW_LEFT",
            "INPUT_VEH_FLY_YAW_RIGHT",
            "INPUT_VEH_FLY_ROLL_LR",
            "INPUT_VEH_FLY_PITCH_UD",
        ];
        FLYING.iter().filter_map(|name| self.action(hash(name))).flatten().any(|key| key.source == source)
    }

    /// The names that are none of the title's actions `known` by hash.
    pub(crate) fn unknown(&self, known: &[u32]) -> Vec<String> {
        self.names.iter().filter(|(hash, _)| !known.contains(hash)).map(|(_, name)| name.clone()).collect()
    }

    /// The first key of `action`, or of `pad` when the action has no line of its own.
    pub(crate) fn first(&self, action: &str, pad: u32) -> Option<u32> {
        let keys = self.action(hash(action)).map_or_else(|| self.pad(pad), Vec::as_slice);
        keys.first().map(|k| k.source)
    }
}

/// The keys as they come: what a file's lines are read over.
const DEFAULTS: &str = include_str!("keys.ini");

/// A new key file: the defaults to look at, each behind a `#`, so that a later version's hold for
/// every line the player has not made his own.
pub(crate) fn new_file() -> String {
    let line = |line: &str| {
        let shown = !line.is_empty() && !line.starts_with(['#', '[']);
        format!("{}{line}\r\n", if shown { "#" } else { "" })
    };
    DEFAULTS.lines().map(line).collect()
}

/// The defaults, read.
pub(crate) fn defaults() -> KeyFile {
    let mut file = KeyFile::default();
    file.read(DEFAULTS);
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(source: u32) -> Key {
        Key { source, negative: false }
    }

    #[test]
    fn names_are_hashed_as_the_title_does() {
        assert_eq!(hash("INPUT_ATTACK"), 0x07CE_1E61);
        assert_eq!(hash("input_attack"), 0x07CE_1E61);
    }

    #[test]
    fn a_line_is_an_action_a_hash_or_a_pad_source() {
        let mut file = KeyFile::default();
        let left_out = file.read(
            "\u{FEFF}# keys\r\n[On foot]\r\nINPUT_RELOAD = R, mouse4 ; and a side button\r\n0x8bb791ac=CapsLock\r\n\
             pad_lx = -A, D\r\nINPUT_DANCE = none\r\nMOUSE_TO_STICK = LAlt\r\n",
        );
        assert_eq!(left_out, Vec::<String>::new());
        assert_eq!(file.action(hash("INPUT_RELOAD")), Some(&vec![key(0x52), key(0x1003)]));
        assert_eq!(file.action(0x8BB7_91AC), Some(&vec![key(0x14)]));
        assert_eq!(file.pad(0x3010), [Key { source: 0x41, negative: true }, key(0x44)]);
        assert_eq!(file.action(hash("INPUT_DANCE")), Some(&vec![]));
        assert_eq!(file.stick, [0xA4]);
        assert_eq!(file.action(hash("INPUT_JUMP")), None);
    }

    #[test]
    fn i_j_k_l_look_round_unless_the_player_has_other_keys_for_it() {
        let look = |file: &KeyFile| file.look().map(|(axis, k)| (axis, k.negative, k.source as u8)).collect::<Vec<_>>();
        let mut file = defaults();
        use Axis::{Across, Up};
        assert_eq!(look(&file), [(Across, true, b'J'), (Across, false, b'L'), (Up, true, b'I'), (Up, false, b'K')]);
        assert!(file.pad_shown(0x3012).is_empty(), "the mouse is shown");
        file.read("PAD_RX = -Num4, Num6\nINPUT_LOOK_UD = -Home, End, MouseY");
        assert_eq!(look(&file), [(Across, true, 0x64), (Across, false, 0x66), (Up, true, 0x24), (Up, false, 0x23)]);
        assert_eq!(file.pad_shown(0x3012).len(), 2);
        file.read("PAD_RX = none\nINPUT_LOOK_UD = none");
        assert_eq!(look(&file), []);
    }

    /// The keys as every release had them (Classic PC on the title's Default scheme).
    #[test]
    fn the_defaults_are_the_keys_of_the_releases() {
        let file = defaults();
        let keys = |action: &str, pad: u32| {
            file.action(hash(action)).map_or_else(|| file.pad(pad), Vec::as_slice).iter().map(|k| k.source).collect::<Vec<_>>()
        };
        for (action, pad, old) in [
            ("INPUT_JUMP", 0x3006, "Space"),
            ("INPUT_SPRINT", 0x300A, "Shift"),
            ("INPUT_DUCK", 0x3005, "Ctrl"),
            ("INPUT_MELEE_ATTACK", 0x3007, "B"),
            ("INPUT_RELOAD", 0x3007, "B"),
            ("INPUT_ENTER", 0x3004, "F"),
            ("INPUT_ENTER", 0x3004, "E"),
            ("INPUT_COVER", 0x300B, "Q"),
            ("INPUT_COVER", 0x300B, "Mouse3"),
            ("INPUT_AIM", 0x3009, "Z"),
            ("INPUT_ATTACK", 0x300C, "X"),
            ("INPUT_PHONE", 0x3000, "T"),
            ("INPUT_MAP", 0x300E, "M"),
            ("INPUT_MAP", 0x300E, "V"),
            ("INPUT_VEH_HORN", 0x300A, "G"),
            ("INPUT_VEH_HEADLIGHT", 0x3003, "H"),
            ("INPUT_VEH_NEXT_RADIO", 0x3001, "Q"),
            ("INPUT_VEH_EXIT", 0x3004, "F"),
            ("INPUT_VEH_HANDBRAKE", 0x3006, "Space"),
            ("INPUT_VEH_CAR_ACCELERATE", 0x300C, "W"),
            ("INPUT_VEH_CAR_BRAKE", 0x3009, "S"),
            ("INPUT_VEH_CAR_ATTACK", 0x300B, "Mouse1"),
            ("INPUT_VEH_FLY_YAW_LEFT", 0x3007, "A"),
            ("INPUT_VEH_FLY_PITCH_UD", 0x3011, "K"),
            ("INPUT_VEH_FLY_ATTACK", 0x300B, "Space"),
            ("INPUT_FRONTEND_ACCEPT", 0x3006, "Space"),
            ("INPUT_FRONTEND_CANCEL", 0x3005, "Backspace"),
            ("INPUT_FRONTEND_LB", 0x3008, "Tab"),
            ("INPUT_FRONTEND_RB", 0x300B, "Q"),
        ] {
            assert!(keys(action, pad).contains(&key_by_name(old).unwrap()), "{action}: {old}");
        }
        // Old keys are on nothing new: R and Mouse5 turn the stick, G and Q at the wheel do one thing.
        assert_eq!(file.stick, [0xA4, 0x52, 0x1004]);
        assert!(file.actions.values().chain(file.pad.values()).flatten().all(|k| !file.stick.contains(&k.source)));
        assert!(!keys("INPUT_VEH_HANDBRAKE_ALT", 0x300B).contains(&u32::from(b'Q')));
        // The look keys do nothing else but fly.
        for (name, keys) in file.names.iter().map(|(hash, name)| (name, &file.actions[hash])).filter(|n| !n.0.contains("_FLY_") && !n.0.starts_with("0x")) {
            assert!(keys.iter().all(|k| !(0x49..=0x4C).contains(&k.source)), "{name}");
        }
        assert!([b'I', b'J', b'K', b'L'].iter().all(|&k| file.flies(u32::from(k))) && !file.flies(u32::from(b'T')));
    }

    #[test]
    fn one_bad_line_is_named_and_the_others_stand() {
        let mut file = KeyFile::default();
        let left_out = file.read("INPUT_JUMP = Space\nINPUT_RELOAD = Banana\nINPUT_AIM\nPAD_XX = A\nINPUT_COVER = Q,\nINPUT_DUCK = C\n");
        assert_eq!(left_out.len(), 4, "{left_out:?}");
        assert!(left_out[0].starts_with("line 2:") && left_out[0].contains("Banana"));
        assert!(file.action(hash("INPUT_JUMP")).is_some() && file.action(hash("INPUT_DUCK")).is_some());
        assert_eq!(file.action(hash("INPUT_RELOAD")), None);
    }

    #[test]
    fn a_name_the_title_does_not_have_is_told() {
        let mut file = KeyFile::default();
        file.read("INPUT_JUMP = Space\nINPUT_JUMPP = Space");
        assert_eq!(file.unknown(&[hash("INPUT_JUMP")]), ["INPUT_JUMPP"]);
    }

    #[test]
    fn a_later_line_takes_an_earlier_ones_place() {
        let mut file = defaults();
        file.read("INPUT_RELOAD = G");
        assert_eq!(file.action(hash("INPUT_RELOAD")), Some(&vec![key(0x47)]));
    }

    #[test]
    fn keys_go_by_plain_names_and_by_the_titles() {
        for (name, source) in [("W", 0x57), ("w", 0x57), ("7", 0x37), ("F5", 0x74), ("Num4", 0x64), ("KEY_W", 0x57), ("MOUSE_LEFT", 0x1000), ("lshift", 0xA0), ("WheelUp", 0x1008), ("Delete", 0x2E)] {
            assert_eq!(key_by_name(name), Some(source), "{name}");
        }
        for name in ["PAD_LX", "F25", "Num10", "", "CURSOR_X"] {
            assert_eq!(key_by_name(name), None, "{name}");
        }
    }

    #[test]
    fn a_new_file_shows_the_defaults_and_sets_none() {
        let new = new_file();
        let mut file = KeyFile::default();
        assert_eq!(file.read(&new), Vec::<String>::new());
        assert_eq!(file, KeyFile::default());
        assert!(new.contains("\r\n[On foot]\r\n#INPUT_SPRINT = LShift\r\n"));
        // With the # taken away a line counts.
        file.read(&new.replace("#INPUT_SPRINT = LShift", "INPUT_SPRINT = J"));
        assert_eq!(file.action(hash("INPUT_SPRINT")), Some(&vec![key(0x4A)]));
        assert_eq!(file.actions.len() + file.pad.len() + file.stick.len(), 1);
    }

    #[test]
    fn the_defaults_have_no_line_left_out_and_name_each_pad_source() {
        assert_eq!(KeyFile::default().read(DEFAULTS), Vec::<String>::new());
        let file = defaults();
        for source in (0x3000..=0x3011).chain([0x3012, 0x3013]) {
            assert!(file.pad.contains_key(&source), "{source:#x}");
        }
        // The keys the layer keeps for itself.
        let kept: Vec<u32> = (0x75..=0x79).collect();
        assert!(file.pad.values().chain(file.actions.values()).flatten().all(|k| !kept.contains(&k.source)));
        assert_eq!(file.first("INPUT_MAP_MENU_ACCEPT", 0x3006), Some(0x0D));
    }
}
