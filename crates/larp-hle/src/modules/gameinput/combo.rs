//! Two or three of a pad's buttons that, held together, do what F9 does: they step the
//! performance panel (`larp_gpu::overlay::perf`). The player chooses them in
//! the settings menu; until then they are LB, RB and Menu (L1, R1 and Options on a PlayStation pad),
//! beside LB, RB and View, which open the settings menu as View and Menu do.

use std::sync::atomic::{AtomicU32, Ordering};

use super::{
    A, B, DOWN, LEFT, LEFT_SHOULDER, LEFT_STICK, MENU, PADS, PadState, RIGHT, RIGHT_SHOULDER, RIGHT_STICK, UP, VIEW, X, Y,
};

/// The key of the menu's own file that keeps them.
pub(crate) const KEY: &str = "perf_pad";

/// The buttons by the names they are kept and shown with, and those on a PlayStation pad.
const NAMES: [(u32, &str, &str); 14] = [
    (LEFT_SHOULDER, "LB", "L1"),
    (RIGHT_SHOULDER, "RB", "R1"),
    (LEFT_STICK, "LS", "L3"),
    (RIGHT_STICK, "RS", "R3"),
    (VIEW, "View", "Create"),
    (MENU, "Menu", "Options"),
    (A, "A", "Cross"),
    (B, "B", "Circle"),
    (X, "X", "Square"),
    (Y, "Y", "Triangle"),
    (UP, "Up", "Up"),
    (DOWN, "Down", "Down"),
    (LEFT, "Left", "Left"),
    (RIGHT, "Right", "Right"),
];

/// The buttons where the player chose no others.
pub(crate) const DEFAULT: u32 = LEFT_SHOULDER | RIGHT_SHOULDER | MENU;
/// The settings menu's (`super::menu_poll_state`).
pub(super) const OF_MENU: [u32; 2] = [VIEW | MENU, LEFT_SHOULDER | RIGHT_SHOULDER | VIEW];

/// Whether `buttons` hold those of the settings menu.
pub(super) fn opens_menu(buttons: u32) -> bool {
    OF_MENU.iter().any(|all| buttons & all == *all)
}

static CHOSEN: AtomicU32 = AtomicU32::new(DEFAULT);

/// The buttons in use now.
pub(crate) fn chosen() -> u32 {
    CHOSEN.load(Ordering::Relaxed)
}

/// Takes `buttons`; the default where they cannot be chosen (0: a reset).
pub(crate) fn choose(buttons: u32) {
    CHOSEN.store(if allowed(buttons) { buttons } else { DEFAULT }, Ordering::Relaxed);
}

/// The most that can be chosen.
pub(crate) const MOST: usize = 3;

/// Whether `buttons` can be chosen: two or three, and not those of the settings menu, more
/// beside them, or a part of them: on the way to all of those the panel would change first.
pub(crate) fn allowed(buttons: u32) -> bool {
    let known = NAMES.iter().fold(0, |all, (bit, ..)| all | bit);
    (2..=MOST as u32).contains(&buttons.count_ones()) && buttons & !known == 0 && !opens_menu(buttons)
        && !OF_MENU.iter().any(|all| all & buttons == buttons)
}

/// `buttons` as kept: `LB + RB`.
pub(crate) fn text(buttons: u32) -> String {
    NAMES.iter().filter(|(bit, ..)| buttons & bit != 0).map(|(_, name, _)| *name).collect::<Vec<_>>().join(" + ")
}

/// The names of `buttons` as shown: a PlayStation pad's where one is there.
pub(crate) fn names(buttons: u32) -> Vec<&'static str> {
    names_on(super::playstation_pad_present(), buttons)
}

fn names_on(playstation: bool, buttons: u32) -> Vec<&'static str> {
    NAMES.iter().filter(|(bit, ..)| buttons & bit != 0).map(|&(_, xbox, ps)| if playstation { ps } else { xbox }).collect()
}

/// [`names`] in one text: `LB + RB`.
pub(crate) fn shown(buttons: u32) -> String {
    names(buttons).join(" + ")
}

/// The buttons of a kept text; 0 where it does not name some that can be chosen.
pub(crate) fn parse(text: &str) -> u32 {
    let mut all = 0;
    for part in text.split('+') {
        let Some((bit, ..)) = NAMES.iter().find(|(_, name, _)| name.eq_ignore_ascii_case(part.trim())) else { return 0 };
        all |= bit;
    }
    if allowed(all) { all } else { 0 }
}

/// The pads whose chosen buttons were held together and are not all let go yet.
#[derive(Default)]
pub(super) struct Held([bool; PADS]);

