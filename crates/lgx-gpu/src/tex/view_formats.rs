//! Which formats a card image is viewed in, told to the driver when the image is made (`LGX_IMAGE_FORMATS=1`, off by
//! default). An image that may be viewed in any format, blocks as texels included, is one the driver must keep readable
//! in all of them, which can cost its compression. With the switch each image names the few formats it can have, one
//! that has no other is not mutable at all, and a view in a format outside the list is refused, never made.
//!
//! **Where a view's format comes from** (all of them made by `CardImage::view`):
//! - the title's texture and unordered access views (`desc::create::srv_key`, `uav_key`) and targets (`desc::views`): any
//!   of the texture's DXGI family, the sRGB or UNORM of a pair among them; and shared exponents over an R32_UINT texture;
//! - placed views and streamed textures: as those, through the same keys. A placed view may stand on an image the card
//!   writes with any other format of the same texel size (`obj::resource::stands_for`): of those only the family is
//!   listed, and the log says which others came ([`outside`], with the switch off too);
//! - the colour twins of depth textures (`tex::twins::Twins::of_view`): of the twin's family;
//! - depth images: their own format alone, whatever the title names.
//!
//! Nothing views blocks as texels: copies between the two are image copies, which need no such view.
//!
//! **Float targets** (`LGX_FLOAT_LISTS=1`, off by default, with the switch above or without it). AMD's driver before RDNA 3
//! compresses no image whose list has both floats and other numbers. So a target the title makes in a typed float format is
//! made for that format alone ([`short`]). A view in another one is refused and said, and the next image of the kind is made
//! as without the switch ([`asked`]).

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use ash::vk;
use ash::vk::Format as F;
use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DESC;

const FAMILIES: &[&[F]] = &[
    &[F::R32G32B32A32_SFLOAT, F::R32G32B32A32_UINT, F::R32G32B32A32_SINT],
    &[F::R32G32B32_SFLOAT, F::R32G32B32_UINT, F::R32G32B32_SINT],
    &[F::R16G16B16A16_SFLOAT, F::R16G16B16A16_UNORM, F::R16G16B16A16_UINT, F::R16G16B16A16_SNORM, F::R16G16B16A16_SINT],
    &[F::R32G32_SFLOAT, F::R32G32_UINT, F::R32G32_SINT],
    &[F::A2B10G10R10_UNORM_PACK32, F::A2B10G10R10_UINT_PACK32],
    &[F::R8G8B8A8_UNORM, F::R8G8B8A8_SRGB, F::R8G8B8A8_UINT, F::R8G8B8A8_SNORM, F::R8G8B8A8_SINT],
    &[F::R16G16_SFLOAT, F::R16G16_UNORM, F::R16G16_UINT, F::R16G16_SNORM, F::R16G16_SINT],
    &[F::R32_SFLOAT, F::R32_UINT, F::R32_SINT, F::E5B9G9R9_UFLOAT_PACK32],
    &[F::R8G8_UNORM, F::R8G8_UINT, F::R8G8_SNORM, F::R8G8_SINT],
    &[F::R16_SFLOAT, F::R16_UNORM, F::R16_UINT, F::R16_SNORM, F::R16_SINT],
    &[F::R8_UNORM, F::R8_UINT, F::R8_SNORM, F::R8_SINT],
    &[F::B8G8R8A8_UNORM, F::B8G8R8A8_SRGB],
    &[F::BC1_RGBA_UNORM_BLOCK, F::BC1_RGBA_SRGB_BLOCK],
    &[F::BC2_UNORM_BLOCK, F::BC2_SRGB_BLOCK],
    &[F::BC3_UNORM_BLOCK, F::BC3_SRGB_BLOCK],
    &[F::BC4_UNORM_BLOCK, F::BC4_SNORM_BLOCK],
    &[F::BC5_UNORM_BLOCK, F::BC5_SNORM_BLOCK],
    &[F::BC6H_UFLOAT_BLOCK, F::BC6H_SFLOAT_BLOCK],
    &[F::BC7_UNORM_BLOCK, F::BC7_SRGB_BLOCK],
];

pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on("LGX_IMAGE_FORMATS"))
}

