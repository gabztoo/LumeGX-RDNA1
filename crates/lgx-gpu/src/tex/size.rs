//! What a resource takes in title memory, as the console answers `GetResourceAllocationInfo` (device 0xc8, 0x360).
//!
//! The title places its resources in its own memory from these answers and checks them: its texture sizer 0x140343E80
//! asks with the alignment 4 KiB for textures of up to 512 KiB, keeps the answer only if 4 KiB comes back, and traps
//! when the size's high half is non-zero. So textures take the size and alignment of the console's layout library
//! (`larp_formats::texture`, which `xg_xs` serves the title too), with the mode the library picks when the
//! description leaves it open; buffers take their width, at 64 KiB.

use larp_formats::texture::{Dimension, Swizzle, Texture, TextureDesc};
use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DESC;

/// `D3D12_RESOURCE_ALLOCATION_INFO`: `size` `u64::MAX` for a description that cannot be sized.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AllocationInfo {
    pub size: u64,
    pub alignment: u64,
}

/// What D3D12 answers for a description it cannot size.
pub const UNSIZED: AllocationInfo = AllocationInfo { size: u64::MAX, alignment: 0 };

/// `D3D12_RESOURCE_ALLOCATION_INFO1`: where one resource goes in a run of them.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AllocationInfo1 {
    pub offset: u64,
    pub alignment: u64,
    pub size: u64,
}

const KIB_64: u64 = 64 << 10;
const MIB_4: u64 = 4 << 20;
const BUFFER: i32 = 1;
const TEXTURE_1D: i32 = 2;
const TEXTURE_2D: i32 = 3;
const TEXTURE_3D: i32 = 4;
const ROW_MAJOR: i32 = 1;
/// The console's layout field: `0x100 | swizzle mode`.
const SWIZZLED: i32 = 0x100;
const ALLOW_RENDER_TARGET: i32 = 1;
const ALLOW_DEPTH_STENCIL: i32 = 2;

/// The mode the console's library picks when the layout field is 0 (as `xg_xs`'s `XGSuggestSwizzleMode` here).
fn suggested(desc: &D3D12_RESOURCE_DESC) -> Swizzle {
    if desc.Dimension.0 == TEXTURE_1D {
        Swizzle::LINEAR
    } else if desc.Flags.0 & ALLOW_DEPTH_STENCIL != 0 {
        Swizzle::SW_64KB_Z_X
    } else if desc.Flags.0 & ALLOW_RENDER_TARGET != 0 {
        Swizzle::SW_64KB_R_X
    } else {
        Swizzle::SW_4KB_S
    }
}

/// The console layout of a texture description; `None` for a buffer or a description the library refuses.
pub fn texture(desc: &D3D12_RESOURCE_DESC) -> Option<Texture> {
    let dimension = match desc.Dimension.0 {
        TEXTURE_1D => Dimension::Tex1d,
        TEXTURE_2D => Dimension::Tex2d,
        TEXTURE_3D => Dimension::Tex3d,
        _ => return None,
    };
    let swizzle = match desc.Layout.0 {
        0 => suggested(desc),
        ROW_MAJOR => Swizzle::LINEAR,
        l if l & !0xff == SWIZZLED => Swizzle((l & 0xff) as u32),
        _ => return None,
    };
    Texture::new(&TextureDesc {
        dimension,
        width: u32::try_from(desc.Width).ok()?,
        height: desc.Height,
        depth_or_array: u32::from(desc.DepthOrArraySize),
        mips: u32::from(desc.MipLevels),
        format: desc.Format.0 as u32,
        samples: desc.SampleDesc.Count.max(1),
        swizzle,
    })
    .ok()
}

/// One resource's size and alignment; `None` when it cannot be sized.
pub fn one(desc: &D3D12_RESOURCE_DESC) -> Option<AllocationInfo> {
    let (size, alignment) = if desc.Dimension.0 == BUFFER {
        (desc.Width.max(1), desc.Alignment.max(KIB_64))
    } else {
        let t = texture(desc)?;
        let minimum = if desc.SampleDesc.Count > 1 { MIB_4.min(t.alignment.max(KIB_64)) } else { t.alignment };
        (t.size, desc.Alignment.max(minimum))
    };
    if size == 0 || !alignment.is_power_of_two() {
        return None;
    }
    let size = size.checked_next_multiple_of(if desc.Dimension.0 == BUFFER { KIB_64 } else { alignment })?;
    Some(AllocationInfo { size, alignment })
}

