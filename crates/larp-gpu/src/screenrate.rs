//! What the player sees of the frame rate: the pictures shown a second, and whether the screen
//! can show them.
//!
//! The frame-rate cap is of the frames the title makes; generated pictures come on top. Players
//! took the cap for the limit of what is shown, where it was a cap of 30 with 2x, or a screen of
//! 60 Hz that held the presents. So the log has the screen's refresh rate, tearing, cap and
//! generator in one line, at the start and when one of them changes, and says once when the
//! presents wait for the screen ([`window`]).
//!
//! Nothing here runs at a present: the screen is asked on a thread of its own, the counts are
//! read once a second, and the presents' waits come from the pacing line's figures, every 5 s.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::Duration;

/// How often the screen is asked.
const LOOK: Duration = Duration::from_secs(5);

/// Present calls of this many milliseconds, on average, wait for something (0.3 is usual).
const WAITS_MS: f64 = 1.5;

/// The refresh rate of the screen the window is on (0: not known).
static HZ: AtomicU32 = AtomicU32::new(0);

/// How tearing stands, for the log.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Tearing {
    Allowed,
    /// "Allow tearing" is off, and the screen is not one that has it without.
    Off,
    /// "Allow tearing" is on, but this system or this picture's size does not let it.
    NotHere,
}

impl Tearing {
    pub(crate) fn of(presents: bool, asked: bool) -> Tearing {
        match (presents, asked) {
            (true, _) => Tearing::Allowed,
            (false, false) => Tearing::Off,
            (false, true) => Tearing::NotHere,
        }
    }

    fn words(self) -> &'static str {
        match self {
            Tearing::Allowed => "allowed",
            Tearing::Off => "not allowed (Allow tearing is off)",
            Tearing::NotHere => "not allowed (Allow tearing is on, but the system or the picture's size does not let it)",
        }
    }

    fn way_out(self) -> &'static str {
        match self {
            Tearing::Off => {
                "turn on Allow tearing (F10, from the next start; LARP_TEARING=1). If it stays, V-Sync is forced in \
                 the graphics driver"
            }
            Tearing::Allowed => {
                "Allow tearing is in use already, so look for V-Sync or a frame limit forced in the graphics driver or \
                 by another program"
            }
            Tearing::NotHere => {
                "Allow tearing is on but cannot be used here; a picture no larger than the screen may let it, else a \
                 lower factor or cap"
            }
        }
    }
}

/// The pictures shown for the title's frames, by what is asked for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Pictures {
    /// So many tenths of a picture to each frame, its own among them (10: none generated).
    Tenths(u32),
    /// As many as it takes to so many a second.
    Target(u32),
}

impl Pictures {
    /// Whole pictures to each frame, its own among them.
    pub(crate) fn each(each: u32) -> Pictures {
        Pictures::Tenths(each * 10)
    }

    fn generates(self) -> bool {
        !matches!(self, Pictures::Tenths(0..=10))
    }

    /// So many a second at a cap of `cap` frames.
    fn at(self, cap: u32) -> u32 {
        match self {
            Pictures::Tenths(n) => cap * n / 10,
            Pictures::Target(n) => cap.max(n),
        }
    }
}

impl std::fmt::Display for Pictures {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Pictures::Tenths(n) if n % 10 == 0 => write!(f, "{}x", n / 10),
            Pictures::Tenths(n) => write!(f, "{}.{}x", n / 10, n % 10),
            Pictures::Target(n) => write!(f, "auto {n}"),
        }
    }
}

/// What the line of the screen is made from.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Setup {
    hz: u32,
    tearing: Tearing,
    cap: u32,
    generator: &'static str,
    pictures: Pictures,
}

impl Setup {
    fn line(&self) -> String {
        let hz = if self.hz == 0 { "refresh rate not known".to_owned() } else { format!("{} Hz", self.hz) };
        let generation = if self.pictures.generates() { format!("{} {}", self.generator, self.pictures) } else { "off".to_owned() };
        let cap = match self.cap {
            0 => "not told yet".to_owned(),
            1000.. => "none".to_owned(),
            cap if self.pictures.generates() => format!("{cap} frames made, so up to {} shown", self.pictures.at(cap)),
            cap => cap.to_string(),
        };
        format!(
            "screen: {hz}; V-Sync not asked for by LumeGX (one forced in the graphics driver is not seen from here); \
             tearing {}; frame generation {generation}; cap {cap}",
            self.tearing.words()
        )
    }
}

fn tearing() -> Tearing {
    Tearing::of(crate::tearing::presents(), crate::tearing::asked())
}

