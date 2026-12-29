//! The glare of windows from a room by day, with the simple light (`LARP_SIMPLE_GLARE`, on; `0`: as before). Two parts.
//!
//! The meter. The title sets its exposure by the middle of the picture's brightness, and leaves out the brightest part. The
//! simple light gives the middle (floors, boards, the room beyond) less than the ray-traced light does, so the exposure
//! opens further, about a stop where no large window is in view, and what is seen through a small window burns out. So in a
//! room by day the title's own bias of its exposure is lowered by [`DROP`] (`crate::exposure`). One number, whichever way
//! the camera turns; the title eases to it as to any change of light. How far it is day and whether the camera is in a room (by
//! what stands near it) come back from the card some frames late ([`after`]). Not where the title has no opening within 40 m,
//! and not while no trace comes (a map, a menu, a load).
//!
//! The frames. A window's sash and a sliding door's leaf are marked as outside in the title's stencil, their inner side too.
//! By day the simple light gave them the light of a surface in the street: the sky where a way was open, the ground's
//! bounce where it met the room's walls. From in a room ([`bit`]) what stands in an opening takes the light of the air
//! about it, as the wall beside it does (`in_an_opening`, `screenprobes_simple.hlsl`).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

use super::super::*;

/// How much less the exposure opens in a room by full day, in stops. From three pairs of pictures of the starting house at
/// 13:00, the simple light against the title's ray tracing: away from the windows the exposure stood 1.05 stops higher, at
/// the window 0 to 0.5.
const DROP: f32 = 0.75;
/// Another number of stops, for a look (`LARP_SIMPLE_GLARE_STOPS`, 0 to 3).
fn stops_asked(value: Option<&str>) -> f32 {
    value.and_then(|v| v.trim().parse().ok()).filter(|v| (0.0..=3.0).contains(v)).unwrap_or(DROP)
}
fn stops() -> f32 {
    static STOPS: OnceLock<f32> = OnceLock::new();
    *STOPS.get_or_init(|| stops_asked(std::env::var("LARP_SIMPLE_GLARE_STOPS").ok().as_deref()))
}

fn asked(value: Option<&str>) -> bool {
    value.is_none_or(|v| v.trim() != "0")
}
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = asked(std::env::var("LARP_SIMPLE_GLARE").ok().as_deref());
        tracing::info!(on, stops = stops(), "screen probes: the simple light keeps windows seen from a room by day from burning out (LARP_SIMPLE_GLARE; 0 leaves it out)");
        on
    })
}
/// What stands before the simple light's text.
pub(super) fn define(on: bool) -> &'static str {
    if on { "#define SIMPLE_GLARE 1\r\n" } else { "" }
}

/// The camera is in a room (the shader's `HY_ROOM`).
pub(super) const HY_ROOM: u32 = 1 << 30;
pub(in crate::screenprobes) fn bit() -> u32 {
    if super::on() && on() && ROOM.load(Relaxed) { HY_ROOM } else { 0 }
}

/// Whether the camera is in a room now: with it, not with the eased weight, the frames' light changes.
static ROOM: AtomicBool = AtomicBool::new(false);
/// How far the drop counts now, 0 to 1 (as bits).
static WEIGHT: AtomicU32 = AtomicU32::new(0);
fn weight() -> f32 {
    f32::from_bits(WEIGHT.load(Relaxed))
}
/// Milliseconds of this run, from 1 on.
fn millis() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64 + 1
}
/// Those at the last trace (0: none yet).
static TRACED: AtomicU64 = AtomicU64::new(0);
/// With no trace for so long the drop is over.
const GONE_MS: u64 = 500;
fn lasts(now: u64, traced: u64) -> bool {
    traced != 0 && now.saturating_sub(traced) <= GONE_MS
}
/// The stops to take off the title's bias of its exposure, in 64ths; 0 with any other light, and once no trace comes.
pub(crate) fn drop_now() -> f32 {
    if super::on() && on() && lasts(millis(), TRACED.load(Relaxed)) { (stops() * weight() * 64.0).round() / 64.0 } else { 0.0 }
}

/// Whether the camera is in a room, from the probes near it that stand in one and those that do not, and how far the drop
/// counts. It takes twice as many of the other kind to change, and out of a room for [`HOLDS`]; a cut is believed at once, by
/// the greater number. With fewer than [`FEWEST`] it stays what it was.
#[derive(Default)]
struct Place {
    room: bool,
    out_since: Option<f64>,
    weight: f32,
    last: Option<f64>,
}
const HOLDS: f64 = 0.5;
const FEWEST: u32 = 16;
/// Seconds to about two thirds of the way.
const EASE: f64 = 0.5;

