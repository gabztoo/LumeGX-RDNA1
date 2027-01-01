//! FSR and XeSS on the Vulkan layer (`LGX_FSR`, `LGX_XESS`): the title's FidelityFX calls go to `larp_gpu::dlss`, and on to
//! `larp_gpu::fsr` or `larp_gpu::xess`, as with D3D12, and AMD's runtime for Vulkan, or one in its place, or Intel's records
//! into the layer's command buffers (`lgx_gpu::rec::foreign`).

use std::sync::Arc;

use larp_gpu::ffx::{self, Resource, ResourceDescription};
use larp_gpu::fsrfg_vulkan as generation;
use larp_gpu::{dlss, dlssfg, xess};
use lgx_gpu::obj::present::between;
use lgx_gpu::rec::foreign::{self, Texture, Viewed};

const FSR: &str = "LGX_FSR";
const XESS: &str = "LGX_XESS";

/// Readies the upscalers that are to answer on this layer, each where its library is there: which, its name, and the line to
/// print or why it is not there.
pub fn readied() -> Vec<(u32, &'static str, Result<String, String>)> {
    let mut all = Vec::new();
    if larp_core::switch::on(FSR) {
        all.push((dlss::FSR, "FSR", prepare()));
    }
    if larp_core::switch::on(XESS) {
        all.push((dlss::XESS, "XeSS", xess::prepare()));
    }
    all
}

/// Says that the run is on this layer, once its device is made and before the settings are read: what they ask for is looked
/// at there, and would else be readied for D3D12.
pub fn announce() {
    ffx::on_vulkan(ffx::Vulkan { device: foreign::device, record, later: foreign::later, upscaled });
    if larp_core::switch::on(XESS) {
        xess::vulkan::on(xess::vulkan::Layer { device: foreign::handles, record: record_viewed, later: foreign::later, alone: foreign::alone });
    }
}

/// Loads AMD's runtime for the layer's device. Ok: the line to print; Err: why there is none.
pub fn prepare() -> Result<String, String> {
    announce();
    larp_gpu::fsr::prepare()
}

const GENERATION: &str = "LGX_FSR_FG";

/// Both generators take the title's camera. FSR also needs AMD's library.
pub fn prepare_generation(camera: impl FnOnce() -> Result<(), String>) -> Result<String, String> {
    let camera = camera();
    let folder = std::env::var(GENERATION).ok().map(|f| f.trim().to_owned()).filter(|f| !f.is_empty());
    let line = camera.clone().and_then(|()| folder.ok_or_else(|| format!("AMD's library for it is not there ({})", generation::LIBRARY)))
        .and_then(|folder| generation::prepare(&folder));
    dlssfg::found_on_vulkan(camera.clone(), line.as_ref().map(drop).map_err(Clone::clone));
    camera?;
    between::offer(between::Offer {
        make,
        asked: || dlssfg::asked_on_vulkan().map(|(g, n)| (if g == dlssfg::Generator::Mvfg { between::Kind::Mvfg } else { between::Kind::Fsr }, n)),
        plan: |kind| Box::new(dlssfg::plan_on_vulkan(generator(kind))),
        extra: |kind, n| dlssfg::extra_on_vulkan(generator(kind), n),
        gave_up: |kind, why| dlssfg::gave_up_on_vulkan(generator(kind), why),
    });
    Ok(match line {
        Ok(line) => format!("MVFG and {line}"),
        Err(why) => format!("MVFG (without FSR: {why})"),
    })
}

fn generator(kind: between::Kind) -> dlssfg::Generator {
    match kind {
        between::Kind::Fsr => dlssfg::Generator::Fsr,
        between::Kind::Mvfg => dlssfg::Generator::Mvfg,
    }
}

fn upscaled(title_list: usize, depth_and_vectors: [usize; 2], told: &dyn Fn() -> generation::Told) {
    if between::on() {
        let told = told();
        // (None through a scope, whose cross is in neither depth nor motion: as with D3D12. What follows one starts anew.)
        if dlssfg::asked_on_vulkan().is_some_and(|(g, _)| g == dlssfg::Generator::Mvfg) && larp_gpu::fgscope::held(told.fov) {
            between::forget(title_list);
            return;
        }
        between::upscaled(title_list, depth_and_vectors, Arc::new(told), told.reset);
    }
}