fn setup() -> Setup {
    let (generator, pictures) = crate::xefg::asked_for().map_or_else(crate::dlssfg::asked_for, |each| ("XeSS", Pictures::each(each)));
    Setup { hz: HZ.load(Relaxed), tearing: tearing(), cap: crate::frame::cap(), generator, pictures }
}

/// The refresh rate of the screen the window is on, 0: not known.
pub(crate) fn hz() -> u32 {
    HZ.load(Relaxed)
}

/// The refresh rate Windows gives for a screen; 0 and 1 stand for the hardware's own.
fn known(hz: u32) -> u32 {
    if hz > 1 { hz } else { 0 }
}

/// A swap chain was made: from the first one on the screen is looked at.
pub(crate) fn start() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = std::thread::Builder::new().name("larp-screen".into()).spawn(|| {
            larp_core::stack::commit();
            let mut said = None;
            loop {
                // (Minimised or gone: as it was.)
                if let Some(hz) = crate::host::shown_refresh() {
                    HZ.store(known(hz), Relaxed);
                    let now = setup();
                    if said.as_ref() != Some(&now) {
                        tracing::info!("{}", now.line());
                        said = Some(now);
                    }
                }
                std::thread::sleep(LOOK);
            }
        });
    });
}

/// Whether the screen of `hz` holds a rate of `shown` a second, with Present calls of `call_ms`.
fn holds(hz: u32, shown: f64, call_ms: f64) -> bool {
    let hz = f64::from(hz);
    hz > 0.0 && call_ms >= WAITS_MS && (0.9 * hz..=1.05 * hz).contains(&shown)
}

/// What was held in the windows before, and what was said of it.
#[derive(Default)]
struct Held {
    windows: u32,
    said: Option<(u32, Tearing)>,
}

impl Held {
    /// The line for a window of 5 s: in the second one held on end, once for a screen and its tearing.
    fn window(&mut self, hz: u32, tearing: Tearing, shown: f64, call_ms: f64) -> Option<String> {
        self.windows = if holds(hz, shown, call_ms) { self.windows + 1 } else { 0 };
        if self.windows < 2 || self.said == Some((hz, tearing)) {
            return None;
        }
        self.said = Some((hz, tearing));
        Some(format!(
            "frame generation: the screen holds the frame rate: {shown:.0} pictures shown a second at {hz} Hz, each Present \
             call waits {call_ms:.1} ms, and the game's own frames wait with them. Way out: {} (said once)",
            tearing.way_out()
        ))
    }
}

/// The screen's rate where it can be what holds the presents, else 0: a cap of 30 with 2x makes 60
/// by itself, and there tearing would gain nothing.
fn screen_to_blame(hz: u32, cap: u32, pictures: Pictures) -> u32 {
    too_many(hz, cap, pictures).map_or(0, |_| hz)
}

/// The pacing line's figures of its last 5 s ([`crate::dlssfg`]).
pub(crate) fn window(shown: f64, call_ms: f64) {
    static HELD: Mutex<Held> = Mutex::new(Held { windows: 0, said: None });
    let now = setup();
    let hz = screen_to_blame(now.hz, now.cap, now.pictures);
    let line = HELD.lock().unwrap_or_else(|e| e.into_inner()).window(hz, now.tearing, shown, call_ms);
    if let Some(line) = line {
        tracing::info!("{line}");
    }
}

/// The pictures a second that `pictures` make at the cap, where a screen of `hz` cannot
/// show that many. (Windows says 59 of a screen of 59.94 Hz.)
fn too_many(hz: u32, cap: u32, pictures: Pictures) -> Option<u32> {
    let asked = pictures.at(cap);
    (hz > 0 && (1..1000).contains(&cap) && pictures.generates() && asked * 100 > hz * 105).then_some(asked)
}

/// For the settings menu: that the screen cannot show what `pictures` make at the
/// cap; empty where it can, or where the screen is not known.
pub(crate) fn note(pictures: Pictures) -> String {
    let (hz, cap) = (HZ.load(Relaxed), crate::frame::cap());
    let Some(asked) = too_many(hz, cap, pictures) else { return String::new() };
    let mut said = larp_core::i18n::format("status.fg_screen", &[&hz, &asked, &cap, &pictures]);
    if tearing() == Tearing::Off {
        said.push(' ');
        said.push_str(&larp_core::i18n::format("status.fg_screen_tearing", &[&larp_core::i18n::text("look.start.tearing.label")]));
    }
    said
}

