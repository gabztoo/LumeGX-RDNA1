//! Physical input only. Never remap keyboard emulation or virtual menu events.
use super::PadState;
use std::sync::OnceLock;
#[derive(Clone, Debug)]
struct Mapping {
    source: [usize; 16],
    tuning: [u8; 6],
}

/// The buttons as `gamepads.ini` names them, in the order of `PadState`'s bits, then the triggers.
/// `xbox.a = b`: what A does in the game is done with B. The launcher writes them (`layout.rs`).
const BUTTONS: [&str; 17] = [
    "menu", "view", "a", "b", "x", "y", "up", "down", "left", "right", "lb", "rb", "ls", "rs", "lt", "rt", "none",
];
/// The dead zones and sensitivities, in percent.
const TUNING: [&str; 6] = [
    "left_stick_dead_zone",
    "right_stick_dead_zone",
    "left_trigger_dead_zone",
    "right_trigger_dead_zone",
    "left_stick_sensitivity",
    "right_stick_sensitivity",
];

/// The layout of `device`, none where the file has no line of it. Each line is read by its name:
/// one that is missing, unknown or makes no sense leaves the others as they are.
fn parse(text: &str, device: &str) -> Option<Mapping> {
    let mut map = Mapping { source: std::array::from_fn(|i| i), tuning: [0, 0, 0, 0, 100, 100] };
    let mut any = false;
    for (key, value) in text.trim_start_matches('\u{feff}').lines().filter_map(|l| l.split_once('=')) {
        let Some((of, name)) = key.trim().split_once('.') else { continue };
        if !of.eq_ignore_ascii_case(device) {
            continue;
        }
        let value = value.trim();
        let at = |list: &[&str], name: &str| list.iter().position(|n| n.eq_ignore_ascii_case(name));
        if let (Some(i), Some(from)) = (at(&BUTTONS[..16], name), at(&BUTTONS, value)) {
            map.source[i] = from;
            any = true;
        } else if let (Some(i), Ok(v)) = (at(&TUNING, name), value.parse::<u8>()) {
            if if i < 4 { v <= 90 } else { (10..=200).contains(&v) } {
                map.tuning[i] = v;
                any = true;
            }
        }
    }
    any.then_some(map)
}
fn zone(x: f32, d: u8) -> f32 {
    let z = d as f32 / 100.;
    ((x - z) / (1. - z)).clamp(0., 1.)
}
fn axis(x: f32, y: f32, d: u8, gain: u8) -> (f32, f32) {
    if d == 0 && gain == 100 {
        return (x, y);
    }
    let r = x.hypot(y);
    if r == 0. {
        return (0., 0.);
    }
    let k = (zone(r, d) * gain as f32 / 100.).min(1.) / r;
    (x * k, y * k)
}
impl Mapping {
    fn apply(&self, mut p: PadState) -> PadState {
        let [l, r, lt, rt, l_gain, r_gain] = self.tuning;
        (p.left_x, p.left_y) = axis(p.left_x, p.left_y, l, l_gain);
        (p.right_x, p.right_y) = axis(p.right_x, p.right_y, r, r_gain);
        let buttons = p.buttons;
        let triggers = [zone(p.left_trigger, lt), zone(p.right_trigger, rt)];
        let read = |i: usize| match self.source[i] {
            s @ 0..=13 => ((buttons >> s) & 1) as f32,
            14 => triggers[0],
            15 => triggers[1],
            _ => 0.,
        };
        p.buttons &= !0x3fff;
        for i in 0..14 {
            if read(i) >= 0.5 {
                p.buttons |= 1 << i;
            }
        }
        p.left_trigger = read(14);
        p.right_trigger = read(15);
        p
    }
}
pub(super) fn mapped(p: PadState, ps: bool) -> PadState {
    static MAPS: OnceLock<[Option<Mapping>; 2]> = OnceLock::new();
    let m = MAPS.get_or_init(|| {
        let file = super::mouse::default_controls_save_path();
        let text = std::fs::read_to_string(file.with_file_name("gamepads.ini")).unwrap_or_default();
        let maps = ["xbox", "dualsense"].map(|id| parse(&text, id));
        tracing::info!(xbox = maps[0].is_some(), dualsense = maps[1].is_some(), "input: controller layouts of gamepads.ini");
        maps
    });
    m[ps as usize].as_ref().map_or(p, |rule| rule.apply(p))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_physical_binding() {
        for id in ["xbox", "dualsense"] {
            for dest in 0..16 {
                for src in 0..=16 {
                    let line = |i: usize| format!("{id}.{} = {}\n", BUTTONS[i], BUTTONS[if i == dest { src } else { 16 }]);
                    let m = parse(&(0..16).map(line).collect::<String>(), id).unwrap();
                    let p = m.apply(PadState {
                        buttons: if src < 14 { 1 << src } else { 0 },
                        left_trigger: (src == 14) as u8 as f32,
                        right_trigger: (src == 15) as u8 as f32,
                        ..Default::default()
                    });
                    let mask = p.buttons
                        | (((p.left_trigger > 0.) as u32) << 14)
                        | (((p.right_trigger > 0.) as u32) << 15);
                    assert_eq!(mask, if src == 16 { 0 } else { 1 << dest });
                }
            }
        }
    }
    /// The lines the launcher's Controls page is tested to save (`deck.rs`, by the same file): Cross and Circle
    /// swapped, and an Xbox controller left as it is.
    #[test]
    fn a_layout_saved_by_the_launcher_is_read() {
        let text = include_str!("gamepads_test.ini");
        let m = parse(text, "dualsense").unwrap();
        assert_eq!(m.tuning, [10, 20, 0, 5, 130, 75]);
        assert_eq!(m.apply(PadState { buttons: 1 << 2, ..Default::default() }).buttons, 1 << 3);
        assert!(parse(text, "xbox").is_none());
        // Less, more, and nonsense: what is known is taken.
        let m = parse("xbox.a = b\r\nxbox.new_thing = 7\r\nxbox.b = nonsense\r\nxbox.left_stick_dead_zone = 95\r\nXbox.right_stick_dead_zone = 12\r\n", "xbox").unwrap();
        assert_eq!((m.source[2], m.source[3], m.tuning), (3, 3, [0, 12, 0, 0, 100, 100]));
    }
    #[test]
    fn calibration() {
        let m = Mapping {
            source: std::array::from_fn(|i| i),
            tuning: [20, 30, 40, 50, 200, 50],
        };
        let p = m.apply(PadState {
            left_x: 0.6,
            right_y: -1.,
            left_trigger: 0.25,
            right_trigger: 0.75,
            ..Default::default()
        });
        assert!(p.left_x > 0.999);
        assert_eq!(
            (p.right_y, p.left_trigger, p.right_trigger),
            (-0.5, 0., 0.5)
        );
        assert_eq!(axis(0.1, -0.1, 20, 100), (0., -0.));
        assert!(parse("xbox = 1\nxbox. = a\n.a = b", "xbox").is_none());
    }
}
