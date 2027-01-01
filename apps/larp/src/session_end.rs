//! The end of a session with objects of the scripts left (`larp_game::hooks::SessionEnd`).
//!
//! Before the pools of the scripts' objects are taken down, the title collects what nobody holds any
//! more, once. What an object's last call can still reach outlives that collection, and the title's
//! collector answers whether there were such calls; everywhere else it is called until there are
//! none. Here it is not, and a pool with an object left is a stop for a debugger (title+0x3dde8ad):
//! without one, the game ends as a save is loaded. A save loaded while a scene's scripts are at work
//! leaves such objects.
//!
//! Here it is called until there are none too, [`MOST`] times at most, and the log says what is
//! left even so. The stop itself does nothing: behind it the title takes the pool down all the same,
//! its marks already cleared.
//!
//! On; `LARP_SESSION_END=0`: the title's own.
//!
//! In a diagnostics build the log says at every end of a session what was in the pools before the
//! collection and after it, and there are three ways more, to see the stop and what is behind it:
//! `count` leaves all as the title has it, `skip` leaves the collection out (objects in a pool then
//! end the game at the stop), `skip-past` leaves the collection and the stop out.

use std::sync::OnceLock;

use larp_game::hooks::SessionEnd;

/// Last calls that make work for further ones without an end are not waited for.
const MOST: u32 = 16;

/// What is done as a session ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Way {
    /// How often the title's collector is called at the most.
    most: u32,
    /// The stop at an object left is taken out.
    past: bool,
}

/// By `LARP_SESSION_END`; none: the title's own, untouched. `tests`: a diagnostics build. `on`: the
/// value read as a switch that is on where it is not set.
fn way(value: Option<&str>, tests: bool, on: impl FnOnce() -> bool) -> Option<Way> {
    match value.map_or("", str::trim) {
        "count" if tests => Some(Way { most: 1, past: false }),
        "skip" if tests => Some(Way { most: 0, past: false }),
        "skip-past" if tests => Some(Way { most: 0, past: true }),
        _ => on().then_some(Way { most: MOST, past: true }),
    }
}

static PLACE: OnceLock<(usize, SessionEnd, Way)> = OnceLock::new();

/// Calls `collect` until it says there was nothing more to call, `most` times at most; how often.
fn collected(most: u32, mut collect: impl FnMut() -> bool) -> u32 {
    (1..=most).find(|_| !collect()).unwrap_or(most)
}

/// How many marks are set.
fn left(marks: &[u32]) -> u32 {
    marks.iter().map(|w| w.count_ones()).sum()
}

/// How many objects are in each of the scripts' pools.
///
/// # Safety
/// The title's pools, on the thread that ends the session, before they are taken down.
unsafe fn in_pools(base: usize, e: &SessionEnd) -> Vec<u32> {
    // SAFETY: the title goes through them itself next, on this thread.
    unsafe {
        let count = ((base + e.count) as *const u32).read();
        (0..count as usize)
            .map(|i| {
                let pool = base + e.pools + i * e.pool;
                let (marks, words) = (((pool + e.marks) as *const *const u32).read(), ((pool + e.words) as *const u32).read());
                if marks.is_null() { 0 } else { left(std::slice::from_raw_parts(marks, words as usize)) }
            })
            .collect()
    }
}

/// In place of the title's one call of its collector as a session ends.
extern "system" fn collect() -> usize {
    let (base, e, way) = PLACE.get().expect("set before the call was changed");
    // SAFETY: the function the call named, compared before it was changed; it takes nothing and
    // answers in al.
    let title: extern "system" fn() -> u8 = unsafe { std::mem::transmute(base + e.collector) };
    // SAFETY: called where the title collects, ahead of the pools' end.
    #[cfg(feature = "diagnostics")]
    let before = unsafe { in_pools(*base, e) };
    let times = collected(way.most, || title() != 0);
    // SAFETY: as above.
    let objects = unsafe { in_pools(*base, e) };
    #[cfg(feature = "diagnostics")]
    tracing::info!(times, ?before, ?objects, ?way, "the session's end: the scripts' objects in each pool before the collection and after it (LARP_SESSION_END)");
    #[cfg(not(feature = "diagnostics"))]
    if times > 1 || objects.iter().any(|&n| n != 0) {
        tracing::info!(times, ?objects, "the session's end: the scripts' objects collected again; `objects`: left in each pool (LARP_SESSION_END)");
    }
    0
}

