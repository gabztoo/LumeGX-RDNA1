//! Processors kept awake while frames are made (`LARP_KEEP_AWAKE`).
//!
//! The title's threads wait for each other many times a frame. Where the card
//! is what a frame waits for, a processor is idle often enough for Windows and
//! the processor to lower its clock, and the frame after that takes the time
//! of the lower clock: on an i5-10600K with the balanced power plan the
//! recording of single frames took more than twice as long, several times a
//! second, with nothing else in them but time; with something running beside
//! the game that did not happen. Threads of ours that only pass the time, at
//! the lowest priority there is, are such a something: whatever else wants
//! their processor has it at once.
//!
//! They rest where no frame begins (a load, a window behind that is held).

use std::time::{Duration, Instant};

/// Threads at most.
const MOST: usize = 4;
/// How many where the player has set nothing ([`by_itself`]).
const USUAL: usize = 1;
/// Fewer logical processors than this have none to spare.
const LEAST_PROCESSORS: usize = 8;
/// Without a new frame for this long they rest.
const QUIET: Duration = Duration::from_secs(1);

/// The threads for the value of `LARP_KEEP_AWAKE`, if it is one: a number, or an off word.
fn asked(value: &str) -> Option<usize> {
    match value.trim() {
        "off" | "false" | "no" => Some(0),
        v => v.parse().ok().map(|n: usize| n.min(MOST)),
    }
}

/// The threads where nothing is set. None on a PC with a battery: its processor and card share
/// their power, and what these threads take the card could lack.
fn by_itself(processors: usize, battery: bool) -> usize {
    if battery || processors < LEAST_PROCESSORS { 0 } else { USUAL }
}

/// Whether the PC has a battery; where Windows does not know, it has none.
pub(crate) fn battery() -> bool {
    power().is_some_and(|(_, flag)| has_battery(flag))
}

/// Whether the PC runs from its battery now.
pub(crate) fn on_battery() -> bool {
    power().is_some_and(|(line, flag)| from_battery(line, flag))
}

/// Windows' `ACLineStatus` and `BatteryFlag`.
fn power() -> Option<(u8, u8)> {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: a plain query into a local.
    let known = unsafe { GetSystemPowerStatus(&mut status) } != 0;
    known.then_some((status.ACLineStatus, status.BatteryFlag))
}

fn has_battery(flag: u8) -> bool {
    /// `BatteryFlag`: no battery, and unknown.
    const NONE: u8 = 128;
    const UNKNOWN: u8 = 255;
    flag != UNKNOWN && flag & NONE == 0
}

/// (`line`: 0 off the mains, 1 on them, 255 not known.)
fn from_battery(line: u8, flag: u8) -> bool {
    line == 0 && has_battery(flag)
}

/// Starts the threads, for the whole run.
pub fn start() {
    let processors = std::thread::available_parallelism().map_or(1, |n| n.get());
    let set = std::env::var("LARP_KEEP_AWAKE").ok();
    let threads = set.as_deref().and_then(asked).unwrap_or_else(|| by_itself(processors, battery()));
    tracing::info!(
        threads,
        processors,
        set = set.as_deref().unwrap_or(""),
        "processors kept awake while frames are made, so that their clock stays up (LARP_KEEP_AWAKE)"
    );
    for i in 0..threads {
        let started = std::thread::Builder::new().name(format!("keep awake {i}")).spawn(pass_time);
        if let Err(e) = started {
            tracing::warn!(%e, "no thread to keep a processor awake");
        }
    }
}

fn pass_time() {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_IDLE};
    // SAFETY: the calling thread's pseudo-handle.
    if unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_IDLE) } == 0 {
        return; // (Not beside the title's threads at their own priority.)
    }
    let (mut frame, mut since) = (crate::frame::current(), Instant::now());
    loop {
        // (Some 0.1 ms; the pause leaves the core's other half its share.)
        for _ in 0..2_000 {
            std::hint::spin_loop();
        }
        let now = crate::frame::current();
        if now != frame {
            (frame, since) = (now, Instant::now());
        } else if since.elapsed() > QUIET {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_battery_is_one_windows_knows_of_and_in_use_off_the_mains() {
        // High, low, critical, charging, none of these; no battery; not known.
        assert_eq!([1, 2, 4, 8, 0, 128, 255].map(has_battery), [true, true, true, true, true, false, false]);
        assert_eq!([(0, 1), (1, 1), (255, 1), (0, 128), (0, 255)].map(|(line, flag)| from_battery(line, flag)), [true, false, false, false, false]);
    }

    #[test]
    fn the_number_is_the_players_or_by_the_pc() {
        assert_eq!([asked("0"), asked(" 2 "), asked("99"), asked("off")], [Some(0), Some(2), Some(MOST), Some(0)]);
        assert_eq!([asked(""), asked("auto"), asked("-1")], [None; 3]);
        assert_eq!([by_itself(12, false), by_itself(12, true), by_itself(6, false)], [USUAL, 0, 0]);
    }
}
