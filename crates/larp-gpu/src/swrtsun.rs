//! `LARP_SWRT_DAYLIGHT=1` with `LARP_SWRT_LIGHT=title` (`crate::swrttitle`): the sun and the sky in rooms by our tree. Whether the sun
//! reaches a cell of the title's cache is a ray of ours, not the cascades, which follow the camera (`screenprobes/sun.rs`,
//! `swrt_sun.hlsli`); and in the title's cache and world probes a room's ray that leaves the tree upwards from well inside it has the
//! title's sky (`sky_above` in `swrt_fill.hlsli`). The rays of our own probes that leave stay dark.
use std::sync::OnceLock;

/// `CS_IrradianceCache_ShadowTrace_WithFar` and the same without the far things: a ray to the sun for each cell in use.
pub(crate) const TRACE: [&str; 2] = ["f607780aa8e502d0", "5f13c9550dc4ab39"];

/// `LARP_SWRT_DAYLIGHT_CLOTH=1` with it: what the cache's and the world probes' rays meet of cloth is lit from behind too (`cloth_behind`).
pub(crate) fn cloth() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    on() && *ON.get_or_init(|| {
        let on = crate::lightset::var("LARP_SWRT_DAYLIGHT_CLOTH").is_some_and(|v| v.trim() == "1");
        if on {
            tracing::info!("software rays: by day cloth with the sun behind it lights rooms (LARP_SWRT_DAYLIGHT_CLOTH=1)");
        }
        on
    })
}

/// `LARP_SWRT_INSIDE=1` with `LARP_SWRT_LIGHT=title`: cells of the title's cache and world probes that lie inside walls are told so to
/// the title, by the backs our rays meet there (`inside_known` in `swrt_fill.hlsli`). By day and night.
pub(crate) fn inside() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::swrtfill::on() && *ON.get_or_init(|| {
        let on = crate::lightset::var("LARP_SWRT_INSIDE").is_some_and(|v| v.trim() == "1");
        if on {
            tracing::info!("software rays: what lies inside walls gives no light (LARP_SWRT_INSIDE=1)");
        }
        on
    })
}

fn asked(value: Option<&str>, title: bool) -> bool {
    value.is_some_and(|v| v.trim() == "1") && title
}

/// Settled with the first use, behind `swrttitle::settle`: no pass of the probes runs before it.
pub(crate) fn on() -> bool {
    if !crate::swrttitle::on() {
        return false;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let value = crate::lightset::var("LARP_SWRT_DAYLIGHT");
        let on = asked(value.as_deref(), crate::swrtfill::on());
        if on {
            tracing::info!("software rays: the sun in the title's cache by our tree, and its sky where rays leave rooms upwards (LARP_SWRT_DAYLIGHT=1)");
        } else if value.is_some_and(|v| !matches!(v.trim(), "" | "0")) {
            tracing::warn!("software rays: LARP_SWRT_DAYLIGHT does nothing: it is 1 or 0, and needs LARP_SWRT_LIGHT=title and LARP_SWRT_BOUNCE");
        }
        on
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn daylight_needs_the_titles_light() {
        assert!(super::asked(Some(" 1 "), true));
        assert!(!super::asked(Some("1"), false) && !super::asked(None, true) && !super::asked(Some("0"), true));
    }
}