impl Place {
    fn told(&mut self, now: f64, day: f32, room: u32, outside: u32, openings: bool, cut: bool) -> f32 {
        let day = if day.is_finite() { day.clamp(0.0, 1.0) } else { 0.0 };
        let new = cut || self.last.is_none();
        if room + outside >= FEWEST {
            if new {
                (self.room, self.out_since) = (room > outside, None);
            } else if room > 2 * outside {
                (self.room, self.out_since) = (true, None);
            } else if outside > 2 * room {
                let since = *self.out_since.get_or_insert(now);
                self.room &= now - since < HOLDS;
            } else {
                self.out_since = None;
            }
        }
        let goal = if self.room && openings { day } else { 0.0 };
        let passed = self.last.map_or(0.0, |l| (now - l).max(0.0));
        self.weight = if new { goal } else { goal + (self.weight - goal) * (-passed / EASE).exp() as f32 };
        if (self.weight - goal).abs() < 0.004 {
            self.weight = goal;
        }
        self.last = Some(now);
        self.weight
    }
}

/// The words copied back: how far it is day (`KEPT_CUBE` + 16) to the counts of what is in view (`KEPT_VIEW`: outside in the
/// low half, in rooms in the high one).
const FROM: u64 = 2048 + 48;
const BYTES: u64 = 2048 + 128 - FROM;
/// Traces from one copy to the next, and copies on their way.
const EVERY: u64 = 4;
const COPIES: u64 = 4;

