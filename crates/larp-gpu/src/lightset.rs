//! The light of rooms by our own rays as one set: what each of its switches means where nobody has set it. It is [`SET`] by default.
//! `LARP_LIGHT_RAYS=0` leaves the set out: then it says nothing, and each switch is off, as before there was a set. A switch that is set by itself
//! has the last word in either case, also with `0`. Where the rays can run at all is asked in `crate::swrt` as ever (`auto`: a card with
//! the memory, waves of 32 lanes, and no ray tracing of its own in use); without them none of the others comes to anything.
use std::sync::OnceLock;

/// Whether the set holds where `LARP_LIGHT_RAYS` is not set.
const DEFAULT: bool = true;

/// The set. The sun, the sky and the cloth by day belong together: without the cloth rooms are too dark. Not in it is
/// `LARP_RT_BOOKS_NEAR`, which gave no shorter frame. The last is no light: it rests the title's work for the rays while none is asked for.
const SET: [(&str, &str); 12] = [
    ("LARP_SWRT", "auto"),
    ("LARP_SWRT_LIGHT", "title"),
    ("LARP_SWRT_WORLD", "1"),
    ("LARP_SWRT_CLOTH", "1"),
    ("LARP_SWRT_POSED", "1"),
    ("LARP_SWRT_CLOTH_BACK", "1"),
    ("LARP_SWRT_STREET", "1"),
    ("LARP_SWRT_DAYLIGHT", "1"),
    ("LARP_SWRT_DAYLIGHT_CLOTH", "1"),
    ("LARP_SWRT_INSIDE", "1"),
    ("LARP_SWRT_RAY_WEIGHT", "1"),
    ("LARP_RT_BOOKS_HOLD", "1"),
];

/// What it takes of the card's memory, as measured in play on a card of 8 GB (120 to 125 MB more in use than without it), and the 16 MB
/// by which the tree's buffer has grown since (`own_mb` in `crate::swrt`).
const CARD_MB: u32 = 141;

/// Whether the set holds, by `LARP_LIGHT_RAYS`: `1` or `0`, or [`DEFAULT`] where it is neither.
fn holds(value: Option<&str>, default: bool) -> bool {
    match value.map(str::trim) {
        Some("1") => true,
        Some("0" | "off") => false,
        _ => default,
    }
}
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| holds(std::env::var("LARP_LIGHT_RAYS").ok().as_deref(), DEFAULT))
}

pub(crate) fn value(name: &str, set: Option<String>, on: bool) -> Option<String> {
    set.filter(|v| !v.trim().is_empty()).or_else(|| if on { SET.iter().find(|s| s.0 == name).map(|s| s.1.to_owned()) } else { None })
}
/// What the switch `name` says in this run: as set, or as the set has it. Every switch of [`SET`] is read here and nowhere else.
pub(crate) fn var(name: &str) -> Option<String> {
    value(name, std::env::var(name).ok(), on())
}