/// A generator for pictures like `picture`.
pub fn make(kind: between::Kind, picture: &Texture, told: &between::Told) -> Result<Box<dyn between::Generator>, String> {
    if kind == between::Kind::Mvfg {
        return super::mvfg::make(picture, told);
    }
    let told = told.downcast_ref().ok_or("the frame's values are not FSR's")?;
    let made = generation::Generator::make(&resource(picture, false).ok_or("no name for the picture's format")?, told)?;
    tracing::info!(version = %made.version, mib = made.memory >> 20, picture = ?picture.extent, "FSR frame generation: made, one picture to each of the title's");
    Ok(Box::new(Amds(made)))
}

/// AMD's generator, as the layer's present uses it.
struct Amds(generation::Generator);

impl between::Generator for Amds {
    fn takes(&self, picture: &Texture, told: &between::Told) -> bool {
        told.downcast_ref().is_some_and(|told| resource(picture, false).is_some_and(|p| self.0.takes(&p, told)))
    }

    fn generate(&mut self, commands: *mut std::ffi::c_void, t: &between::Textures, told: &between::Told, _moments: &[f32], reset: bool) -> Result<(), String> {
        let told = told.downcast_ref().ok_or("the frame's values are not FSR's")?;
        let name = |t: &Viewed, written| resource(&t.texture, written).ok_or("a texture in a format AMD's library has no name for");
        let textures = [name(&t.depth, false)?, name(&t.vectors, false)?, name(&t.picture, false)?, name(t.outputs.first().ok_or("no texture for the picture")?, true)?];
        // SAFETY: the present's recording command buffer, outside a pass and between full barriers; the layer keeps the
        // textures until the card is done with it, in the GENERAL layout that both states are.
        unsafe { self.0.generate(commands, told, textures, reset) }
    }
}

/// The place of the output among the textures of a dispatch.
const OUTPUT: usize = 6;

fn record(title_list: usize, textures: &[usize; 7], call: &mut dyn FnMut(*mut std::ffi::c_void, &[Resource; 7])) -> Result<(), &'static str> {
    foreign::record(title_list, textures, OUTPUT, |commands, images| {
        let mut named = [Resource::NONE; 7];
        for (i, (to, image)) in named.iter_mut().zip(&images).enumerate() {
            *to = image.as_ref().and_then(|t| resource(t, i == OUTPUT)).unwrap_or(Resource::NONE);
        }
        call(commands, &named);
    })
}

fn record_viewed(title_list: usize, textures: &[usize; 4], healed: bool, call: &mut dyn FnMut(*mut std::ffi::c_void, &xess::vulkan::Views)) -> Result<(), &'static str> {
    foreign::record_viewed(title_list, textures, healed, |commands, all| call(commands, &all.map(|v| view(&v))))
}

/// A view as Intel's runtime takes it.
pub fn view(v: &Viewed) -> xess::vulkan::View {
    // `VkImageAspectFlagBits`: a depth texture's view is of the depth alone.
    let aspect = if v.texture.depth { 2 } else { 1 };
    xess::vulkan::View { view: v.view, image: v.texture.image, range: [aspect, 0, 1, 0, 1], format: v.texture.format, extent: v.texture.extent }
}

/// `t` as AMD's runtime takes it. `None`: in a format it has no name for.
pub fn resource(t: &Texture, written: bool) -> Option<Resource> {
    // `FfxApiResourceUsage`, `FfxApiResourceState`. All the layer's images are in the GENERAL layout, which both states are.
    const UAV: u32 = 1 << 1;
    const DEPTH: u32 = 1 << 2;
    const STENCIL: u32 = 1 << 5;
    const COMMON: u32 = 1 << 0;
    let usage = [(written, UAV), (t.depth, DEPTH), (t.stencil, STENCIL)].into_iter().filter(|u| u.0).fold(0, |all, u| all | u.1);
    Some(Resource {
        resource: t.image as *mut std::ffi::c_void,
        description: ResourceDescription {
            kind: match t.sides {
                1 => 1,
                3 => 4,
                _ => 2,
            },
            format: format(t.format)?,
            width: t.extent[0],
            height: t.extent[1],
            depth: t.layers,
            mip_count: t.mips,
            flags: 0,
            usage,
        },
        state: if written { ffx::STATE_UNORDERED_ACCESS } else { COMMON },
    })
}

