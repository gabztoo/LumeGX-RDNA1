//! With the title's own keys (`crate::nativekeys`): a pad's right stick held off its centre that
//! turns no camera, said in the log with what came before it and what ended it. The title gives
//! the stick to other cameras and moves of its own; only the log can tell those from a fault here.

use super::{PadState, RIGHT_STICK};

/// How far off its centre the stick is meant to turn the camera.
const OUT: f32 = 0.5;
/// Held so long without a turn it is said (µs).
const DEAD_US: u64 = 1_000_000;
/// A turn this lately is one now (µs).
const NOW_US: u64 = 150_000;
/// How often in a run.
const MOST: u32 = 30;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum News {
    /// The stick turns nothing; how long ago it was clicked last (µs).
    Dead { clicked: Option<u64> },
    /// It turns the camera again, after so long (µs) and with these buttons pressed meanwhile.
    Back { after: u64, buttons: u32 },
}

#[derive(Debug, Default)]
pub(super) struct StickWatch {
    clicked: Option<u64>,
    /// Since when the stick is held out without a turn.
    since: Option<u64>,
    /// Said; the buttons since then.
    said: Option<u32>,
    times: u32,
}

impl StickWatch {
    pub(super) const fn new() -> StickWatch {
        StickWatch { clicked: None, since: None, said: None, times: 0 }
    }

    /// A poll in play, with the pad as it is and when the title's camera last turned by a stick.
    pub(super) fn step(&mut self, pad: &PadState, turned: u64, now: u64) -> Option<News> {
        if pad.buttons & RIGHT_STICK != 0 {
            self.clicked = Some(now);
        }
        if let Some(buttons) = &mut self.said {
            *buttons |= pad.buttons;
        }
        let out = pad.right_x.hypot(pad.right_y) > OUT;
        if out && turned != 0 && now.saturating_sub(turned) < NOW_US {
            let since = self.since.take();
            return self.said.take().map(|buttons| News::Back { after: now - since.unwrap_or(now), buttons });
        }
        if !out {
            if self.said.is_none() {
                self.since = None;
            }
            return None;
        }
        let since = *self.since.get_or_insert(now);
        if self.said.is_some() || now - since < DEAD_US || self.times == MOST {
            return None;
        }
        self.times += 1;
        self.said = Some(0);
        Some(News::Dead { clicked: self.clicked.map(|at| now - at) })
    }

    /// A menu, the map, a wheel or a load: the stick has other work.
    pub(super) fn rest(&mut self) {
        (self.since, self.said) = (None, None);
    }
}

/// The names of pressed buttons.
pub(super) fn names(buttons: u32) -> String {
    const NAMES: [(u32, &str); 14] = [
        (super::A, "A"),
        (super::B, "B"),
        (super::X, "X"),
        (super::Y, "Y"),
        (super::UP, "up"),
        (super::DOWN, "down"),
        (super::LEFT, "left"),
        (super::RIGHT, "right"),
        (super::LEFT_SHOULDER, "LB"),
        (super::RIGHT_SHOULDER, "RB"),
        (super::LEFT_STICK, "left stick"),
        (super::RIGHT_STICK, "right stick"),
        (super::MENU, "Menu"),
        (super::VIEW, "View"),
    ];
    let names: Vec<_> = NAMES.iter().filter(|(bit, _)| buttons & bit != 0).map(|n| n.1).collect();
    if names.is_empty() { "none".to_owned() } else { names.join(", ") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pad(right_x: f32, buttons: u32) -> PadState {
        PadState { right_x, buttons, ..PadState::default() }
    }

    #[test]
    fn a_stick_that_turns_nothing_is_said_once_with_what_ended_it() {
        let mut w = StickWatch::default();
        let s = 1_000_000;
        assert_eq!(w.step(&pad(1.0, 0), s, s), None);
        assert_eq!(w.step(&pad(0.0, RIGHT_STICK), s, 2 * s), None);
        assert_eq!(w.step(&pad(1.0, 0), s, 3 * s), None);
        assert_eq!(w.step(&pad(1.0, 0), s, 4 * s), Some(News::Dead { clicked: Some(2 * s) }));
        assert_eq!(w.step(&pad(0.9, 0), s, 5 * s), None);
        // Let go, a jump, and the stick again.
        assert_eq!(w.step(&pad(0.0, super::super::X), s, 6 * s), None);
        assert_eq!(w.step(&pad(1.0, 0), 7 * s, 7 * s), Some(News::Back { after: 4 * s, buttons: super::super::X }));
        assert_eq!(w.step(&pad(1.0, 0), 8 * s, 8 * s), None);
    }

    #[test]
    fn a_stick_at_rest_or_in_a_menu_is_no_news() {
        let mut w = StickWatch::default();
        for t in 0..100 {
            assert_eq!(w.step(&pad(0.2, 0), 0, t * 100_000), None);
        }
        assert_eq!(w.step(&pad(1.0, 0), 0, 10_000_000), None);
        w.rest();
        assert_eq!(w.step(&pad(1.0, 0), 0, 11_500_000), None);
        assert_eq!(w.step(&pad(1.0, 0), 0, 12_500_000), Some(News::Dead { clicked: None }));
    }

    #[test]
    fn buttons_have_names() {
        assert_eq!(names(super::super::X | RIGHT_STICK), "X, right stick");
        assert_eq!(names(0), "none");
    }
}