/// The rate for the window's caption: the title's frames, and in brackets the pictures shown.
pub(crate) fn caption(fps: f64, shown: Option<f64>) -> String {
    match shown {
        Some(shown) => format!("{fps:.0} fps ({shown:.0} shown)"),
        None => format!("{fps:.0} fps"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_caption_has_the_shown_rate_with_frame_generation_only() {
        assert_eq!(caption(60.2, Some(119.8)), "60 fps (120 shown)");
        assert_eq!(caption(60.2, None), "60 fps");
    }

    #[test]
    fn the_line_says_what_is_made_and_shown() {
        let mut s = Setup { hz: 60, tearing: Tearing::Off, cap: 30, generator: "FSR", pictures: Pictures::each(2) };
        let line = s.line();
        assert!(line.contains("60 Hz") && line.contains("FSR 2x") && line.contains("30 frames made, so up to 60 shown"), "{line}");
        assert!(line.contains("Allow tearing is off"));
        (s.hz, s.pictures, s.cap) = (0, Pictures::each(1), 60);
        let line = s.line();
        assert!(line.contains("not known") && line.contains("frame generation off") && line.ends_with("cap 60"), "{line}");
        assert_eq!([0, 1, 59, 144].map(known), [0, 0, 59, 144]);
    }

    #[test]
    fn a_held_rate_is_said_once_and_names_the_way_out() {
        let mut held = Held::default();
        assert_eq!(held.window(60, Tearing::Off, 60.0, 6.0), None, "one window may be a loading screen");
        let line = held.window(60, Tearing::Off, 59.9, 6.0).expect("held");
        assert!(line.contains("Allow tearing"), "{line}");
        assert!((0..20).all(|_| held.window(60, Tearing::Off, 60.0, 6.0).is_none()));
        // With tearing the same line would send the player in a circle.
        assert_eq!(held.window(60, Tearing::Allowed, 20.0, 6.0), None);
        assert_eq!(held.window(60, Tearing::Allowed, 60.0, 6.0), None);
        assert!(held.window(60, Tearing::Allowed, 60.0, 6.0).expect("another state").contains("in use already"));
    }

    #[test]
    fn only_long_calls_at_the_screens_rate_are_held_by_it() {
        assert!(holds(60, 60.0, 1.8) && holds(59, 60.0, 13.7) && holds(144, 142.0, 2.0));
        // Usual calls; the card is the limit; more than the screen; the screen not known.
        assert!(!holds(60, 60.0, 0.3) && !holds(144, 90.0, 3.0) && !holds(60, 90.0, 3.0) && !holds(0, 60.0, 9.0));
    }

    #[test]
    fn a_rate_the_cap_makes_is_not_the_screens_doing() {
        let said = |cap, each| {
            let each = Pictures::each(each);
            let mut held = Held::default();
            (0..5).filter_map(|_| held.window(screen_to_blame(60, cap, each), Tearing::Off, 60.0, 6.0)).count()
        };
        assert_eq!((said(30, 2), said(60, 2), said(30, 4)), (0, 1, 1));
    }

    #[test]
    fn a_factor_the_screen_cannot_show_is_told() {
        let too_many = |hz, cap, each| super::too_many(hz, cap, Pictures::each(each));
        assert_eq!(too_many(60, 60, 2), Some(120));
        assert_eq!(too_many(144, 60, 4), Some(240));
        assert_eq!([too_many(59, 30, 2), too_many(119, 60, 2), too_many(240, 60, 4)], [None; 3]);
        // Not told yet, no cap, no generation.
        assert_eq!([too_many(60, 0, 2), too_many(60, 1000, 2), too_many(60, 60, 1), too_many(0, 60, 2)], [None; 4]);
    }

    /// MVFG's small steps and its targets count for what they make, not for the most pictures one frame can get.
    #[test]
    fn a_rate_counts_for_what_it_makes() {
        use Pictures::{Target, Tenths};
        assert_eq!([Tenths(12), Tenths(20), Target(30)].map(|p| p.to_string()), ["1.2x", "2x", "auto 30"]);
        assert_eq!(super::too_many(60, 30, Target(60)), None);
        assert_eq!(super::too_many(60, 60, Target(60)), None);
        assert_eq!(super::too_many(60, 50, Tenths(12)), None);
        assert_eq!((super::too_many(60, 60, Tenths(15)), super::too_many(50, 30, Target(60))), (Some(90), Some(60)));
        let line = Setup { hz: 60, tearing: Tearing::Off, cap: 30, generator: "MVFG", pictures: Target(60) }.line();
        assert!(line.contains("MVFG auto 60") && line.contains("30 frames made, so up to 60 shown"), "{line}");
    }

    #[test]
    fn tearing_as_it_stands() {
        assert_eq!(Tearing::of(true, false), Tearing::Allowed);
        assert_eq!([Tearing::of(false, false), Tearing::of(false, true)], [Tearing::Off, Tearing::NotHere]);
    }
}