/// Changes the call and the stop in the image at `base`, if it is a build we have them for. Call
/// before the title runs.
pub fn place(blake3_hex: &str, base: usize) {
    let on = || larp_core::switch::on_or("LARP_SESSION_END", true);
    let Some(way) = way(std::env::var("LARP_SESSION_END").ok().as_deref(), cfg!(feature = "diagnostics"), on) else {
        tracing::info!("title: left as it is (LARP_SESSION_END=0): the scripts' objects as a session ends");
        return;
    };
    let Some(e) = larp_game::hooks::hooks(blake3_hex).and_then(|h| h.session_end) else {
        tracing::warn!("hook: none for this build (the session's end)");
        return;
    };
    // SAFETY: the table is for this exact image (its hash), mapped at `base`.
    let read = |at: usize, len: usize| Some(unsafe { std::slice::from_raw_parts((base + at) as *const u8, len) }.to_vec());
    if !e.holds(read) {
        tracing::warn!("hook: the session's end is not the code the table names; left alone");
        return;
    }
    let _ = PLACE.set((base, e, way));
    let at = e.collect.rva;
    // SAFETY: a direct call of this exact image, compared above; the hook has the called function's
    // signature; no title code runs yet.
    let call = || unsafe { larp_loader::call_site(base + at, &e.collect.bytes, collect as *const () as usize) };
    // SAFETY: a whole instruction of one byte of this exact image, compared above; no title code
    // runs yet.
    let stop = || if way.past { unsafe { larp_loader::patch(base + e.stop_at + e.int3, &[0xCC], &[0x90]) } } else { Ok(()) };
    match changed(call, stop) {
        Changed::Both => tracing::info!(?way, "title: the scripts' objects are collected until none is left as a session ends (LARP_SESSION_END)"),
        Changed::CallAlone(why) => {
            tracing::warn!("hook: the session's end at title+{at:#x}: objects are collected again, but the title's stop at an object left stays: {why}");
        }
        Changed::Nothing(why) => tracing::warn!("hook: the session's end at title+{at:#x} not changed: {why}"),
    }
}

/// What of the two was changed, and why not the rest.
#[derive(Debug, PartialEq, Eq)]
enum Changed<E> {
    Both,
    CallAlone(E),
    Nothing(E),
}

/// The call first: the stop is taken out only where the objects are collected again and told.
fn changed<E>(call: impl FnOnce() -> Result<(), E>, stop: impl FnOnce() -> Result<(), E>) -> Changed<E> {
    match call().map(|()| stop()) {
        Ok(Ok(())) => Changed::Both,
        Ok(Err(why)) => Changed::CallAlone(why),
        Err(why) => Changed::Nothing(why),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Once where there was nothing to call, again while there was, and never without an end.
    #[test]
    fn it_collects_until_nothing_is_called() {
        for (answers, times) in [(0, 1), (1, 2), (3, 4), (15, 16), (100, 16)] {
            let mut calls = 0;
            assert_eq!(collected(MOST, || { calls += 1; calls <= answers }), times);
            assert_eq!(calls, times);
        }
    }

    /// A call that could not be changed leaves the title's stop in, and each outcome is told as it is.
    #[test]
    fn the_ways_that_end_the_game_are_a_diagnostics_builds() {
        let on = Some(Way { most: MOST, past: true });
        for tests in [false, true] {
            assert_eq!(way(None, tests, || true), on);
            assert_eq!(way(Some(" 1 "), tests, || true), on);
            assert_eq!(way(Some("0"), tests, || false), None);
        }
        for (value, most, past) in [("count", 1, false), ("skip", 0, false), ("skip-past", 0, true)] {
            assert_eq!(way(Some(value), true, || panic!("not a switch")), Some(Way { most, past }));
            // Any other build reads it as the switch's on.
            assert_eq!(way(Some(value), false, || true), on);
        }
        assert_eq!(collected(0, || panic!("left out")), 0);
    }

    #[test]
    fn the_stop_stays_where_the_call_does() {
        for (call, stop, told, stops) in [
            (Ok(()), Ok(()), Changed::Both, 1),
            (Ok(()), Err("stop"), Changed::CallAlone("stop"), 1),
            (Err("call"), Ok(()), Changed::Nothing("call"), 0),
            (Err("call"), Err("stop"), Changed::Nothing("call"), 0),
        ] {
            let mut tried = 0;
            assert_eq!(changed(|| call, || { tried += 1; stop }), told);
            assert_eq!(tried, stops);
        }
    }

    #[test]
    fn it_counts_the_objects_left() {
        assert_eq!((left(&[]), left(&[0, 0]), left(&[0x25, 0, 1 << 31])), (0, 0, 4));
    }
}
