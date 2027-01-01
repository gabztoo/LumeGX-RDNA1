//! An output in the format with one exponent for three colours (R9G9B9E5), which the title gives its upscaler. Cards
//! before RDNA 2 cannot store to it: what a library writes through a view of it is lost, and the picture is black. So
//! the library gets a picture of ours in halves, and a program packs that into the title's, whose words can be stored
//! to.
//!
//! After a change of the program, here: `glslc --target-env=vulkan1.3 -O -o shared_exponent.spv shared_exponent.comp`;
//! then `SOURCE` below.

use std::sync::{Arc, Mutex, OnceLock};

use ash::vk;

use crate::host::Host;
use crate::tex::CardImage;

use super::pass::{self, Pass, Work};

const CODE: &[u8] = include_bytes!("shared_exponent.spv");

/// Whether `img` is in that format and the card cannot store to it.
pub fn needed(host: &Host, img: &CardImage) -> bool {
    const FORMAT: vk::Format = vk::Format::E5B9G9R9_UFLOAT_PACK32;
    // SAFETY: a query of the device's own card.
    img.format == FORMAT && !unsafe { host.dev.instance.get_physical_device_format_properties(host.dev.pd, FORMAT) }.optimal_tiling_features.contains(vk::FormatFeatureFlags::STORAGE_IMAGE)
}

static PASS: OnceLock<Option<Pass>> = OnceLock::new();
static HALVES: Mutex<Option<Arc<CardImage>>> = Mutex::new(None);

/// The picture in halves for an output of `extent`.
pub fn halves(extent: vk::Extent3D) -> Result<Arc<CardImage>, &'static str> {
    pass::halves(&HALVES, extent, "the upscaler writes a picture of ours, which is packed into the title's (its format cannot be stored to on this card)")
}

/// What packs `from` into `to`, one of the title's.
pub fn pack(host: &Host, from: &CardImage, to: &CardImage) -> Result<Work, &'static str> {
    Work::new(host, &PASS, CODE, [(from, vk::Format::UNDEFINED), (to, vk::Format::R32_UINT)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tex::on_card::{Card, UNORDERED};
    use lgx_vk::HostBuffer;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

    #[test]
    fn the_compiled_program_is_the_source() {
        const SOURCE: u64 = 0xb0da_48b2_35cb_fa41;
        let src = include_str!("shared_exponent.comp").replace("\r\n", "\n");
        assert_eq!(lgx_vk::pipeline::fnv(&[src.as_bytes()]), SOURCE, "compile the program again (the head says how), then set SOURCE");
    }

    #[test]
    fn a_picture_in_halves_is_packed_to_the_nearest() {
        let Some(card) = Card::get() else { return };
        let size = [64u32, 24];
        let extent = vk::Extent3D { width: size[0], height: size[1], depth: 1 };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 64,
            Height: 24,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT(67),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAGS(UNORDERED),
            ..Default::default()
        };
        let (from, to) = (halves(extent).unwrap(), CardImage::new(&desc).unwrap());
        let pack = pack(card.host, &from, &to).unwrap();
        // Powers of two from 2^-20 to 2^16 and values just below them, the last rows with no numbers, infinities and negatives.
        let fill = "#version 460\nlayout(local_size_x = 1) in;\nlayout(set = 0, binding = 1, rgba16f) uniform image2D u;\nvoid main() { ivec2 at = ivec2(gl_GlobalInvocationID.xy); float v = exp2(float(at.x) * 0.5625 - 20.0) * (1.0 - float(at.y) / 4096.0); vec4 c = vec4(v, v * 0.5, v * 0.0123, 1.0); if (at.y == 21) c.r = uintBitsToFloat(0x7FC00000u); if (at.y == 22) c.g = uintBitsToFloat(0x7F800000u); if (at.y == 23) c.b = -v; imageStore(u, at, c); }\n";
        let out = HostBuffer::new(&card.host.dev, 64, vk::BufferUsageFlags::STORAGE_BUFFER, false).unwrap();
        let halves_view = from.whole_view(vk::Format::UNDEFINED, false).unwrap();
        card.run(|cb| {
            card.compute(cb, fill, vk::ImageView::null(), halves_view, &out, size);
            pack.record(card.host, cb);
            crate::tex::image::full_barrier(&card.host.dev.raw, cb);
        });
        let (given, got) = (card.texels(halves_view, false, size), card.texels(to.whole_view(vk::Format::UNDEFINED, false).unwrap(), false, size));
        for (i, (given, got)) in given.iter().zip(&got).enumerate() {
            let [given, got] = [given, got].map(|t| std::array::from_fn::<f32, 3, _>(|c| f32::from_bits(t[c])));
            let want = given.map(|v| if v.is_nan() { 0.0 } else { v.clamp(0.0, 65408.0) });
            let step = (want.iter().fold(0f32, |a, &b| a.max(b)).max(2f32.powi(-16)).log2().floor() - 8.0).exp2();
            for c in 0..3 {
                assert!((got[c] - want[c]).abs() <= step * 0.51, "texel {i}, colour {c}: {got:?} for {want:?}");
            }
        }
    }
}