/// A Vulkan format by its number, as `FfxApiSurfaceFormat` (`ffxApiGetSurfaceFormatVK`).
fn format(vk: i32) -> Option<u32> {
    Some(match vk {
        107 => 2,             // R32G32B32A32_UINT
        109 => 3,             // R32G32B32A32_SFLOAT
        97 => 4,              // R16G16B16A16_SFLOAT
        103 => 6,             // R32G32_SFLOAT
        13 => 7,              // R8_UINT
        98 => 8,              // R32_UINT
        37 => 10,             // R8G8B8A8_UNORM
        38 => 11,             // R8G8B8A8_SNORM
        43 => 12,             // R8G8B8A8_SRGB
        44 => 14,             // B8G8R8A8_UNORM
        50 => 15,             // B8G8R8A8_SRGB
        122 => 16,            // B10G11R11_UFLOAT_PACK32
        64 => 17,             // A2B10G10R10_UNORM_PACK32
        83 => 18,             // R16G16_SFLOAT
        81 => 19,             // R16G16_UINT
        82 => 20,             // R16G16_SINT
        76 => 21,             // R16_SFLOAT
        74 => 22,             // R16_UINT
        70 | 124 | 128 => 23, // R16_UNORM, D16_UNORM, D16_UNORM_S8_UINT
        71 => 24,             // R16_SNORM
        9 => 25,              // R8_UNORM
        16 => 26,             // R8G8_UNORM
        20 => 27,             // R8G8_UINT
        100 | 126 | 130 => 28, // R32_SFLOAT, D32_SFLOAT, D32_SFLOAT_S8_UINT
        123 => 29,            // E5B9G9R9_UFLOAT_PACK32
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texture(format: i32) -> Texture {
        Texture { image: 0x1234, format, extent: [1552, 864], layers: 1, mips: 1, sides: 2, depth: false, stencil: false }
    }

    #[test]
    fn textures_are_told_by_what_the_card_made() {
        let depth = resource(&Texture { depth: true, stencil: true, ..texture(130) }, false).unwrap();
        assert_eq!((depth.description.format, depth.description.usage, depth.state), (28, 0x24, 1));
        let output = resource(&texture(97), true).unwrap();
        assert_eq!((output.description.format, output.description.usage, output.state), (4, 2, ffx::STATE_UNORDERED_ACCESS));
        assert_eq!((output.resource as usize, output.description.width, output.description.height), (0x1234, 1552, 864));
        assert!(resource(&texture(131), false).is_none(), "a block format");
    }

    #[test]
    fn a_depth_texture_is_seen_by_its_depth_alone() {
        let seen = view(&Viewed { view: 0x77, texture: Texture { depth: true, stencil: true, ..texture(130) } });
        assert_eq!(seen, xess::vulkan::View { view: 0x77, image: 0x1234, range: [2, 0, 1, 0, 1], format: 130, extent: [1552, 864] });
        assert_eq!(view(&Viewed { view: 1, texture: texture(97) }).range, [1, 0, 1, 0, 1]);
    }

    /// The same numbers as the D3D12 side gives the same formats.
    #[test]
    fn formats_go_by_the_same_numbers_on_both_layers() {
        use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
        for dxgi in [2, 3, 10, 16, 24, 26, 28, 29, 31, 34, 41, 42, 49, 50, 54, 56, 57, 58, 61, 62, 67, 87, 91] {
            let card = lgx_gpu::tex::image::vk_format(dxgi).as_raw();
            assert_eq!(format(card), Some(ffx::surface_format(DXGI_FORMAT(dxgi as i32))), "DXGI format {dxgi}, on the card {card}");
        }
    }
}
