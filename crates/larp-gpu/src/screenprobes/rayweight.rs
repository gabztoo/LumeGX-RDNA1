//! `LARP_SWRT_RAY_WEIGHT=1` with `LARP_SWRT_LIGHT=title`: what our rays bring to a room's surfaces is averaged as the title's own filter
//! of its probes' light averages it (`FILTER`): a ray counts by 1 / (1 + k L), k a twentieth of the exposure, which that filter reads
//! from a picture of one texel. A plain mean gives the few rays that meet a blind or a curtain in the sun too much. Without the picture
//! every ray counts the same (`weight_scale` in `swrt_cache.hlsli`). Without the switch neither a program nor a view changes.
use super::places::{Kind, Missing, Place, view_at};
use super::*;

pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::swrttitle::on()
        && *ON.get_or_init(|| {
            let on = crate::lightset::var("LARP_SWRT_RAY_WEIGHT").is_some_and(|v| v.trim() == "1");
            if on {
                tracing::info!("software rays: a room's rays count as in the title's own filter, the very bright ones less (LARP_SWRT_RAY_WEIGHT=1)");
            }
            on
        })
}

/// The program it stands in for (`title::CODE`), and that program with the weight: without and with the near street's surfaces.
pub(super) const OF: usize = 6;
pub(super) static CODE: [&[u8]; 2] = [include_bytes!(concat!(env!("OUT_DIR"), "/cache_add_title_weight.dxil")), include_bytes!(concat!(env!("OUT_DIR"), "/cache_add_street_weight.dxil"))];

/// The exposure as the title's filter names it: a picture of one texel of four floats, of which it takes the first.
const EXPOSURE: Place = Place(0, 80, Kind::Read, 0, 0, "exposure for its probes' filter");
pub(super) const FORMAT: DXGI_FORMAT = DXGI_FORMAT_R32G32B32A32_FLOAT;
/// Its slot in the trace's table: t5, a null view without it.
pub(super) const SLOT: u32 = 2;

fn fits(d: &D3D12_RESOURCE_DESC) -> bool {
    d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && (d.Width, d.Height, d.DepthOrArraySize, d.SampleDesc.Count) == (1, 1, 1, 1)
        && matches!(d.Format, FORMAT | DXGI_FORMAT_R32G32B32A32_TYPELESS)
}

/// The picture among the views of the filter's dispatch; none without the switch, or, with a word in the log, where it is not what it was.
pub(super) fn picture(views: &Views) -> Option<Arc<crate::resource::HostTexture>> {
    if !on() {
        return None;
    }
    static GONE: Missing = Missing::new();
    let had = places::picture_at(views, &EXPOSURE);
    let had = GONE.or_say(had, &EXPOSURE, "ray weight", "every ray counts the same there")?;
    // SAFETY: a live resource.
    let d = unsafe { had.texture.GetDesc() };
    if !fits(&d) {
        GONE.say("ray weight", &format!("{} ({} x {}, format {})", EXPOSURE.5, d.Width, d.Height, d.Format.0), "every ray counts the same there");
        return None;
    }
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| tracing::info!(format = d.Format.0, "ray weight: the exposure of the title's filter is found and bound"));
    Some(had)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_filters_own_picture_is_taken() {
        // As `CS_ScreenProbes_RadianceSpatialFilter` lists it.
        assert_eq!((EXPOSURE.0, EXPOSURE.1, EXPOSURE.2), (0, 80, Kind::Read));
        let buffer = |written, slot, entry| [("compute", slot, entry, places::tests::placed(written, 1 << 20, 4, 16))];
        assert_eq!(view_at(&buffer(true, 0, 80), &EXPOSURE).map(|_| ()), Err(places::Wrong::Kind), "one that is written");
        assert_eq!(places::picture_at(&buffer(false, 1, 80), &EXPOSURE).map(|_| ()), Err(places::Wrong::NotBound), "the other table's");
        assert_eq!(places::picture_at(&buffer(false, 0, 81), &EXPOSURE).map(|_| ()), Err(places::Wrong::NotBound), "the next entry");
        assert_eq!(places::picture_at(&buffer(false, 0, 80), &EXPOSURE).map(|_| ()), Err(places::Wrong::NoCopy), "a buffer");
        let one = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 1,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: FORMAT,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        assert!(fits(&one) && fits(&D3D12_RESOURCE_DESC { Format: DXGI_FORMAT_R32G32B32A32_TYPELESS, ..one }));
        for other in [D3D12_RESOURCE_DESC { Width: 2, ..one }, D3D12_RESOURCE_DESC { Format: DXGI_FORMAT_R32_FLOAT, ..one }, D3D12_RESOURCE_DESC { Format: DXGI_FORMAT_R16G16B16A16_FLOAT, ..one }, D3D12_RESOURCE_DESC { DepthOrArraySize: 6, ..one }] {
            assert!(!fits(&other), "another width of a texel, or more than one");
        }
    }
    /// The program with the weight is another than the one it stands in for. (Which of them a
    /// run has is `LARP_LIGHT_RAYS`'s, and settled with the host device: a test beside this one may have made that.)
    #[test]
    fn it_is_a_program_of_its_own() {
        assert!(CODE[0].is_empty() || CODE[0] != title::CODE[OF]);
        assert!(CODE[1].is_empty() || CODE[1] != CODE[0]);
        assert!([title::CODE[OF], CODE[0]].contains(&title::code(OF, false)));
        assert!(picture(&[]).is_none());
    }
}