/// Resources placed one after another: the whole run, telling `each` where every one goes. One that cannot be sized
/// makes the whole answer [`UNSIZED`], as D3D12 does.
pub fn run<'a>(
    descs: impl IntoIterator<Item = &'a D3D12_RESOURCE_DESC>,
    mut each: impl FnMut(usize, AllocationInfo1),
) -> AllocationInfo {
    let mut total = AllocationInfo { size: 0, alignment: 0 };
    for (i, desc) in descs.into_iter().enumerate() {
        let Some(info) = one(desc) else {
            tracing::warn!(
                dimension = desc.Dimension.0, width = desc.Width, height = desc.Height,
                depth = desc.DepthOrArraySize, mips = desc.MipLevels, format = desc.Format.0,
                layout = format_args!("{:#x}", desc.Layout.0), flags = format_args!("{:#x}", desc.Flags.0),
                "lgx: a resource the console's layout cannot size"
            );
            each(i, AllocationInfo1 { offset: u64::MAX, alignment: 0, size: u64::MAX });
            return UNSIZED;
        };
        let offset = total.size.next_multiple_of(info.alignment);
        each(i, AllocationInfo1 { offset, alignment: info.alignment, size: info.size });
        total.size = offset + info.size;
        total.alignment = total.alignment.max(info.alignment);
    }
    // A run keeps its widest alignment, so one resource keeps its own (the title asks small textures at 4 KiB and
    // checks the answer); an empty run answers 64 KiB.
    if total.alignment == 0 {
        total.alignment = KIB_64;
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    fn tex2d(w: u64, h: u32, mips: u16, format: DXGI_FORMAT, alignment: u64, flags: i32) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Alignment: alignment,
            Width: w,
            Height: h,
            DepthOrArraySize: 1,
            MipLevels: mips,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT(0),
            Flags: D3D12_RESOURCE_FLAGS(flags),
        }
    }

    #[test]
    fn buffers_take_their_width_at_64_kib() {
        let b = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: 100_000,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        assert_eq!(one(&b), Some(AllocationInfo { size: 128 << 10, alignment: KIB_64 }));
    }

    #[test]
    fn textures_take_the_console_layout_and_fit_the_title_checks() {
        // A small texture asked at 4 KiB (as 0x140343E80 asks): 4 KiB standard mode, 4 KiB back.
        let small = tex2d(64, 64, 1, DXGI_FORMAT_R8G8B8A8_UNORM, 4096, 0);
        let info = one(&small).unwrap();
        assert_eq!(info.alignment, 4096);
        assert_eq!(info.size, 64 * 64 * 4);
        assert_eq!(info.size >> 32, 0);
        // The same as the library sizes it for the title.
        assert_eq!(info.size, texture(&small).unwrap().size.next_multiple_of(4096));
        assert_eq!(run([&small], |_, _| ()), info);
        // A render target: the 64 KiB XOR mode.
        let rt = tex2d(1920, 1080, 1, DXGI_FORMAT_R16G16B16A16_FLOAT, 0, ALLOW_RENDER_TARGET);
        let info = one(&rt).unwrap();
        assert_eq!(info.alignment, KIB_64);
        assert!(info.size >= 1920 * 1080 * 8 && info.size % KIB_64 == 0);
        // A full chain of a compressed texture.
        let bc = tex2d(2048, 2048, 0, DXGI_FORMAT_BC7_UNORM, 0, 0);
        let info = one(&bc).unwrap();
        assert!(info.size >= 2048 * 2048 && info.size < 2048 * 2048 * 2);
    }

    #[test]
    fn a_run_places_one_after_another_and_an_unknown_format_unsizes_it() {
        let a = tex2d(64, 64, 1, DXGI_FORMAT_R8G8B8A8_UNORM, 0, 0);
        let b = tex2d(256, 256, 1, DXGI_FORMAT_R8G8B8A8_UNORM, 0, ALLOW_RENDER_TARGET);
        let mut at = Vec::new();
        let total = run([&a, &b], |i, x| at.push((i, x.offset)));
        assert_eq!(at[0], (0, 0));
        assert_eq!(at[1].1 % KIB_64, 0);
        assert!(total.size >= at[1].1 + 256 * 256 * 4);
        let bad = tex2d(64, 64, 1, DXGI_FORMAT(9999), 0, 0);
        assert_eq!(run([&a, &bad], |_, _| ()), UNSIZED);
    }
}