/// After the probes: the words copied back, and those of some frames ago read. `openings`: how many the title has about the
/// camera; `cut`: the camera jumped before this trace.
pub(in crate::screenprobes) fn after(list: &HostList, device: &ID3D12Device, pass: &Pass, list7: &ID3D12GraphicsCommandList7, openings: u32, cut: bool) {
    static FRAME: AtomicU64 = AtomicU64::new(0);
    static CUT: AtomicU64 = AtomicU64::new(u64::MAX);
    static BACK: OnceLock<Option<ID3D12Resource>> = OnceLock::new();
    static PLACE: Mutex<Option<(Place, std::time::Instant)>> = Mutex::new(None);
    if !on() {
        return;
    }
    TRACED.store(millis(), Relaxed);
    let frame = FRAME.fetch_add(1, Relaxed);
    if cut {
        // (The counts are of the probes of the frame before.)
        CUT.store(frame + 2, Relaxed);
    }
    if frame % EVERY != 0 {
        return;
    }
    let Some(back) = BACK.get_or_init(|| sky::readback(device, COPIES * BYTES).ok()).as_ref() else { return };
    let nth = frame / EVERY;
    let at = nth % COPIES * BYTES;
    if nth >= COPIES {
        let mut w = [0u32; BYTES as usize / 4];
        let mut read = false;
        // SAFETY: our readback buffer, this part of it copied to `EVERY * COPIES` traces ago; `w` holds its bytes.
        unsafe {
            let mut data = std::ptr::null_mut();
            let range = D3D12_RANGE { Begin: at as usize, End: (at + BYTES) as usize };
            if back.Map(0, Some(&range), Some(&mut data)).is_ok() && !data.is_null() {
                std::ptr::copy_nonoverlapping(data.cast::<u8>().add(at as usize).cast::<u32>(), w.as_mut_ptr(), w.len());
                back.Unmap(0, Some(&D3D12_RANGE::default()));
                read = true;
            }
        }
        if read {
            let after_cut = (nth - COPIES) * EVERY >= CUT.load(Relaxed);
            if after_cut {
                CUT.store(u64::MAX, Relaxed);
            }
            let mut place = PLACE.lock().unwrap_or_else(|e| e.into_inner());
            let (place, start) = place.get_or_insert_with(|| (Place::default(), std::time::Instant::now()));
            let view = w[w.len() - 1];
            let was = place.room;
            let weight = place.told(start.elapsed().as_secs_f64(), f32::from_bits(w[0]), view >> 16, view & 0xffff, openings > 0, after_cut);
            WEIGHT.store(weight.to_bits(), Relaxed);
            ROOM.store(place.room, Relaxed);
            static SAID: AtomicU32 = AtomicU32::new(0);
            if was != place.room && SAID.fetch_add(1, Relaxed) < 40 {
                tracing::info!(room = place.room, day = f32::from_bits(w[0]), openings, near_in_rooms = view >> 16, near_outside = view & 0xffff, "window glare: the camera went into a room or out of one");
            }
        }
    }
    super::steady::copied_back(list, pass, list7, back, at, FROM, BYTES);
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::s;

    #[test]
    fn it_is_on_unless_left_out() {
        assert!([None, Some(""), Some("1")].into_iter().all(asked) && !asked(Some(" 0 ")));
        assert_eq!((define(false), define(true)), ("", "#define SIMPLE_GLARE 1\r\n"));
        assert_eq!([None, Some(""), Some("4"), Some("-1"), Some("NaN"), Some(" 1.25 "), Some("0")].map(stops_asked), [DROP, DROP, DROP, DROP, DROP, 1.25, 0.0]);
    }

    /// Into a room by day it comes in about a second, and out of it after half a second's hold; by night, without an opening
    /// and at a cut it is what it should be; with few probes near it stays what it was.
    #[test]
    fn it_goes_with_what_stands_near() {
        let mut p = Place::default();
        assert_eq!(p.told(0.0, 1.0, 0, 300, true, false), 0.0);
        let mut t = 0.0;
        let mut go = |p: &mut Place, seconds: f64, room, outside, openings| {
            let end = t + seconds;
            let mut w = p.weight;
            while t < end {
                t += 0.07;
                w = p.told(t, 1.0, room, outside, openings, false);
            }
            w
        };
        assert!((0.55..0.75).contains(&go(&mut p, 0.5, 250, 50, true)) && go(&mut p, 3.0, 250, 50, true) == 1.0);
        assert_eq!(go(&mut p, 0.4, 30, 270, true), 1.0, "held for half a second");
        assert_eq!(go(&mut p, 0.1, 250, 50, true), 1.0);
        assert_eq!(go(&mut p, 9.0, 120, 180, true), 1.0, "not twice as many: as it was");
        assert_eq!(go(&mut p, 9.0, 3, 12, true), 1.0, "too few: as it was");
        assert_eq!((go(&mut p, 5.0, 250, 50, false), p.room), (0.0, true), "a room without an opening");
        assert_eq!(go(&mut p, 5.0, 250, 50, true), 1.0);
        go(&mut p, 0.8, 1, 290, true);
        assert!(!p.room && p.weight > 0.0, "the frames change with the room, before the exposure has eased");
        assert_eq!(go(&mut p, 5.0, 1, 290, true), 0.0);
        // Dusk takes it away with the day; a cut into a room has it at once, and out of one.
        assert_eq!(p.told(100.0, 1.0, 200, 110, true, true), 1.0);
        assert_eq!(p.told(101.0, 1.0, 110, 200, true, true), 0.0);
        assert_eq!(p.told(102.0, 0.0, 200, 10, true, true), 0.0);
        assert_eq!(p.told(103.0, f32::NAN, 200, 10, true, false), 0.0);
    }

    #[test]
    fn it_is_over_when_no_trace_comes() {
        assert!(!lasts(5, 0) && lasts(700, 200) && lasts(200, 201) && !lasts(701, 200));
    }

    /// The words read are those the shader writes, and without the switch every program is, to the byte, as before.
    #[test]
    fn its_programs_compile_and_nothing_else_changes() {
        let text = simple::text(true, false, false);
        for line in ["KEPT_STATE = 2048;", "KEPT_CUBE = KEPT_STATE + 32;", "KEPT_VIEW = KEPT_STATE + 124;", "HY_ROOM = 1u << 30;", "TOLD_NEAR = 8;"] {
            assert!(text.contains(line), "{line}");
        }
        assert_eq!((FROM + BYTES, HY_ROOM), (2048 + 124 + 4, 1 << 30));
        let entries = [s!("kept_find"), s!("kept_means"), s!("kept_air"), simple::ENTRY];
        let code = |text: &str| entries.map(|e| crate::host::compile(text, e, s!("cs_5_1")).unwrap_or_else(|e| panic!("{e}")));
        let (off, on) = (code(&text), code(&format!("{}{text}", define(true))));
        assert_eq!(std::array::from_fn::<bool, 4, _>(|i| on[i] != off[i]), [false, true, false, true]);
        let mended = format!("{}{}{}", simple::mended(), define(true), simple::text(true, true, true));
        code(&mended);
        // The normal light's own programs know nothing of it.
        assert!(!super::super::super::source().contains("#define SIMPLE_GLARE"));
    }
}
