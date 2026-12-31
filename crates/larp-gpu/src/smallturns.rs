//! While a weapon is aimed small turns go with the hand ("Match small turns while aiming" in the `F10` menu, off by default;
//! to try).
//!
//! Camera reprojection ([`crate::latecam`]) turns MVFG's pictures on when they are made, and that is some hundred
//! milliseconds before they are seen. For aiming that is much, and there the turns are small, be they slow or quick: a
//! picture has nearly all that is needed for them. So as each of MVFG's pictures goes to the screen it is turned on once
//! more, and each one between them, by what the mouse did since, in the one draw [`crate::betweens`] has for that: small turns whole, and of larger
//! ones less and less ([`share`]), as a picture ends at its edges. A large turn so starts with the hand, slower, and then
//! goes as it does without this; it never stands and never goes back.
//!
//! Only while aiming ([`aims`]): looking around at 14 frames a second, turns were 7 to 10 degrees by the time they were seen.
//! Nearly all of them began with the hand, dragged and caught up, and that felt wrong. What the camera goes round, the
//! player, stands. It needs the queue the turning rate needs.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Asked for (`small_turns` in the settings).
static ASKED: AtomicBool = AtomicBool::new(false);

/// Turns it on or off, also while the title runs.
pub fn ask(on: bool) {
    if ASKED.swap(on, Relaxed) != on {
        tracing::info!("small turns go with the hand: {}", if on { "on" } else { "off" });
    }
}

/// The player aims a weapon, and since when (or since when not), microseconds.
static AIMS: Mutex<(bool, u64)> = Mutex::new((false, 0));
/// It comes and goes over so long, microseconds.
const COMES: f64 = 150_000.0;

/// Whether the player aims a weapon now: as often as the pad is read.
pub fn aims(aims: bool) {
    let mut now = AIMS.lock().unwrap_or_else(|e| e.into_inner());
    if now.0 != aims {
        *now = (aims, crate::inputage::now());
    }
}

/// How far the pictures go with the hand now, 0 to 1.
pub(crate) fn part() -> f64 {
    if !wanted() {
        return 0.0;
    }
    let (aims, since) = *AIMS.lock().unwrap_or_else(|e| e.into_inner());
    part_of(aims, crate::inputage::now().saturating_sub(since) as f64)
}

fn part_of(aims: bool, gone: f64) -> f64 {
    let x = (gone / COMES).clamp(0.0, 1.0);
    let x = x * x * (3.0 - 2.0 * x);
    if aims { x } else { 1.0 - x }
}

/// Whether it does something: asked for, with the pictures turned on with the mouse and a queue for them.
pub(crate) fn wanted() -> bool {
    ASKED.load(Relaxed) && crate::latecam::wanted() && crate::presentqueue::own().is_some()
}

/// Whether it is asked for at all.
pub fn asked() -> bool {
    ASKED.load(Relaxed)
}

/// Degrees up to which a picture is turned on by all there is, over how many more it gets hard, and the most: where what it
/// lacks at its edges and beside the player comes from the frames kept ([`crate::seen`]), and where it is drawn out. (There
/// at 6 what stood behind the player was seen twice.)
const FILLED: [f64; 3] = [4.0, 1.2, 8.0];
const DRAWN_OUT: [f64; 3] = [2.5, 0.6, 4.5];

/// The part of a turn of `far` radians that a picture is turned on by.
pub(crate) fn share(far: f64) -> f64 {
    share_of(far, if crate::seen::fills() { FILLED } else { DRAWN_OUT })
}

fn share_of(far: f64, limits: [f64; 3]) -> f64 {
    let [whole, more, most] = limits.map(f64::to_radians);
    if far <= whole {
        return 1.0;
    }
    (whole + more * (1.0 + (far - whole) / more).ln()).min(most) / far
}

/// Since the last line in the log: pictures turned on, those by all there was, and the degrees there were and were turned.
static SUMS: Mutex<[f64; 4]> = Mutex::new([0.0; 4]);
/// For the panel: by how much, and of how much, degrees; and when.
static NOW: Mutex<Option<(u64, [f64; 2])>> = Mutex::new(None);

/// A picture was turned on by `by` of `far` radians.
pub(crate) fn turned(by: f64, far: f64) {
    let [by, far] = [by, far].map(f64::to_degrees);
    let now = crate::inputage::now();
    let mut last = NOW.lock().unwrap_or_else(|e| e.into_inner());
    // (The most of a moment: a number that goes with each picture cannot be read.)
    let kept = last.filter(|(at, was)| now.saturating_sub(*at) < 700_000 && was[1] > far);
    if kept.is_none() {
        *last = Some((now, [by, far]));
    }
    drop(last);
    if far < 0.02 {
        return;
    }
    let mut sums = SUMS.lock().unwrap_or_else(|e| e.into_inner());
    for (sum, of) in sums.iter_mut().zip([1.0, f64::from(u8::from(by > 0.98 * far)), far, by]) {
        *sum += of;
    }
}

/// By how much and of how much the pictures were turned on in the last moment, degrees.
pub(crate) fn lately() -> Option<[f64; 2]> {
    asked().then(|| {
        let last = *NOW.lock().unwrap_or_else(|e| e.into_inner());
        last.filter(|(at, _)| crate::inputage::now().saturating_sub(*at) < 1_000_000).map_or([0.0; 2], |l| l.1)
    })
}

/// For the log, with [`crate::latecam`]'s line.
pub(crate) fn say() {
    let [n, whole, far, by] = std::mem::take(&mut *SUMS.lock().unwrap_or_else(|e| e.into_inner()));
    if n > 0.0 {
        tracing::info!(
            "small turns: {n:.0} pictures turned on as they were shown while aiming, {:.0}% of them by all the mouse had done; {:.2} degrees of {:.2} in the mean",
            100.0 * whole / n,
            by / n,
            far / n
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_comes_and_goes_softly() {
        assert_eq!([0.0, COMES, 9e9].map(|t| part_of(true, t)), [0.0, 1.0, 1.0]);
        assert_eq!([0.0, COMES, 9e9].map(|t| part_of(false, t)), [1.0, 0.0, 0.0]);
        assert_eq!(part_of(true, 0.5 * COMES), 0.5);
    }

    #[test]
    fn small_turns_are_whole_and_large_ones_neither_stand_nor_go_back() {
        for limits in [FILLED, DRAWN_OUT] {
            let by = |far: f64| share_of(far.to_radians(), limits) * far;
            for part in [0.01, 0.5, 1.0] {
                assert_eq!(by(part * limits[0]), part * limits[0]);
            }
            let mut last = 0.0;
            for k in 1..400 {
                let now = by(f64::from(k) * 0.1);
                assert!(now >= last - 1e-9 && now - last <= 0.1 + 1e-9 && now <= limits[2] + 1e-9, "{k}: {last} {now}");
                // (Up to some fifteen degrees it still goes on.)
                assert!(k > 150 || now > last + 0.001, "{k}");
                last = now;
            }
        }
    }
}
