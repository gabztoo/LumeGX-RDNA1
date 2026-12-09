//! The title's auto exposure on a host without ray tracing: how far it may
//! open.
//!
//! `PS_CalculateExposure` works the frame's exposure out from the scene's
//! measured luminance (two curves of it, blended), clamps it between two
//! bounds (log2, `LIMITS` of its constants: the two first floats), adapts
//! from the frame before and writes it (2^E, E, the target, ...) for the
//! passes after it. On a host without ray queries the light the title's
//! global illumination would bounce into a room is missing, the room
//! measures darker than on the console, and the exposure opens further: a
//! room in daylight blew out white (play43-play45, RX 5700 XT), and two EV
//! less (F10, Exposure -2) put it right, while the street outside, which
//! the sun lights itself, needed nothing.
//!
//! So at each bind of that program the upper bound in its constants, in title
//! memory, can be lowered (`LARP_EXPOSURE_DROP`, EV; the block lies in the fed
//! heap, so the written float is sent up again, `crate::heapfeed::layer_wrote`):
//! the title's own shader
//! then clamps to it, and what it derives from the exposure (the tone curve
//! it blends by it, the adaptation from the frame before) follows. A scene
//! whose exposure stays under the lowered bound (daylight outside) is not
//! touched. `LARP_EXPOSURE_SWEEP=1` steps the drop through [`SWEEP`] every
//! few seconds, shown in the window's title, for finding one by eye; the
//! title's bounds are said every few seconds while either is set.

use std::sync::Mutex;
use std::sync::OnceLock;

/// `PS_CalculateExposure_396dfccc`.
pub(crate) const CALCULATE: &str = "00fae01469d3945d";

/// The entry of its view table that holds its constants (the program reads
/// the constants view's slot at byte 160 of the table's list).
pub(crate) const ENTRY: u64 = 5;

/// Byte offsets in the constants: the exposure's two bounds (log2) and
/// two more floats; the two curves' factors; their blend.
const LIMITS: u64 = 1056;
const CURVES: u64 = 864;
const BLEND: u64 = 896;
/// The fewest bytes a constants view of the program holds.
const LEAST: u32 = 1072;

/// The drops a sweep steps through, in EV.
const SWEEP: [f32; 6] = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0];
const SWEEP_SECONDS: u64 = 4;
/// How often the bounds are said.
const SAY_SECONDS: u64 = 5;

fn sweeping() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_EXPOSURE_SWEEP").is_ok_and(|v| v.trim() == "1"))
}

/// The drop asked for (`LARP_EXPOSURE_DROP`, EV; 0 unless set).
fn asked() -> f32 {
    static ASKED: OnceLock<f32> = OnceLock::new();
    *ASKED.get_or_init(|| {
        std::env::var("LARP_EXPOSURE_DROP")
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|d| d.is_finite() && *d >= 0.0)
            .unwrap_or(0.0)
    })
}

/// Whether the bounds are looked at at all.
fn on() -> bool {
    sweeping() || asked() > 0.0
}

/// The drop now: the sweep's step, or the one asked for.
fn drop_now() -> f32 {
    if sweeping() {
        static START: OnceLock<std::time::Instant> = OnceLock::new();
        let step = START.get_or_init(std::time::Instant::now).elapsed().as_secs() / SWEEP_SECONDS;
        return SWEEP[(step as usize) % SWEEP.len()];
    }
    asked()
}

/// For the window's title: the drop while sweeping.
pub(crate) fn title() -> String {
    if sweeping() { format!(" | exposição -{}", drop_now()) } else { String::new() }
}

/// Per constants' address: the upper bound the title wrote there and the
/// one written in its place (bits), so that a block the title does not
/// write anew every frame is not lowered again from the lowered bound.
#[derive(Default)]
struct Kept {
    bounds: std::collections::HashMap<u64, (u32, u32)>,
    said: Option<std::time::Instant>,
}

static KEPT: Mutex<Option<Kept>> = Mutex::new(None);

/// What [`bound`] works out of the two bounds it reads.
#[derive(Debug, PartialEq)]
struct Lowered {
    /// Which of the two is the upper one, the lower one, the upper one now.
    upper: usize,
    lower: f32,
    now: f32,
    /// The upper bound the title wrote, and the one to write in its place.
    title: f32,
    want: f32,
}

