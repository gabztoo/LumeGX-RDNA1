//! What a connected controller is doing right now, for the diagram to show it.
//!
//! An Xbox controller is asked through XInput. A DualSense is not listed there, so its own reports
//! are read, as larp reads them (`gameinput/playstation.rs`): only while the page is on screen,
//! and shared, so that the game and Steam keep theirs.
use super::gear;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// A connected controller as it is held right now, its buttons in the order of `X`.
#[derive(Default, Clone, Copy)]
pub struct Live {
    pub down: [bool; 16],
    pub sticks: [[f32; 2]; 2],
}

#[link(name = "xinput")]
unsafe extern "system" {
    fn XInputGetState(id: u32, state: *mut [u32; 4]) -> u32;
}
/// The first controller of XInput.
pub fn xbox() -> Option<Live> {
    let mut w = [0u32; 4];
    (0..4).find(|&i| unsafe { XInputGetState(i, &mut w) } == 0)?;
    Some(decode_xbox(w))
}
fn decode_xbox(w: [u32; 4]) -> Live {
    const BITS: [u32; 14] = [0x10, 0x20, 0x1000, 0x2000, 0x4000, 0x8000, 1, 2, 4, 8, 0x100, 0x200, 0x40, 0x80];
    let mut down = [false; 16];
    for (on, bit) in down.iter_mut().zip(BITS) {
        *on = w[1] & bit != 0;
    }
    down[14] = (w[1] >> 16) & 255 > 40;
    down[15] = w[1] >> 24 > 40;
    let axis = |v: u32| v as u16 as i16 as f32 / 32768.;
    Live { down, sticks: [w[2], w[3]].map(|v| [axis(v), axis(v >> 16)]) }
}
/// One report of a DualSense; none for a report of another kind. Over Bluetooth the full one is
/// 0x31, a byte further in, and 0x01 a short one with its buttons before the triggers.
fn decode_sense(report: &[u8], bluetooth: bool) -> Option<Live> {
    let (sticks, triggers, buttons) = match (*report.first()?, bluetooth) {
        (0x01, false) => (1, 5, 8),
        (0x31, true) => (2, 6, 9),
        (0x01, true) => (1, 8, 5),
        _ => return None,
    };
    let (s, t, b) = (report.get(sticks..sticks + 4)?, report.get(triggers..triggers + 2)?, report.get(buttons..buttons + 2)?);
    // The D-pad is a direction, clockwise from up; 8 is none.
    let hat = b[0] & 15;
    let down = [
        b[1] & 0x20 != 0, b[1] & 0x10 != 0,
        b[0] & 0x20 != 0, b[0] & 0x40 != 0, b[0] & 0x10 != 0, b[0] & 0x80 != 0,
        matches!(hat, 7 | 0 | 1), matches!(hat, 3..=5), matches!(hat, 5..=7), matches!(hat, 1..=3),
        b[1] & 1 != 0, b[1] & 2 != 0, b[1] & 0x40 != 0, b[1] & 0x80 != 0,
        t[0] > 40, t[1] > 40,
    ];
    let axis = |v: u8| (f32::from(v) - 127.5) / 127.5;
    Some(Live { down, sticks: [[axis(s[0]), -axis(s[1])], [axis(s[2]), -axis(s[3])]] })
}

struct Reading {
    live: Live,
    /// When the page last asked: the reading ends soon after it stops.
    asked: Instant,
    over: bool,
}
/// A DualSense being read, on a thread of its own: a read waits for the controller's next report.
pub struct Sense {
    path: String,
    now: Arc<Mutex<Reading>>,
}
impl Sense {
    pub fn open(path: &str) -> Self {
        let now = Arc::new(Mutex::new(Reading { live: Live::default(), asked: Instant::now(), over: false }));
        let (shared, at) = (now.clone(), path.to_owned());
        std::thread::spawn(move || {
            gear::read_reports(&at, |report, bluetooth| {
                let Ok(mut r) = shared.lock() else { return false };
                if let Some(live) = decode_sense(report, bluetooth) {
                    r.live = live;
                }
                r.asked.elapsed() < Duration::from_secs(2)
            });
            if let Ok(mut r) = shared.lock() {
                r.over = true;
            }
        });
        Self { path: path.to_owned(), now }
    }
    /// How it is held; none once the reading ended.
    pub fn live(&self) -> Option<Live> {
        let mut r = self.now.lock().ok()?;
        r.asked = Instant::now();
        (!r.over).then_some(r.live)
    }
    pub fn is_of(&self, path: &str) -> bool {
        self.path == path
    }
}

#[cfg(test)]
mod tests {
    use super::super::{PS, X};
    use super::*;
    fn names(live: &Live, of: [&'static str; 17]) -> Vec<&'static str> {
        (0..16).filter(|&i| live.down[i]).map(|i| of[i]).collect()
    }
    #[test]
    fn a_controller_state_is_read_as_the_diagram_lists_it() {
        let live = decode_xbox([1, 0x1000 | 0x40 | 200 << 16, 0x8000_7fff, 0]);
        assert_eq!(names(&live, X), ["A", "LS", "LT"]);
        assert!(live.sticks[0][0] > 0.99 && live.sticks[0][1] == -1.);
    }
    /// The same hold over USB, over Bluetooth, and in Bluetooth's short report.
    #[test]
    fn a_dualsense_report_is_read_as_the_diagram_lists_it() {
        // Left stick right and up; Cross with the D-pad up and right; R1, Options; R2 pulled.
        let (sticks, triggers, buttons) = ([255, 0, 128, 128], [0, 200], [0x20 | 1, 0x02 | 0x20, 0]);
        let report = |id: u8, places: [usize; 3], long: usize| {
            let mut r = vec![0u8; long];
            r[0] = id;
            r[places[0]..places[0] + 4].copy_from_slice(&sticks);
            r[places[1]..places[1] + 2].copy_from_slice(&triggers);
            r[places[2]..places[2] + 3].copy_from_slice(&buttons);
            r
        };
        for (r, bluetooth) in [(report(1, [1, 5, 8], 64), false), (report(0x31, [2, 6, 9], 78), true), (report(1, [1, 8, 5], 78), true)] {
            let live = decode_sense(&r, bluetooth).unwrap();
            assert_eq!(names(&live, PS), ["Options", "× Cross", "↑", "→", "R1", "R2"]);
            assert_eq!(live.sticks[0], [1., 1.]);
            assert!(live.sticks[1].iter().all(|v| v.abs() < 0.01));
        }
        // At rest nothing is held: 8 is no direction.
        let mut rest = report(1, [1, 5, 8], 64);
        rest[5..10].copy_from_slice(&[0, 0, 0, 8, 0]);
        assert!(names(&decode_sense(&rest, false).unwrap(), PS).is_empty());
        assert!(decode_sense(&[0x31; 78], false).is_none() && decode_sense(&[1, 2], false).is_none() && decode_sense(&[], true).is_none());
    }
}