/// The line of the log on which light rooms have in this run and why: `runs`, whether our rays and the title's program light them, and
/// `not`, what keeps the rays from running where they are asked for.
fn line(value: Option<&str>, on: bool, runs: bool, not: Option<&str>) -> String {
    let set = matches!(value.map(str::trim), Some("0" | "off" | "1"));
    let why = match (on, set) {
        (true, true) => "LARP_LIGHT_RAYS=1",
        (true, false) => "LARP_LIGHT_RAYS is on by default",
        (false, true) => "LARP_LIGHT_RAYS=0",
        (false, false) => "LARP_LIGHT_RAYS is off by default",
    };
    if runs {
        let why = if on { why } else { "asked for by LARP_SWRT and LARP_SWRT_LIGHT themselves" };
        return format!("light in rooms: by our rays and the title's own program ({why}), with some {CARD_MB} MB of card memory. LARP_LIGHT_RAYS=0 goes back to the light without them");
    }
    match not.filter(|_| on) {
        Some(not) => format!("light in rooms: without our rays, though asked for ({why}): {not}"),
        None if on => format!("light in rooms: without our rays and the title's program, by a switch of their own ({why})"),
        None => format!("light in rooms: without our rays ({why})"),
    }
}
/// Says it, once it is settled.
pub(crate) fn say(runs: bool) {
    // (Our rays with a light of our own, as they were before the title's program lit what they meet.)
    if !runs && crate::swrt::wanted() && crate::swrt::on() {
        tracing::info!("light in rooms: by our rays with light of our own (LARP_SWRT without LARP_SWRT_LIGHT=title)");
        return;
    }
    let value = std::env::var("LARP_LIGHT_RAYS").ok();
    let not = if on() && !runs { crate::swrt::why_not() } else { None };
    tracing::info!("{}", line(value.as_deref(), on(), runs, not));
    let other: Vec<String> = SET.iter().filter_map(|&(name, own)| var(name).filter(|v| v.trim() != own).map(|v| format!("{name}={}", v.trim()))).collect();
    if on() && !other.is_empty() {
        tracing::info!(switches = other.join(" "), "light in rooms: of the switches LARP_LIGHT_RAYS turns on, these are set otherwise");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_switch_set_by_itself_has_the_last_word() {
        let own = |v: &str| Some(v.to_owned());
        for (name, is) in SET {
            assert_eq!(value(name, None, true).as_deref(), Some(is));
            assert_eq!(value(name, own(" "), true).as_deref(), Some(is), "blank is not set");
            assert_eq!(value(name, own("0"), true).as_deref(), Some("0"));
            assert_eq!(value(name, None, false), None, "nothing without the set");
            assert_eq!(value(name, own("1"), false).as_deref(), Some("1"));
        }
        assert_eq!(value("LARP_RT_BOOKS_NEAR", None, true), None);
    }

    #[test]
    fn it_is_on_unless_it_is_left_out() {
        assert!(holds(None, DEFAULT) && holds(Some(""), DEFAULT) && !holds(Some("0"), DEFAULT) && !holds(Some(" off "), DEFAULT));
        // (Left out, no switch of it says anything: each is as it was before there was a set.)
        assert!(SET.iter().all(|s| value(s.0, None, holds(Some("0"), DEFAULT)).is_none()));
        assert!(holds(Some(" 1 "), false) && !holds(Some("0"), true) && !holds(Some("off"), true) && holds(None, true));
    }

    /// Each value, and the line that says so.
    #[test]
    fn the_log_says_which_light_runs_and_the_way_back() {
        let of = |v, runs, not| line(v, holds(v, DEFAULT), runs, not);
        assert_eq!(of(Some("1"), true, None), "light in rooms: by our rays and the title's own program (LARP_LIGHT_RAYS=1), with some 141 MB of card memory. LARP_LIGHT_RAYS=0 goes back to the light without them");
        assert_eq!(of(Some("0"), false, None), "light in rooms: without our rays (LARP_LIGHT_RAYS=0)");
        assert_eq!(line(None, false, false, None), "light in rooms: without our rays (LARP_LIGHT_RAYS is off by default)");
        assert_eq!(of(Some("1"), false, Some("ray tracing is in use")), "light in rooms: without our rays, though asked for (LARP_LIGHT_RAYS=1): ray tracing is in use");
        assert_eq!(line(None, true, true, None), "light in rooms: by our rays and the title's own program (LARP_LIGHT_RAYS is on by default), with some 141 MB of card memory. LARP_LIGHT_RAYS=0 goes back to the light without them");
        assert_eq!(of(None, true, None), line(None, true, true, None));
        assert!(of(Some("0"), true, None).contains("LARP_SWRT_LIGHT themselves"));
        assert!(of(Some("1"), false, None).contains("by a switch of their own"));
    }

    /// None of its switches is read past it.
    #[test]
    fn its_switches_are_read_here_alone() {
        fn sources(of: &std::path::Path, bad: &mut Vec<String>) {
            for path in std::fs::read_dir(of).expect("a folder").flatten().map(|e| e.path()) {
                if path.is_dir() {
                    sources(&path, bad);
                } else if path.extension().is_some_and(|e| e == "rs") && path.file_name().is_some_and(|n| n != "lightset.rs") {
                    let text = std::fs::read_to_string(&path).expect("a source");
                    bad.extend(SET.iter().filter(|s| text.contains(&format!("env::var(\"{}\")", s.0))).map(|s| format!("{}: {}", path.display(), s.0)));
                }
            }
        }
        let mut bad = Vec::new();
        sources(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut bad);
        assert!(bad.is_empty(), "{bad:?}");
    }
}
