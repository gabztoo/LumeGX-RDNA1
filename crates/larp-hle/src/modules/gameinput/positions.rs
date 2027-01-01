//! A mouse that gives positions, not motion: every mouse over remote desktop, a tablet, a virtual
//! machine's. As in RDR2, the motion is a position less the last one, and no more: at the side of
//! its screen such a pointer stops, and the view with it.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};

/// The motion from the last position to `at`: none for the first.
fn step(last: &mut Option<(i32, i32)>, at: (i32, i32)) -> (i32, i32) {
    let from = last.replace(at).unwrap_or(at);
    (at.0 - from.0, at.1 - from.1)
}

/// A position as raw input gives it, 0 to 65535 across the screen, in pixels.
fn pixels(v: i32, size: i32) -> i32 {
    ((i64::from(v) * i64::from(size) + 32_767) / 65_535) as i32
}

/// The last position since the mouse was taken.
static LAST: Mutex<Option<(i32, i32)>> = Mutex::new(None);

/// A position came since the start.
static SEEN: AtomicBool = AtomicBool::new(false);

/// The mouse is taken or let go: the next position is no motion.
pub(super) fn forget() {
    *LAST.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// Whether this session is shown on another PC.
#[cfg(windows)]
pub(crate) fn remote() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};
    // SAFETY: a plain query.
    unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 }
}

/// The motion in a mouse's raw input; none for a click of one that gives positions.
#[cfg(windows)]
pub(super) fn motion(mouse: &windows_sys::Win32::UI::Input::RAWMOUSE) -> Option<(i32, i32)> {
    use windows_sys::Win32::UI::Input::{MOUSE_MOVE_ABSOLUTE, MOUSE_VIRTUAL_DESKTOP};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN};
    EVENTS.fetch_add(1, Relaxed);
    let at = (mouse.lLastX, mouse.lLastY);
    if mouse.usFlags & MOUSE_MOVE_ABSOLUTE == 0 {
        if at != (0, 0) && SEEN.load(Relaxed) {
            forget();
        }
        MOVED.fetch_add(at.0.unsigned_abs() + at.1.unsigned_abs(), Relaxed);
        return Some(at);
    }
    ABSOLUTE.fetch_add(1, Relaxed);
    // SAFETY: the button flags are plain data in either form of the union.
    let buttons = unsafe { mouse.Anonymous.Anonymous.usButtonFlags };
    if at == (0, 0) && buttons != 0 {
        return None;
    }
    if !SEEN.swap(true, Relaxed) {
        tracing::info!(remote_desktop = remote(), "mouse: it gives positions, not motion (remote desktop, a tablet): their differences turn the camera");
    }
    let of = if mouse.usFlags & MOUSE_VIRTUAL_DESKTOP != 0 { [SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN] } else { [SM_CXSCREEN, SM_CYSCREEN] };
    // SAFETY: plain queries.
    let [w, h] = of.map(|metric| unsafe { GetSystemMetrics(metric) }.max(1));
    let at = (pixels(at.0, w), pixels(at.1, h));
    *PLACE.lock().unwrap_or_else(PoisonError::into_inner) = (at, (w, h));
    let by = step(&mut LAST.lock().unwrap_or_else(PoisonError::into_inner), at);
    MOVED.fetch_add(by.0.unsigned_abs() + by.1.unsigned_abs(), Relaxed);
    Some(by)
}

// What came of the mouse, for the log.

static EVENTS: AtomicU32 = AtomicU32::new(0);
static ABSOLUTE: AtomicU32 = AtomicU32::new(0);
/// Motion read, and motion given to the camera, in counts over both axes.
static MOVED: AtomicU32 = AtomicU32::new(0);
static TURNED: AtomicU32 = AtomicU32::new(0);
/// The last position, and the screen's size: a pointer at the side gives nothing more.
static PLACE: Mutex<((i32, i32), (i32, i32))> = Mutex::new(((0, 0), (0, 0)));
/// How often the title asked for its camera's turn.
static LOOKS: AtomicU32 = AtomicU32::new(0);

/// The title asked for its camera's turn.
pub(crate) fn camera_asked() {
    LOOKS.fetch_add(1, Relaxed);
}

/// The camera was given the mouse's motion.
pub(crate) fn camera_turned(dx: f64, dy: f64) {
    // (Parts of a count too: whole ones are noted, and the rest waits for the next.)
    static REST: Mutex<f64> = Mutex::new(0.0);
    let mut rest = REST.lock().unwrap_or_else(PoisonError::into_inner);
    *rest += dx.abs() + dy.abs();
    TURNED.fetch_add(rest.floor() as u32, Relaxed);
    *rest = rest.fract();
}

/// Motion that came while no camera could take it: the weapon wheel or the key for the right stick
/// had it, the mouse was let go, or the title did not ask.
static DROPPED: AtomicU32 = AtomicU32::new(0);

pub(crate) fn camera_dropped(dx: i32, dy: i32) {
    DROPPED.fetch_add(dx.unsigned_abs() + dy.unsigned_abs(), Relaxed);
}

