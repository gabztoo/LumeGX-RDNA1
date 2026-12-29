//! The further bounce with `LARP_SWRT_LIGHT=title` (`crate::swrttitle`): the title's irradiance cache given what its own rays would
//! meet, by our tree. The passes are in `screenprobes/bounce.rs` and `swrt_fill.hlsli`. `LARP_SWRT_BOUNCE=0` leaves it out.
use std::sync::OnceLock;

/// `CS_IrradianceCache_GatherVBuffer_WithFar` and the same without the far things: the cache's rays.
pub(crate) const GATHER: [&str; 2] = ["b58eb3ca6ee46427", "a74a0746279f960d"];
/// `CS_IrradianceCache_InsideGeometryCheck`: each cell's room.
pub(crate) const ROOMS: &str = "efc24eb5fd16cf7a";
/// The harmonics the title makes of its cache's light.
pub(crate) const HARMONICS: &str = "0a5d4f9047b3dce4";

fn wanted(value: Option<&str>) -> bool {
    !value.is_some_and(|v| matches!(v.trim(), "0" | "off"))
}

pub(crate) fn on() -> bool {
    if !crate::swrttitle::on() {
        return false;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = wanted(std::env::var("LARP_SWRT_BOUNCE").ok().as_deref());
        tracing::info!("software rays: light from surface to surface in rooms, by the title's cache over our tree: {} (LARP_SWRT_BOUNCE)", if on { "on" } else { "off" });
        on
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_bounce_is_left_out_only_when_told() {
        assert!(super::wanted(None) && super::wanted(Some("1")) && super::wanted(Some("")));
        assert!(!super::wanted(Some("0")) && !super::wanted(Some(" off ")));
    }
}
