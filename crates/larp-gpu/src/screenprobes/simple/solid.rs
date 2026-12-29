//! The ground of streets by day with the simple light (`LARP_SIMPLE_SOLID=street`, off). A surface outside looks at the sky through the grid of
//! what the camera has seen. A way not known took the share of the ways that are, and those are the level ones, which houses close: a street
//! between walls had a third of its daylight. Now it takes that of the ways as steep as it or more, its own and those of all in view (`skyward`,
//! `screenprobes_sky.hlsli`).
//!
//! The switch had a part for rooms as well (`1`, `rooms`): a level for each place in the air instead of one for the rooms in view. It is gone:
//! against the light followed ray by ray, dim surfaces came out too dark, twice as far off as without it. Those values do nothing now.

use std::sync::OnceLock;

#[cfg(test)]
thread_local! {
    /// A bench's own answer in the stead of the switch's.
    pub(super) static TRIED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// What the value asks for, and whether it asks for the rooms' part that is gone.
fn asked(value: Option<&str>) -> (bool, bool) {
    match value.unwrap_or_default().trim().to_ascii_lowercase().as_str() {
        "street" => (true, false),
        "1" | "on" | "true" | "yes" | "rooms" => (false, true),
        _ => (false, false),
    }
}
fn on() -> bool {
    #[cfg(test)]
    if let Some(on) = TRIED.get() {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let (on, gone) = asked(std::env::var("LARP_SIMPLE_SOLID").ok().as_deref());
        if on {
            tracing::info!("screen probes: with the simple light a way to the sky not known goes by those as steep (LARP_SIMPLE_SOLID=street)");
        }
        if gone {
            tracing::info!("screen probes: LARP_SIMPLE_SOLID had a part for rooms, which is gone: nothing is changed (street asks for what is left)");
        }
        on
    })
}
/// What stands before the simple light's text.
const DEFINED: &str = "#define SKYWARD 1\r\n#define UP_STEP(i) ((((i) & 3) << 1) | (((i) & 12) << 2))\r\n#define UP_COUNT 16\r\n";
pub(super) fn text() -> &'static str {
    if on() { DEFINED } else { "" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screenprobes::{SKYWARD, simple, skyward_asked, source_with, traced};
    use windows::core::s;

    #[test]
    fn it_is_off_unless_asked_for() {
        assert!([None, Some(""), Some("0"), Some("2"), Some("off")].into_iter().all(|v| asked(v) == (false, false)));
        assert_eq!(asked(Some(" Street ")), (true, false));
        // (From a settings file of before: no harm, and a line in the log.)
        assert!([Some(" 1 "), Some("Rooms"), Some("on")].into_iter().all(|v| asked(v) == (false, true)));
    }

    /// It compiles with the simple light's other parts and changes the pass that lights the probes and the one that settles what they told.
    #[test]
    fn its_programs_compile_and_only_they_change() {
        let entries = [s!("kept_find"), s!("kept_means"), s!("kept_air"), simple::ENTRY];
        let code = |text: &str| entries.map(|e| crate::host::compile(text, e, s!("cs_5_1")).unwrap_or_else(|e| panic!("{e}")));
        let text = format!("{}#define KEPT_REST 1\r\n#define KEPT_OWN 1\r\n#define KEPT_EDGE 1\r\n#define SIMPLE_FORGET 1\r\n{}", simple::glare::define(true), simple::text(true, false, false));
        let off = code(&text);
        let on = code(&format!("{DEFINED}{text}"));
        assert_eq!(std::array::from_fn::<bool, 4, _>(|i| on[i] != off[i]), [false, true, false, true]);
    }

    /// It compiles beside the steady light and its log (`LARP_SIMPLE_STEADY`), and where the light's rest, its own and its edge are switched off.
    #[test]
    fn it_compiles_with_the_steady_light_and_without_the_rest() {
        let made = |text: &str| {
            for e in [s!("kept_find"), s!("kept_means"), s!("kept_air"), simple::ENTRY] {
                crate::host::compile(text, e, s!("cs_5_1")).unwrap_or_else(|e| panic!("{e}"));
            }
        };
        let rest = "#define KEPT_REST 1\r\n#define KEPT_OWN 1\r\n#define KEPT_EDGE 1\r\n";
        for (steady, log) in [(true, false), (false, true), (true, true)] {
            made(&format!("{rest}{}{DEFINED}{}", simple::glare::define(true), simple::text(true, steady, log)));
        }
        made(&format!("{DEFINED}{}", simple::text(true, false, false)));
    }

    /// The traced light's own part of the same (`LARP_PROBE_SKYWARD`) changes its trace alone, and compiles beside its others.
    #[test]
    fn the_traced_lights_part_is_the_traces() {
        assert!(skyward_asked(Some(" 1 ")) && ![None, Some(""), Some("0")].into_iter().any(skyward_asked));
        let code = |more: &[&str], entry| crate::host::compile(&source_with(true, false, &[&["WORLD_CACHE", "OCC_OWN", "KEPT_LIGHT"], more].concat()), entry, s!("cs_5_1")).unwrap_or_else(|e| panic!("{e}"));
        // (The rooms' own trace has no way outside.)
        let text = |more: &[&str]| source_with(true, false, &[&["WORLD_CACHE", "OCC_OWN", "KEPT_LIGHT"], more].concat());
        let kinds = |more: &[&str]| traced::KINDS.map(|k| crate::host::compile(&format!("{k}{}", text(more)), s!("trace"), s!("cs_5_1")).unwrap_or_else(|e| panic!("{e}")));
        assert!(kinds(&[]) != kinds(&[SKYWARD]), "the trace is as without it");
        assert!(code(&[], s!("filter")) == code(&[SKYWARD], s!("filter")), "the filter changed");
        kinds(&["CAR_SHADE", SKYWARD]);
    }
}