/// Whether a line is due: `every` after the last one, or after `on` began.
fn due(last: &AtomicU64, on: bool, now: u64, every: u64) -> bool {
    if !on || last.load(Relaxed) == 0 {
        last.store(if on { now.max(1) } else { 0 }, Relaxed);
        return false;
    }
    if now.saturating_sub(last.load(Relaxed)) < every {
        return false;
    }
    last.store(now.max(1), Relaxed);
    true
}

/// Every ten seconds with the player in the world, later every ten minutes: what came of the mouse, and whether the game
/// has it (`free`: why not).
pub(super) fn say(on: bool, free: Option<&str>) {
    use super::{mouse::Free, rawmouse};
    static LAST: AtomicU64 = AtomicU64::new(0);
    static SAID: AtomicU32 = AtomicU32::new(0);
    // (Five minutes of them tell what there is to tell; then one in ten minutes.)
    let (every, span) = if SAID.load(Relaxed) < 30 { (10_000_000, "ten seconds") } else { (600_000_000, "ten minutes") };
    if !due(&LAST, on, super::now(), every) {
        return;
    }
    SAID.fetch_add(1, Relaxed);
    crate::mousehook::say_evenness();
    let take = |n: &AtomicU32| n.swap(0, Relaxed);
    let [raw, moves, clicks] = [0, 1, 2].map(|n| take(&rawmouse::CAME[n]));
    let left: Vec<String> = (Free::ALL.iter().zip(&rawmouse::LEFT_OUT))
        .filter_map(|(why, n)| Some((why.why(), take(n))).filter(|(_, n)| *n != 0))
        .map(|(why, n)| format!("{n} as {why}"))
        .collect();
    let left = if left.is_empty() { "none".to_owned() } else { left.join(", ") };
    let [events, absolute, moved, turned, looks, dropped] = [&EVENTS, &ABSOLUTE, &MOVED, &TURNED, &LOOKS, &DROPPED].map(take);
    let (at, of) = *PLACE.lock().unwrap_or_else(PoisonError::into_inner);
    tracing::info!(
        "mouse: in {span} {raw} raw events, {moves} moves and {clicks} clicks came to the window; left out: {left}; \
         {events} read, {absolute} of them positions (the last {at:?} of {of:?}); motion of {moved}; \
         {turned} given to the camera, which the title asked for {looks} times, {dropped} dropped (the weapon wheel's, or no camera); the game {}",
        free.map_or_else(|| "has the mouse".to_owned(), |why| format!("does not have the mouse: {why}"))
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_make_motion_from_the_second_on() {
        let mut last = None;
        assert_eq!([(900, 500), (910, 497), (910, 497)].map(|at| step(&mut last, at)), [(0, 0), (10, -3), (0, 0)]);
        // Taken anew: elsewhere, and no jump.
        last = None;
        assert_eq!(step(&mut last, (300, 300)), (0, 0));
    }

    /// A hand to the right into the side of the screen, at rest there, and back: the view turns as
    /// far as the pointer goes, and stands when it stands.
    #[test]
    fn the_view_stops_with_the_pointer_at_the_side_of_the_screen() {
        let mut last = None;
        let there = (0..70).map(|n| (960 + n * 15).min(1919));
        let way: Vec<_> = there.chain([1919; 50]).chain([1900, 1700]).map(|x| step(&mut last, (x, 540)).0).collect();
        assert_eq!(way[..70].iter().sum::<i32>(), 1919 - 960);
        assert!(way[70..120].iter().all(|x| *x == 0));
        assert_eq!(way[120..], [-19, -200]);
    }

    /// An ordinary mouse: its counts and nothing else, whatever positions came before.
    #[cfg(windows)]
    #[test]
    fn a_mouse_that_gives_motion_gives_its_counts() {
        use windows_sys::Win32::UI::Input::{MOUSE_MOVE_ABSOLUTE, RAWMOUSE};
        let raw = |usFlags, lLastX, lLastY| RAWMOUSE { usFlags, lLastX, lLastY, ..Default::default() };
        assert_eq!(motion(&raw(0, 3, -7)), Some((3, -7)));
        assert_eq!(motion(&raw(0, 0, 0)), Some((0, 0)));
        // Positions, then motion again: neither makes a jump of the other.
        for x in [0, 30_000, 65_535] {
            motion(&raw(MOUSE_MOVE_ABSOLUTE, x, 0));
        }
        assert_eq!(motion(&raw(0, -2000, 900)), Some((-2000, 900)));
        assert_eq!(motion(&raw(MOUSE_MOVE_ABSOLUTE, 9_000, 0)), Some((0, 0)));
        forget();
    }

    #[test]
    fn a_position_is_a_part_of_the_screen() {
        assert_eq!([0, 32_768, 65_535].map(|v| pixels(v, 1920)), [0, 960, 1920]);
        // A pixel to and fro comes back to the same place.
        assert_eq!(pixels(32_768 + 34, 1920) - pixels(32_768, 1920), 1);
    }

    #[test]
    fn a_line_is_due_after_ten_seconds_in_the_world() {
        let last = AtomicU64::new(0);
        assert!(!due(&last, true, 5, 10) && !due(&last, true, 14, 10) && due(&last, true, 15, 10) && !due(&last, true, 24, 10));
        assert!(!due(&last, false, 30, 10) && !due(&last, true, 40, 10) && !due(&last, true, 49, 10) && due(&last, true, 50, 10));
    }
}