pub fn floats_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on("LGX_FLOAT_LISTS"))
}

/// What a texture is, its size aside: a change of the resolution keeps it. Dimension, format, flags, mips, slices.
type Kind = (i32, i32, i32, u16, u16);

fn kind(desc: &D3D12_RESOURCE_DESC) -> Kind {
    (desc.Dimension.0, desc.Format.0, desc.Flags.0, desc.MipLevels, desc.DepthOrArraySize)
}

/// The kinds of float targets that a view in another format was asked of.
static ASKED: Mutex<Option<HashSet<Kind>>> = Mutex::new(None);

/// Whether title texture `desc`, used as `usage`, is to be made for views in its own format alone: a target in a typed
/// float format, unless a view in another was asked of its kind before. `features`: what the card does with the format.
pub fn short(desc: &D3D12_RESOURCE_DESC, usage: vk::ImageUsageFlags, features: impl FnOnce() -> vk::FormatFeatureFlags) -> bool {
    use vk::{FormatFeatureFlags as Has, ImageUsageFlags as U};
    // (Typeless ones are made to be viewed as something else; R32_FLOAT that programs write is also viewed as R32_UINT,
    // for atomics.)
    let float = matches!(desc.Format.0, 2 | 10 | 16 | 26 | 34 | 54) || desc.Format.0 == 41 && !usage.contains(U::STORAGE);
    if !float || !usage.contains(U::COLOR_ATTACHMENT) {
        return false;
    }
    let mut needs = Has::COLOR_ATTACHMENT;
    if usage.contains(U::STORAGE) {
        needs |= Has::STORAGE_IMAGE;
    }
    features().contains(needs) && !ASKED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|k| k.contains(&kind(desc)))
}

/// A view in `view` was asked of `desc`, made for `format` alone, and is refused: said once for each kind and format. The
/// next image of the kind is made as without the switch, if such a one has the view.
pub fn asked(desc: &D3D12_RESOURCE_DESC, format: F, view: F) {
    let next = !on() || allows(format, view);
    if next {
        ASKED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(kind(desc));
    }
    static SEEN: Mutex<Option<HashSet<(Kind, F)>>> = Mutex::new(None);
    if SEEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert((kind(desc), view)) {
        tracing::warn!(?format, ?view, kind = ?kind(desc), width = desc.Width, height = desc.Height, next, "lgx tex: a view in another format of a target made for its float format alone; refused (next: the next such target has it)");
    }
}

/// The formats an image of `format` may be viewed in, its own among them; empty: its own alone.
fn of(format: F) -> &'static [F] {
    FAMILIES.iter().find(|family| family.contains(&format)).copied().unwrap_or(&[])
}

pub fn allows(format: F, view: F) -> bool {
    format == view || of(format).contains(&view)
}

/// The creation flags that go with the view formats of an image of `format` used as `usage`, and the formats to list
/// (empty: none, it is not mutable). `features`: what the card does with the format itself. `None`: it is to be used as
/// the format cannot be, and no other format is known that can.
pub fn creation(format: F, usage: vk::ImageUsageFlags, features: vk::FormatFeatureFlags) -> Option<(vk::ImageCreateFlags, &'static [F])> {
    let lacks = |u, f| usage.contains(u) && !features.contains(f);
    let extended = lacks(vk::ImageUsageFlags::STORAGE, vk::FormatFeatureFlags::STORAGE_IMAGE) || lacks(vk::ImageUsageFlags::COLOR_ATTACHMENT, vk::FormatFeatureFlags::COLOR_ATTACHMENT);
    let list = of(format);
    match (list.is_empty(), extended) {
        (true, true) => None,
        (true, false) => Some((vk::ImageCreateFlags::empty(), list)),
        (false, true) => Some((vk::ImageCreateFlags::MUTABLE_FORMAT | vk::ImageCreateFlags::EXTENDED_USAGE, list)),
        (false, false) => Some((vk::ImageCreateFlags::MUTABLE_FORMAT, list)),
    }
}

