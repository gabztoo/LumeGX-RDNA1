//! Where people, vehicles and the player's figure have the light of our own rays from (`crate::swrt`), and how it is told within a
//! run. The passes are in `screenprobes/rays.rs` and `swrt_figure.hlsli`. Nothing here is asked without `LARP_SWRT=1`.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// `LARP_SWRT_FIGURE`, and the step `figure <name>` of a pad script (`LARP_INPUT_SCRIPT`), which changes it from the next frame on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Figure {
    /// 64 rays of its own for each probe on what moves, in each frame.
    Own,
    /// Places in the air, a quarter of a metre apart, which a few of those probes fill and all of them read.
    Places,
    /// The rooms' mean light and no ray: for timing the rays without what moves.
    Mean,
}
const NAMES: [(&str, Figure); 3] = [("own", Figure::Own), ("places", Figure::Places), ("mean", Figure::Mean)];
/// The step's, as its place in [`NAMES`].
static LIVE: AtomicU64 = AtomicU64::new(u64::MAX);

pub fn live_of(name: &str) -> Option<Figure> {
    NAMES.iter().find(|n| n.0 == name).map(|n| n.1)
}
/// The switch's, if it is set.
fn asked() -> Option<Figure> {
    static ASKED: OnceLock<Option<Figure>> = OnceLock::new();
    *ASKED.get_or_init(|| {
        let v = std::env::var("LARP_SWRT_FIGURE").ok().filter(|v| !v.trim().is_empty())?;
        let f = live_of(v.trim());
        match f {
            Some(f) => tracing::info!("software rays: what moves has its light by LARP_SWRT_FIGURE={} ({f:?})", v.trim()),
            None => tracing::warn!("software rays: LARP_SWRT_FIGURE={v} is not understood (own, places, mean): own"),
        }
        Some(f.unwrap_or(Figure::Own))
    })
}
pub fn live(name: &str) {
    let Some(k) = NAMES.iter().position(|n| n.0 == name) else { return };
    LIVE.store(k as u64, Relaxed);
    tracing::info!(frame = crate::queue::presented(), on = crate::swrt::on(), "software rays: what moves now has {name} (a step of the pad script)");
}
/// Without the switch: places where the title lights what the rays meet, which costs the most a ray; else as before.
fn unset() -> Figure {
    if crate::swrttitle::on() { Figure::Places } else { Figure::Own }
}
pub(crate) fn figure() -> Figure {
    NAMES.get(LIVE.load(Relaxed) as usize).map_or_else(|| asked().unwrap_or_else(unset), |n| n.1)
}
/// Whether the places' programs may be wanted in this run: by the switch, or by a script's step.
pub(crate) fn wanted() -> bool {
    asked().unwrap_or_else(unset) != Figure::Own || std::env::var_os("LARP_INPUT_SCRIPT").is_some_and(|v| !v.is_empty())
}

/// How often the probes on what moves are counted, where the switch or a step names a way: every so many frames.
const COUNTED: u64 = 120;
pub(crate) fn count_due() -> bool {
    static NTH: AtomicU64 = AtomicU64::new(0);
    (asked().is_some() || LIVE.load(Relaxed) != u64::MAX || crate::swrttitle::summed()) && NTH.fetch_add(1, Relaxed) % COUNTED == 0
}
/// A frame's counts, back from the card: the surfaces' (`CACHE_PICKS`: picked, that could be, the turn, probes on what moves),
/// then the places' (`FIGURE_AT`: picked, places, new ones, probes without a place).
pub(crate) fn counted(way: Figure, c: [u32; 8]) {
    let traced = match way {
        Figure::Own => c[3].min(1024),
        Figure::Places => c[4].min(384),
        Figure::Mean => 0,
    };
    tracing::info!(way = ?way, moving = c[3], traced, places = c[5], new = c[6], without = c[7], surfaces = c[0], of = c[1], turn = c[2], "software rays: probes on what moves, in one frame");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_way_has_its_name() {
        assert_eq!(live_of("places"), Some(Figure::Places));
        assert_eq!((live_of("own"), live_of("mean"), live_of("off")), (Some(Figure::Own), Some(Figure::Mean), None));
        // With the host device made it is settled whether the title lights what our rays meet, on a card without ray tracing.
        crate::host::host();
        let as_built = if crate::swrttitle::on() { Figure::Places } else { Figure::Own };
        assert_eq!(figure(), as_built, "unset: as built");
    }
}
