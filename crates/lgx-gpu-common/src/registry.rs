//! What the runtime hands the render layer to call: on a host GPU failure,
//! with each report, and first on each of the layer's frame threads.

use std::sync::{Mutex, OnceLock};

/// What the runtime does when the host GPU fails for good: report it like a
/// crash and end the run. The console has no such state, and carrying on
/// draws nothing at seconds per frame.
static ON_FAILURE: OnceLock<fn(&str, u32) -> !> = OnceLock::new();

/// Sets what a host GPU failure does (the runtime's crash report), given what failed and the code
/// the process is to end with (a DXGI error: why the device was removed).
pub fn on_failure(report: fn(&str, u32) -> !) {
    let _ = ON_FAILURE.set(report);
}

/// What the runtime prints with the diagnostics report, after the GPU side's
/// lines (`larp-hle`: the storage module's counts, the settings
/// manager's update), in the order they were added.
static ON_REPORT: Mutex<Vec<fn()>> = Mutex::new(Vec::new());

/// Adds to what the runtime prints with each diagnostics report.
pub fn on_report(report: fn()) {
    ON_REPORT.lock().unwrap_or_else(|e| e.into_inner()).push(report);
}

/// Reports shared by every build, including input stats and opt-in trials.
static ON_EVERY_REPORT: Mutex<Vec<fn()>> = Mutex::new(Vec::new());

/// Adds a callback for each report, in every build.
pub fn on_every_report(report: fn()) {
    let mut callbacks = ON_EVERY_REPORT.lock().unwrap_or_else(|e| e.into_inner());
    if !callbacks.iter().any(|&old| std::ptr::fn_addr_eq(old, report)) {
        callbacks.push(report);
    }
}

/// What each of the layer's threads that does a frame's work beside the
/// title's threads calls first (`larp-hle`'s placement: binds it where
/// the title's threads run).
static ON_FRAME_THREAD: OnceLock<fn()> = OnceLock::new();

/// Sets what each of the layer's frame threads calls first.
pub fn on_frame_thread(start: fn()) {
    let _ = ON_FRAME_THREAD.set(start);
}

/// Called first by each of the layer's frame threads: the relay, its
/// helper and the lander, the memory value watcher, the shadow refresh
/// workers, the texture thread, the frame pacer. The layer's other
/// threads (pipeline compiles, writers, watchers, the window) do not call
/// it.
pub fn frame_thread() {
    if let Some(start) = ON_FRAME_THREAD.get() {
        start();
    }
}

/// What a host GPU failure does, if the runtime said ([`on_failure`]).
pub fn failure() -> Option<fn(&str, u32) -> !> {
    ON_FAILURE.get().copied()
}

/// What the runtime prints with each diagnostics report ([`on_report`]), in order.
pub fn reports() -> Vec<fn()> {
    ON_REPORT.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// What the runtime prints with each report in every build ([`on_every_report`]), in order.
pub fn every_report() -> Vec<fn()> {
    ON_EVERY_REPORT.lock().unwrap_or_else(|e| e.into_inner()).clone()
}
