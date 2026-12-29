//! `LARP_SWRT_EVERY=16`: with the title's light every probe of the picture sends so many rays of its own in every frame (4, 8, 16, 32 or 64),
//! through our tree and then the picture, each lit at once by the title's own program (`swrt_every.hlsli`, `screenprobes/title.rs`). In
//! place of the trace on screen, of the pieces of surfaces, the places of what moves and their turns. Off unless set.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// The rays of a tile.
const TILE: u64 = 64;
fn asked(value: Option<&str>) -> u32 {
    value.and_then(|v| v.trim().parse().ok()).filter(|n| [4, 8, 16, 32, 64].contains(n)).unwrap_or(0)
}
/// Whether the programs are wanted in this run.
pub(crate) fn wanted() -> u32 {
    static RAYS: OnceLock<u32> = OnceLock::new();
    *RAYS.get_or_init(|| {
        let value = std::env::var("LARP_SWRT_EVERY").ok();
        let rays = asked(value.as_deref());
        if rays != 0 {
            tracing::info!(rays, "software rays: every probe has so many rays of its own in every frame, in place of the trace on screen and of the light kept on surfaces (LARP_SWRT_EVERY)");
        } else if value.is_some_and(|v| !matches!(v.trim(), "" | "0")) {
            tracing::warn!("software rays: LARP_SWRT_EVERY is not understood (4, 8, 16, 32, 64): off");
        }
        rays
    })
}
/// The first frame after a cut, or after frames without our rays, has more of them.
static ANEW: AtomicBool = AtomicBool::new(false);
pub(crate) fn anew() {
    ANEW.store(true, Relaxed);
}
pub(crate) fn taken_anew() -> bool {
    ANEW.swap(false, Relaxed)
}
/// A frame whose hits the title's program could not light: it has the light of the way before, whole.
pub(crate) fn failed() {
    static FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = FRAMES.fetch_add(1, Relaxed) + 1;
    if n.is_power_of_two() {
        tracing::warn!(frames = n, "software rays: frames traced as without every probe's own rays, for the title could not light them (LARP_SWRT_EVERY)");
    }
}
/// The rays each probe sends in a frame, at every size of the picture; `anew`: it starts from nothing (a cut), and what the title keeps may be
/// of before it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rays {
    pub(crate) each: u32,
    pub(crate) anew: bool,
}
pub(crate) fn rays_of(rays: u32, anew: bool) -> Option<Rays> {
    (rays != 0).then_some(Rays { each: if anew { 64 } else { rays }, anew })
}
/// So many turns take them all, each with as many tiles as there is room for.
pub(crate) fn turns(rays: u32, probes: u64) -> u32 {
    // (A tile more: rooms' and the others' are rounded up apart. Not where a probe has a whole one.)
    ((probes * u64::from(rays)).div_ceil(TILE) + u64::from(!u64::from(rays).is_multiple_of(TILE))).div_ceil(u64::from(crate::swrttitle::PROBES)) as u32
}
/// What the programs are told of a turn (`count` in `swrt_every.hlsli`). `short`: rays may end where the title's do, for its world probes
/// answer in this frame.
pub(crate) fn told(rays: u32, short: bool, turn: u32) -> u32 {
    rays | u32::from(short) << 7 | turn << 8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_probe_has_its_rays_at_every_size() {
        assert_eq!(([Some("16"), Some(" 8 "), Some("0"), Some("12"), None]).map(asked), [16, 8, 0, 0, 0]);
        // 720p, 1080p, 1440p, 4K with four probes a tile of 32 pixels; and 4K at the finest grid.
        let sizes = [3680, 8160, 14_400, 32_400, 129_600];
        assert_eq!(sizes.map(|p| turns(16, p)), [1, 1, 2, 4, 16]);
        assert_eq!(sizes.map(|p| turns(64, p)), [2, 4, 8, 16, 64]);
        assert_eq!((turns(64, 4096), turns(64, 4097), turns(16, 8192)), (2, 3, 2));
        assert_eq!([(16, false), (16, true), (64, true), (0, true)].map(|(r, a)| rays_of(r, a)), [Some(Rays { each: 16, anew: false }), Some(Rays { each: 64, anew: true }), Some(Rays { each: 64, anew: true }), None]);
        assert_eq!((told(16, false, 0), told(64, true, 63)), (16, 64 | 128 | 63 << 8));
    }
}