/// The bounds `limits` as read, `kept` what was kept for their block (the
/// title's upper bound and the one written in its place, as bits), `drop`
/// the drop now: the upper bound the title wrote (the kept one where the
/// block still holds the one written), lowered by `drop` but not under the
/// lower bound. The program clamps between the two in either order.
fn lowered(limits: [f32; 2], kept: Option<(u32, u32)>, drop: f32) -> Lowered {
    let upper = usize::from(limits[1] >= limits[0]);
    let lower = limits[1 - upper];
    let now = limits[upper];
    let title = match kept {
        Some((title, ours)) if now.to_bits() == ours => f32::from_bits(title),
        _ => now,
    };
    Lowered { upper, lower, now, title, want: (title - drop).max(lower) }
}

/// A bind of [`CALCULATE`] whose constants view (its table's [`ENTRY`]) is
/// `size` bytes at title address `address`: the upper bound of the
/// exposure there lowered by the drop now, or given back to the title's.
pub(crate) fn bound(address: u64, size: u32) {
    if !on() || size < LEAST || address == 0 {
        return;
    }
    let at = (address + LIMITS) as *mut f32;
    // SAFETY: title memory of a constants view of at least `LEAST` bytes,
    // the block the title wrote for this draw (the layer reads constants
    // from title memory the same way).
    let limits = unsafe { [at.read_unaligned(), at.add(1).read_unaligned()] };
    if !limits.iter().all(|l| l.is_finite()) {
        return;
    }
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let kept = kept.get_or_insert_with(Kept::default);
    let Lowered { upper, lower, now, title, want } = lowered(limits, kept.bounds.get(&address).copied(), drop_now());
    if want.to_bits() != now.to_bits() {
        // SAFETY: as above; one float of the same block.
        unsafe { at.add(upper).write_unaligned(want) };
        // The block lies in the fed heap, whose card copy took the title's
        // bytes when it announced them: the written float goes up again ahead
        // of the next submission (play47 wrote title memory alone, and the
        // card read the title's bound).
        crate::heapfeed::layer_wrote((address + LIMITS) as usize + upper * 4, 4);
    }
    if kept.bounds.len() > 64 {
        kept.bounds.clear();
    }
    kept.bounds.insert(address, (title.to_bits(), want.to_bits()));
    if kept.said.is_none_or(|t| t.elapsed().as_secs() >= SAY_SECONDS) {
        kept.said = Some(std::time::Instant::now());
        let read = |offset: u64, n: usize| -> Vec<f32> {
            // SAFETY: as above, within the block's `LEAST` bytes.
            (0..n).map(|i| unsafe { ((address + offset) as *const f32).add(i).read_unaligned() }).collect()
        };
        tracing::info!(
            lower,
            upper = title,
            written = want,
            drop = drop_now(),
            more = ?read(LIMITS + 8, 2),
            curves = ?read(CURVES, 8),
            blend = read(BLEND, 1)[0],
            fixed = ?read(1008, 8),
            manual = read(1040, 1)[0],
            fed = crate::heapfeed::holds(address, u64::from(size)),
            "exposure: the title's bounds of its exposure (log2) and the upper one written (LARP_EXPOSURE_DROP, \
             LARP_EXPOSURE_SWEEP)"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{Lowered, lowered};

    #[test]
    fn the_upper_bound_is_lowered_once_and_given_back() {
        // The title's bounds, in either order: the upper one lowered by the drop.
        assert_eq!(lowered([-4.0, 10.0], None, 2.0), Lowered { upper: 1, lower: -4.0, now: 10.0, title: 10.0, want: 8.0 });
        assert_eq!(lowered([10.0, -4.0], None, 2.0).upper, 0);
        // Read again as written: lowered from the title's, not again.
        let kept = Some((10.0f32.to_bits(), 8.0f32.to_bits()));
        assert_eq!(lowered([-4.0, 8.0], kept, 2.0).want, 8.0);
        assert_eq!(lowered([-4.0, 8.0], kept, 3.0).want, 7.0);
        // No drop: the title's own given back.
        assert_eq!(lowered([-4.0, 8.0], kept, 0.0).want, 10.0);
        // A bound the title wrote anew is its own.
        assert_eq!(lowered([-4.0, 12.0], kept, 2.0).want, 10.0);
        // Never under the lower bound.
        assert_eq!(lowered([5.0, 6.0], None, 3.0).want, 5.0);
    }
}
