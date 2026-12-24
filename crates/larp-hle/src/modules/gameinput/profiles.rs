//! Physical input only. Never remap keyboard emulation or virtual menu events.
use super::PadState;
use std::sync::OnceLock;
#[derive(Clone, Debug)]
struct Mapping {
    source: [usize; 16],
    tuning: [u8; 6],
}

fn parse(text: &str, device: &str) -> Option<Mapping> {
    let line = text.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == device).then_some(v)
    })?;
    let values = line
        .split_whitespace()
        .map(str::parse::<u8>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    if values.len() != 22
        || values[..16].iter().any(|v| *v > 16)
        || values[16..20].iter().any(|v| *v > 90)
        || values[20..].iter().any(|v| !(10..=200).contains(v))
    {
        return None;
    }
    Some(Mapping {
        source: std::array::from_fn(|i| values[i] as usize),
        tuning: values[16..].try_into().ok()?,
    })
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
                    let mut line = vec!["16".to_string(); 16];
                    line[dest] = src.to_string();
                    let m =
                        parse(&format!("{id} = {} 0 0 0 0 100 100", line.join(" ")), id).unwrap();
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
    /// The line the launcher's Controls page is tested to save (`deck.rs`): Cross and Circle
    /// swapped, and an Xbox controller left as it is.
    #[test]
    fn a_layout_saved_by_the_launcher_is_read() {
        let text = "dualsense = 0 1 3 2 4 5 6 7 8 9 10 11 12 13 14 15 10 20 0 5 130 75\r\n";
        let m = parse(text, "dualsense").unwrap();
        assert_eq!(m.tuning, [10, 20, 0, 5, 130, 75]);
        assert_eq!(m.apply(PadState { buttons: 1 << 2, ..Default::default() }).buttons, 1 << 3);
        assert!(parse(text, "xbox").is_none());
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
        assert!(parse("xbox = 1", "xbox").is_none());
    }
}