/// A view in `view` of an image of `format`, outside its list, was asked for: said once for each such pair.
pub fn outside(format: F, view: F, refused: bool) {
    static SEEN: Mutex<Option<HashSet<(F, F)>>> = Mutex::new(None);
    let new = SEEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert((format, view));
    if new {
        tracing::warn!(?format, ?view, refused, "lgx tex: a view in a format that is not in the image's list");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tex::formats::typeless;
    use crate::tex::image::{CardImage, ViewKey, is_depth, vk_format};
    use crate::tex::on_card::{Card, UNORDERED};
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    #[test]
    fn every_view_within_a_dxgi_family_is_listed() {
        let known = |f: &i32| vk_format(*f as u32) != F::UNDEFINED && !is_depth(vk_format(*f as u32));
        let mut pairs = 0;
        for a in (1..=120).filter(known) {
            for b in (1..=120).filter(known) {
                if a == b || typeless(DXGI_FORMAT(a)).is_some_and(|t| typeless(DXGI_FORMAT(b)) == Some(t)) {
                    assert!(allows(vk_format(a as u32), vk_format(b as u32)), "{a} viewed as {b}");
                    pairs += 1;
                }
            }
        }
        assert!(pairs > 200, "{pairs}");
        // Shared exponents over R32_UINT; the alpha-only format, an R8 image.
        assert!(allows(vk_format(42), vk_format(67)) && allows(vk_format(60), vk_format(65)));
    }

    #[test]
    fn the_twins_views_are_listed_and_a_format_has_one_family() {
        for (twin, views) in [(F::R16_UNORM, &[F::R16_UINT, F::R16_SINT, F::R16_SNORM, F::R16_SFLOAT][..]), (F::R32_SFLOAT, &[F::R32_UINT, F::R32_SINT][..])] {
            assert!(views.iter().all(|&v| allows(twin, v)), "{twin:?}");
        }
        for f in FAMILIES.iter().copied().flatten() {
            assert_eq!(FAMILIES.iter().filter(|family| family.contains(f)).count(), 1, "{f:?}");
        }
        assert!(!allows(F::R8G8B8A8_UNORM, F::R32_UINT) && !allows(F::BC1_RGBA_UNORM_BLOCK, F::R32G32_UINT));
    }

    #[test]
    fn flags_are_set_only_where_a_view_or_a_use_needs_them() {
        use vk::{FormatFeatureFlags as Has, ImageCreateFlags as C, ImageUsageFlags as U};
        let all = Has::STORAGE_IMAGE | Has::COLOR_ATTACHMENT;
        let flags = |f, usage, has| creation(f, usage, has).map(|(flags, list)| (flags, list.len()));
        assert_eq!(flags(F::B10G11R11_UFLOAT_PACK32, U::STORAGE | U::COLOR_ATTACHMENT, all), Some((C::empty(), 0)));
        assert_eq!(flags(F::D32_SFLOAT, U::DEPTH_STENCIL_ATTACHMENT, Has::empty()), Some((C::empty(), 0)));
        assert_eq!(flags(F::BC7_UNORM_BLOCK, U::SAMPLED, Has::empty()), Some((C::MUTABLE_FORMAT, 2)));
        assert_eq!(flags(F::R8G8B8A8_UNORM, U::STORAGE, all), Some((C::MUTABLE_FORMAT, 5)));
        assert_eq!(flags(F::R8G8B8A8_SRGB, U::STORAGE, Has::COLOR_ATTACHMENT), Some((C::MUTABLE_FORMAT | C::EXTENDED_USAGE, 5)));
        assert_eq!(flags(F::R5G6B5_UNORM_PACK16, U::STORAGE, Has::COLOR_ATTACHMENT), None);
    }

    fn target(format: DXGI_FORMAT, flags: i32, slices: u16) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 16,
            Height: 16,
            DepthOrArraySize: slices,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAGS(flags),
            ..Default::default()
        }
    }

    #[test]
    fn float_targets_are_for_their_format_until_another_is_asked_for() {
        use vk::{FormatFeatureFlags as Has, ImageUsageFlags as U};
        let all = Has::STORAGE_IMAGE | Has::COLOR_ATTACHMENT;
        let (draw, both) = (U::SAMPLED | U::COLOR_ATTACHMENT, U::SAMPLED | U::COLOR_ATTACHMENT | U::STORAGE);
        // (Slices no other test has: what was asked for is kept for the process.)
        let of = |format, usage, has| short(&target(format, 1, 7), usage, || has);
        for f in [DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R11G11B10_FLOAT, DXGI_FORMAT_R16_FLOAT, DXGI_FORMAT_R16G16_FLOAT] {
            assert!(of(f, draw, all) && of(f, both, all), "{f:?}");
            assert!(!of(f, U::SAMPLED | U::STORAGE, all), "{f:?}: no target");
            assert!(!of(f, both, Has::COLOR_ATTACHMENT), "{f:?}: a use the format cannot have");
        }
        assert!(of(DXGI_FORMAT_R32_FLOAT, draw, all) && !of(DXGI_FORMAT_R32_FLOAT, both, all), "atomics");
        for f in [DXGI_FORMAT_R16G16B16A16_TYPELESS, DXGI_FORMAT_R16G16B16A16_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R32_UINT] {
            assert!(!of(f, draw, all), "{f:?}");
        }
        let mut one = target(DXGI_FORMAT_R16G16B16A16_FLOAT, 1, 7);
        asked(&one, F::R16G16B16A16_SFLOAT, F::R16G16B16A16_UINT);
        one.Width = 2560;
        assert!(!short(&one, draw, || all), "of another size too");
        assert!(short(&target(DXGI_FORMAT_R16G16B16A16_FLOAT, 1, 6), draw, || all), "another kind");
    }

    /// A view in a format that is not a float is refused of the first such image, and made of the next.
    #[test]
    fn the_next_float_target_has_the_view_that_was_refused() {
        let Some(_card) = Card::get() else { return };
        let desc = target(DXGI_FORMAT_R16G16B16A16_FLOAT, 1, 5);
        let key = |format| ViewKey { format, view_type: vk::ImageViewType::TYPE_2D, mip: 0, mips: 1, layer: 0, layers: 1, depth_only: true, stencil: false };
        let first = CardImage::of_floats(&desc).unwrap();
        assert!(first.view(key(F::R16G16B16A16_SFLOAT)).is_some() && first.view(key(F::UNDEFINED)).is_some());
        assert_eq!(first.view(key(F::R16G16B16A16_UINT)), None);
        let next = CardImage::of_floats(&desc).unwrap();
        assert!(next.view(key(F::R16G16B16A16_UINT)).is_some() && next.view(key(F::UNDEFINED)).is_some());
    }

    /// An sRGB texture made with its list: stored to as UNORM and read as sRGB; a view outside the list is not made.
    #[test]
    fn a_listed_image_is_viewed_in_its_formats_and_no_other() {
        let Some(card) = Card::get() else { return };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 16,
            Height: 16,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAGS(UNORDERED),
            ..Default::default()
        };
        let img = CardImage::listed(&desc).unwrap();
        let key = |format| ViewKey { format, view_type: vk::ImageViewType::TYPE_2D, mip: 0, mips: 1, layer: 0, layers: 1, depth_only: true, stencil: false };
        assert_eq!(img.view(key(F::R32_UINT)), None);
        let (unorm, srgb) = (img.view(key(F::R8G8B8A8_UNORM)).unwrap(), img.view(key(F::UNDEFINED)).unwrap());
        let none = lgx_vk::HostBuffer::new(&card.host.dev, 64, vk::BufferUsageFlags::STORAGE_BUFFER, false).unwrap();
        let src = "#version 460\nlayout(local_size_x = 1) in;\nlayout(set = 0, binding = 1) uniform writeonly image2D u;\nvoid main() { imageStore(u, ivec2(gl_GlobalInvocationID.xy), vec4(0.5, 0.0, 1.0, 0.5)); }\n";
        card.run(|cb| card.compute(cb, src, vk::ImageView::null(), unorm, &none, [16, 16]));
        for t in card.texels(srgb, false, [16, 16]) {
            let [r, g, b, a] = t.map(f32::from_bits);
            assert!((r - 0.215).abs() < 0.01 && g == 0.0 && b == 1.0 && (a - 0.5).abs() < 0.01, "{r} {g} {b} {a}");
        }
    }
}
