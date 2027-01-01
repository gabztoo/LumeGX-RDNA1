//! The title's lit picture, made sound for an upscaler that builds on what it gave before: one texel that is no number would
//! spread there from frame to frame. (XeSS off Intel's own cards does so; the D3D12 side has the same program.)
//!
//! After a change of the program, here: `glslc --target-env=vulkan1.3 -O -o heal.spv heal.comp`; then `SOURCE` below.

use std::sync::{Arc, Mutex, OnceLock};

use ash::vk;

use crate::host::Host;
use crate::tex::CardImage;

use super::pass::{self, Pass, Work};

const CODE: &[u8] = include_bytes!("heal.spv");

/// A picture of ours and what makes it from `colour`.
pub fn heal(host: &Host, colour: &CardImage) -> Result<(Arc<CardImage>, Work), &'static str> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    static HEALED: Mutex<Option<Arc<CardImage>>> = Mutex::new(None);
    let ours = pass::halves(&HEALED, colour.extent, "the upscaler gets the picture without texels that are no numbers (LARP_XESS_SANITIZE)")?;
    let work = Work::sampling(host, &PASS, CODE, [(colour, vk::Format::UNDEFINED), (&ours, vk::Format::UNDEFINED)])?;
    Ok((ours, work))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tex::on_card::Card;
    use lgx_vk::HostBuffer;

    #[test]
    fn the_compiled_program_is_the_source() {
        const SOURCE: u64 = 0x30fc_e720_cb71_8a15;
        let src = include_str!("heal.comp").replace("\r\n", "\n");
        assert_eq!(lgx_vk::pipeline::fnv(&[src.as_bytes()]), SOURCE, "compile the program again (the head says how), then set SOURCE");
    }

    #[test]
    fn what_is_no_number_becomes_its_neighbours_mean() {
        let Some(card) = Card::get() else { return };
        let size = [32u32, 16];
        static FROM: Mutex<Option<Arc<CardImage>>> = Mutex::new(None);
        let from = pass::halves(&FROM, vk::Extent3D { width: size[0], height: size[1], depth: 1 }, "a test's picture").unwrap();
        // Two everywhere; at (8, 8) no number, at (16, 8) infinite, at (24, 8) negative, at (4, 4) far too bright.
        let fill = "#version 460\nlayout(local_size_x = 1) in;\nlayout(set = 0, binding = 1, rgba16f) uniform image2D u;\nvoid main() { ivec2 at = ivec2(gl_GlobalInvocationID.xy); vec4 c = vec4(2.0, 2.0, 2.0, 1.0); if (at == ivec2(8)) c.r = uintBitsToFloat(0x7FC00000u); if (at == ivec2(16, 8)) c.g = uintBitsToFloat(0x7F800000u); if (at == ivec2(24, 8)) c.b = -5.0; if (at == ivec2(4)) c.rgb = vec3(4096.0, 2048.0, 0.0); imageStore(u, at, c); }\n";
        let out = HostBuffer::new(&card.host.dev, 64, vk::BufferUsageFlags::STORAGE_BUFFER, false).unwrap();
        let (healed, work) = heal(card.host, &from).unwrap();
        card.run(|cb| {
            card.compute(cb, fill, vk::ImageView::null(), from.whole_view(vk::Format::UNDEFINED, false).unwrap(), &out, size);
            work.record(card.host, cb);
            crate::tex::image::full_barrier(&card.host.dev.raw, cb);
        });
        for (i, t) in card.texels(healed.whole_view(vk::Format::UNDEFINED, false).unwrap(), false, size).iter().enumerate() {
            let got = [0, 1, 2].map(|c| f32::from_bits(t[c]));
            assert_eq!(got, if i == 4 * 32 + 4 { [1024.0, 512.0, 0.0] } else { [2.0; 3] }, "texel {i}");
        }
    }
}
