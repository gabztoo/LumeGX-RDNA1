//! One light level for a room, with the simple light (`LARP_SIMPLE_ROOM`, on; `0` leaves it out).
//!
//! The simple light works out a light for every half metre of air from what the camera has seen, and guesses where it has seen
//! nothing. The guesses show as lighter spots on a wall, as light that goes too far into a room and as a level that hangs on a
//! window in view. With this the probes in rooms take one settled level, and only a part of what the air about them has more
//! or less than that ([`OWN`]). The level is where the logarithms of the air's light about all probes in rooms settle, each held
//! within a factor of two of it (`room_settled`, `screenprobes_kept.hlsli`): a window or a lamp counts as one bright wall. It
//! stands in the place of the held mean of rooms, so a way whose end nobody has seen takes it too. The title's own cones
//! shade the corners, behind the probes. It is the same whichever way the camera looks: each of eight ways it faces keeps the
//! level seen there, and the room's is their mean (`ROOM_WAYS`), or a lit curtain in view would turn the whole room up. Into a
//! darker room the last one's light does not come along (`ROOM_LEFT`). Outside nothing changes. A room is flatter with it. By day what is bright in a room
//! also keeps its light however small or patterned it is (`kept_find`), as a curtain of leaves before the window.
//!
//! The idea of one room level that windows and lamps cannot pull is the Ravana project's
//! (<https://github.com/iamsandakelum/ravana>), which uses it for reflections without ray tracing. That
//! a bright thing loses light only for being far over a limit, not for being small, is how Ravana and Larp-Navi do it. The code
//! is ours.

use std::sync::OnceLock;

/// How much of its own difference from the level a place keeps, as a power. In four recorded ray-traced views of one house a
/// third took away two thirds of the difference between neighbours and was as near to the ray-traced light as before on the whole.
const OWN: f32 = 1.0 / 3.0;