impl Held {
    /// A poll of the pads: whether `chosen` went down together on one. From then until all are let
    /// go the title does not get them. Held already while the menu has the input (`blocked`), they do nothing.
    pub(super) fn step(&mut self, pads: &mut [Option<PadState>; PADS], chosen: u32, blocked: bool) -> bool {
        let mut pressed = false;
        for (held, pad) in self.0.iter_mut().zip(pads) {
            let down = pad.as_ref().map_or(0, |p| p.buttons & chosen);
            if down == 0 {
                *held = false;
            } else if down == chosen && !*held {
                *held = true;
                pressed |= !blocked;
            }
            if *held && let Some(pad) = pad {
                pad.buttons &= !chosen;
            }
        }
        pressed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pads(buttons: u32) -> [Option<PadState>; PADS] {
        let mut pads: [Option<PadState>; PADS] = Default::default();
        pads[0] = Some(PadState { buttons, ..Default::default() });
        pads
    }

    fn left(pads: &[Option<PadState>; PADS]) -> u32 {
        pads[0].as_ref().unwrap().buttons
    }

    #[test]
    fn with_none_the_title_gets_every_button() {
        let mut held = Held::default();
        for buttons in [0, LEFT_SHOULDER | RIGHT_SHOULDER, VIEW | MENU, u32::MAX] {
            let mut p = pads(buttons);
            assert!(!held.step(&mut p, 0, false));
            assert_eq!(left(&p), buttons);
        }
    }

    #[test]
    fn the_two_together_are_one_press_and_kept_from_the_title_until_let_go() {
        let both = LEFT_SHOULDER | RIGHT_SHOULDER;
        let mut held = Held::default();
        // One alone is the title's.
        let mut p = pads(LEFT_SHOULDER | A);
        assert!(!held.step(&mut p, both, false));
        assert_eq!(left(&p), LEFT_SHOULDER | A);
        // The second makes the press, once.
        for first in [true, false, false] {
            let mut p = pads(both | A);
            assert_eq!(held.step(&mut p, both, false), first);
            assert_eq!(left(&p), A);
        }
        // One let go: the other is no new press for the title, nor the pair pressed anew one here.
        let mut p = pads(RIGHT_SHOULDER);
        assert!(!held.step(&mut p, both, false));
        assert_eq!(left(&p), 0);
        assert!(!held.step(&mut pads(both), both, false));
        // Both let go: it starts over.
        assert!(!held.step(&mut pads(0), both, false));
        assert!(held.step(&mut pads(both), both, false));
    }

    #[test]
    fn three_are_a_press_only_with_the_third() {
        let all = X | Y | RIGHT_SHOULDER;
        let mut held = Held::default();
        for (buttons, press, title) in [(X, false, X), (X | Y, false, X | Y), (all, true, 0), (X, false, 0), (0, false, 0), (X, false, X)] {
            let mut p = pads(buttons);
            assert_eq!(held.step(&mut p, all, false), press);
            assert_eq!(left(&p), title);
        }
    }

    #[test]
    fn held_as_the_menu_closes_they_do_nothing() {
        let both = LEFT_SHOULDER | X;
        let mut held = Held::default();
        assert!(!held.step(&mut pads(both), both, true));
        assert!(!held.step(&mut pads(both), both, false));
        held.step(&mut pads(0), both, false);
        assert!(held.step(&mut pads(both), both, false));
    }

    #[test]
    fn two_buttons_on_two_pads_are_not_together() {
        let mut p = pads(LEFT_SHOULDER);
        p[1] = Some(PadState { buttons: RIGHT_SHOULDER, ..Default::default() });
        assert!(!Held::default().step(&mut p, LEFT_SHOULDER | RIGHT_SHOULDER, false));
    }

    #[test]
    fn a_pair_is_kept_by_its_names_and_the_menus_own_is_refused() {
        for (i, (a, ..)) in NAMES.iter().enumerate() {
            for (b, ..) in &NAMES[i + 1..] {
                let both = a | b;
                assert_eq!(parse(&text(both)), if OF_MENU.iter().any(|all| all & both == both) { 0 } else { both });
            }
        }
        assert_eq!(text(RIGHT_SHOULDER | LEFT_SHOULDER), "LB + RB");
        assert_eq!(parse(" x+lb "), LEFT_SHOULDER | X);
        assert_eq!(parse("X + Y + RB"), X | Y | RIGHT_SHOULDER);
        assert_eq!(names_on(true, A | Y | RIGHT_SHOULDER), ["R1", "Cross", "Triangle"]);
        assert_eq!(names_on(false, A | Y | RIGHT_SHOULDER), ["RB", "A", "Y"]);
        for wrong in ["", "LB", "LB + LB", "LB + RB + A + B", "LB + Q", "LB + RB", "LB + View", "RB + View", "LB + RB + View", "View + Menu", "View + Menu + A"] {
            assert_eq!(parse(wrong), 0, "{wrong}");
        }
    }
}
