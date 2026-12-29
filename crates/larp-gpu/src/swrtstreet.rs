//! `LARP_SWRT_STREET=1` with `LARP_SWRT_LIGHT=title` and `LARP_SWRT_WORLD=1` (`crate::swrttitle`): by night the near street, what stands
//! outdoors within 16 m of the camera, is lit as rooms are: by the same rays and the title's own program, through pieces of its surfaces
//! (`swrt_cache.hlsli`), its rays ending in the title's world probes, which our tree then fills outdoors too (`swrt_world.hlsli`), as it
//! does the cells of the title's cache that give what they meet its light from other surfaces (`swrt_fill.hlsli`). By day none of it runs. A ray
//! without an answer keeps the light the trace had for it. The programs are variants of the rooms' (`STREET_RAYS`); without the switch
//! none of them is made.
use std::sync::OnceLock;

/// The street's own table of pieces and its rays' light of a frame, in the tree's buffer before what is kept there (the shader's
/// `STREET_AT`): 4.25 MB, for which the buffer is larger (`own_mb` in `crate::swrt`).
pub(crate) const BYTES: u64 = 4_456_448;
/// The bytes of it: by the switch alone, for the buffer is laid out before anything else is settled.
pub(crate) fn bytes() -> u64 {
    static ASKED: OnceLock<bool> = OnceLock::new();
    if *ASKED.get_or_init(|| asked(crate::lightset::var("LARP_SWRT_STREET").as_deref(), true)) { BYTES } else { 0 }
}

fn asked(value: Option<&str>, world: bool) -> bool {
    value.is_some_and(|v| v.trim() == "1") && world
}

/// Settled with the first use, behind `swrttitle::settle`: no pass of the probes runs before it.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let value = crate::lightset::var("LARP_SWRT_STREET");
        let world = crate::swrttitle::world();
        let on = asked(value.as_deref(), world);
        if on {
            if std::env::var("LARP_SWRT_SKY").is_ok_and(|v| v.trim() == "1") {
                tracing::warn!("software rays: LARP_SWRT_SKY does nothing beside LARP_SWRT_STREET=1");
            }
            tracing::info!("software rays: by night the street within 16 m is lit as rooms are, and the title's world probes and cache outdoors are filled by our tree (LARP_SWRT_STREET=1)");
        } else if value.is_some_and(|v| !matches!(v.trim(), "" | "0")) {
            tracing::warn!("software rays: LARP_SWRT_STREET does nothing: it is 1 or 0, and needs LARP_SWRT_LIGHT=title and LARP_SWRT_WORLD=1");
        }
        on
    })
}

/// `LARP_SWRT_STREET_DRIVE=1`: the bit in the passes' word (`street_drives` in `swrt_cache.hlsli`).
pub(crate) fn drives() -> u32 {
    static WORD: OnceLock<u32> = OnceLock::new();
    *WORD.get_or_init(|| {
        let drives = on() && larp_core::switch::on_or("LARP_SWRT_STREET_DRIVE", false);
        if drives {
            tracing::info!("software rays: by night the street keeps its light at any speed, in wider pieces the faster the camera is (LARP_SWRT_STREET_DRIVE=1)");
        }
        if drives { DRIVES } else { 0 }
    })
}
pub(crate) const DRIVES: u32 = 1 << 31;

/// `LARP_SWRT_OUTDOORS=1` (off, but on with every probe's own rays, `crate::swrtevery`, which nothing else answers outdoors): the bit beside `places::C_ENTRIES` by which our tree fills the title's cache and world probes outdoors by day as it does by night
/// (`outdoors_filled` in `swrt_fill.hlsli`). The sun at what their rays meet is the title's own, from its cascades.
pub(crate) fn by_day() -> u32 {
    static WORD: OnceLock<u32> = OnceLock::new();
    *WORD.get_or_init(|| {
        let by_day = on() && larp_core::switch::on_or("LARP_SWRT_OUTDOORS", crate::swrtevery::wanted() != 0);
        if by_day {
            tracing::info!("software rays: by day too the title's world probes and cache outdoors are filled by our tree (LARP_SWRT_OUTDOORS)");
        }
        u32::from(by_day) << 31
    })
}

pub(crate) mod spells;

#[cfg(test)]
mod tests {
    use super::*;

    /// The table is as the shader lays it out: the pieces, their sums, the rays' light.
    #[test]
    fn its_table_has_room() {
        let text = include_str!("swrt_cache.hlsli");
        assert!(text.contains(&format!("#define STREET_AT (CACHE_AT - {BYTES}u)")) && text.contains("STREET_PROBES = 256;"));
        assert!(32768 * (48 + 80) + 256 * 64 * 4 <= BYTES && BYTES.is_multiple_of(65536));
    }

    #[test]
    fn the_street_needs_the_world_probes() {
        assert!(asked(Some(" 1 "), true));
        assert!(!asked(Some("1"), false) && !asked(None, true) && !asked(Some("0"), true) && !asked(Some("2"), true));
    }
}