/// The part asked for: [`OWN`] unless something else is; `flat` is none, a number between 0 and 1 itself; `0` leaves the simple light as
/// it was without a level.
fn asked(value: Option<&str>) -> Option<f32> {
    match value.unwrap_or_default().trim() {
        "0" | "off" | "false" | "no" => None,
        "flat" => Some(0.0),
        v => Some(v.parse().ok().filter(|v| *v > 0.0 && *v < 1.0).unwrap_or(OWN)),
    }
}
pub(super) fn own() -> Option<f32> {
    static OF: OnceLock<Option<f32>> = OnceLock::new();
    *OF.get_or_init(|| {
        let own = asked(std::env::var("LARP_SIMPLE_ROOM").ok().as_deref());
        if let Some(own) = own {
            tracing::info!(own, "screen probes: with the simple light a room has one settled level, and a place this part of its own difference from it (LARP_SIMPLE_ROOM=0 leaves it out)");
        }
        own
    })
}
/// What holds where `LARP_SIMPLE_ROOM_LEFT` is not set.
const LEFT_DEFAULT: bool = true;
/// Whether a brighter room's level is left behind on the way into a darker one, and an old one goes (`LARP_SIMPLE_ROOM_LEFT=0`:
/// both stay).
pub(super) fn left() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on_or("LARP_SIMPLE_ROOM_LEFT", LEFT_DEFAULT))
}
/// What stands before the simple light's text.
pub(super) fn define(own: Option<f32>, left: bool) -> String {
    let left = if left { "#define SIMPLE_ROOM_LEFT 1\r\n" } else { "" };
    own.map_or(String::new(), |own| format!("#define SIMPLE_ROOM 1\r\n#define SIMPLE_ROOM_OWN {own:.4}\r\n{left}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screenprobes::simple;
    use windows::core::s;

    #[test]
    fn it_is_on_unless_turned_off() {
        assert!([None, Some(""), Some(" 1 "), Some("2"), Some("-1"), Some("on"), Some("NaN")].into_iter().all(|v| asked(v) == Some(OWN)));
        assert_eq!([Some(" 0 "), Some("off"), Some("flat"), Some("0.2")].map(asked), [None, None, Some(0.0), Some(0.2)]);
        assert_eq!((define(None, true), define(Some(0.0), false)), (String::new(), "#define SIMPLE_ROOM 1\r\n#define SIMPLE_ROOM_OWN 0.0000\r\n".to_string()));
    }

    /// It compiles with every other part of the simple light; it changes the pass that settles the level, the one
    /// that finds what is in view and the probes', and
    /// the normal light knows nothing of it.
    #[test]
    fn its_programs_compile_and_nothing_else_changes() {
        let entries = [s!("kept_find"), s!("kept_means"), s!("kept_air"), simple::ENTRY];
        let code = |text: &str| entries.map(|e| crate::host::compile(text, e, s!("cs_5_1")).unwrap_or_else(|e| panic!("{e}")));
        let text = simple::text(true, false, false);
        let off = code(&text);
        for own in [OWN, 0.0] {
            let on = code(&format!("{}{text}", define(Some(own), true)));
            assert_eq!(std::array::from_fn::<bool, 4, _>(|i| on[i] != off[i]), [true, true, false, true], "{own}");
        }
        // (In play the air knows its own room, `KEPT_OWN`: without a level, after a cut, it then takes the ways it knows alone.)
        let text = format!("#define KEPT_OWN 1\r\n{text}");
        let (off, on) = (code(&text), code(&format!("{}{text}", define(Some(OWN), true))));
        assert_eq!(std::array::from_fn::<bool, 4, _>(|i| on[i] != off[i]), [true, true, true, true]);
        let levels = |left| crate::host::compile(&format!("{}{text}", define(Some(OWN), left)), s!("kept_means"), s!("cs_5_1")).expect("compiles");
        assert!(levels(true) != levels(false), "what is left behind is the levels' pass's");
        code(&format!("{}{}{}{}", simple::mended(), simple::glare::define(true), define(Some(OWN), true), simple::text(true, true, true)));
        assert!(!crate::screenprobes::source().contains("#define SIMPLE_ROOM"));
    }

    /// The level as the shader settles it, on numbers: a third of the surfaces at a hundred times the wall's light move it
    /// by less than one stop, where a mean would be 34 times over; another room is followed soon.
    #[test]
    fn a_window_does_not_pull_it_and_another_room_does() {
        let text = include_str!("../../screenprobes_kept.hlsli");
        let number = |name: &str| -> f64 { text.split(&format!("static const float {name} = ")).nth(1).unwrap().split(';').next().unwrap().parse().unwrap() };
        let [settles, jumps, most, past, falls, under] = ["ROOM_SETTLES", "ROOM_JUMPS", "ROOM_MOST_PAST", "ROOM_PAST", "ROOM_FALLS", "ROOM_UNDER"].map(number);
        let step = |at: f64, of: &[f64]| {
            let off: Vec<f64> = of.iter().map(|l| l.log2() - at).collect();
            let (above, below): (Vec<f64>, Vec<f64>) = (off.iter().copied().filter(|o| *o > past).collect(), off.iter().copied().filter(|o| *o < -under).collect());
            let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
            let held: Vec<f64> = off.iter().map(|o| o.clamp(-1.0, 1.0)).collect();
            at + if above.len() as f64 > most * off.len() as f64 {
                jumps * mean(&above)
            } else if below.len() as f64 > most * off.len() as f64 {
                falls * mean(&below)
            } else {
                settles * mean(&held)
            }
        };
        let window: Vec<f64> = (0..90).map(|i| if i % 3 == 0 { 100.0 } else { 1.0 }).collect();
        let end = (0..2000).fold(0.0, |at, _| step(at, &window));
        assert!((0.0..1.0).contains(&end), "{end}");
        let dark = vec![0.05; 90];
        let after = (0..4).fold(0.0, |at, _| step(at, &dark));
        assert!((after - 0.05f64.log2()).abs() < 0.2, "{after} four frames after");
        let lit = vec![20.0; 90];
        let after = (0..30).fold(0.0, |at, _| step(at, &lit));
        assert!((after - 20f64.log2()).abs() < 0.1, "{after} a second after");
    }
}
