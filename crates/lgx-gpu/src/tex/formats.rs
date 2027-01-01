//! Host texture formats: a title texture's views may name any format of its format's family (an
//! sRGB view of a UNORM texture, a UINT view of a float target for packing), so the host texture is made with a
//! castable-format list of the family where the card has relaxed format casting (`D3D12_OPTIONS12`, P), and as the
//! family's typeless format where it has not. Depth formats are always made typeless (P: a depth texture sampled
//! through an SRV needs its typeless form; depth formats take no castable list).

use windows::Win32::Graphics::Dxgi::Common::*;

/// One family: its typeless format, then the typed members a view may take.
struct Family {
    typeless: DXGI_FORMAT,
    members: &'static [DXGI_FORMAT],
    depth: bool,
}

const FAMILIES: &[Family] = &[
    Family {
        typeless: DXGI_FORMAT_R32G32B32A32_TYPELESS,
        members: &[DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_FORMAT_R32G32B32A32_UINT, DXGI_FORMAT_R32G32B32A32_SINT],
        depth: false,
    },
    Family {
        typeless: DXGI_FORMAT_R32G32B32_TYPELESS,
        members: &[DXGI_FORMAT_R32G32B32_FLOAT, DXGI_FORMAT_R32G32B32_UINT, DXGI_FORMAT_R32G32B32_SINT],
        depth: false,
    },
    Family {
        typeless: DXGI_FORMAT_R16G16B16A16_TYPELESS,
        members: &[
            DXGI_FORMAT_R16G16B16A16_FLOAT,
            DXGI_FORMAT_R16G16B16A16_UNORM,
            DXGI_FORMAT_R16G16B16A16_UINT,
            DXGI_FORMAT_R16G16B16A16_SNORM,
            DXGI_FORMAT_R16G16B16A16_SINT,
        ],
        depth: false,
    },
    Family {
        typeless: DXGI_FORMAT_R32G32_TYPELESS,
        members: &[DXGI_FORMAT_R32G32_FLOAT, DXGI_FORMAT_R32G32_UINT, DXGI_FORMAT_R32G32_SINT],
        depth: false,
    },
    Family {
        typeless: DXGI_FORMAT_R32G8X24_TYPELESS,
        members: &[DXGI_FORMAT_D32_FLOAT_S8X24_UINT, DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS, DXGI_FORMAT_X32_TYPELESS_G8X24_UINT],
        depth: true,
    },
    Family {
        typeless: DXGI_FORMAT_R10G10B10A2_TYPELESS,
        members: &[DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R10G10B10A2_UINT],
        depth: false,
    },
    Family {
        typeless: DXGI_FORMAT_R8G8B8A8_TYPELESS,
        members: &[
            DXGI_FORMAT_R8G8B8A8_UNORM,
            DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
            DXGI_FORMAT_R8G8B8A8_UINT,
            DXGI_FORMAT_R8G8B8A8_SNORM,
            DXGI_FORMAT_R8G8B8A8_SINT,
        ],
        depth: false,
    },
    Family {
        typeless: DXGI_FORMAT_R16G16_TYPELESS,
        members: &[
            DXGI_FORMAT_R16G16_FLOAT,
            DXGI_FORMAT_R16G16_UNORM,
            DXGI_FORMAT_R16G16_UINT,
            DXGI_FORMAT_R16G16_SNORM,
            DXGI_FORMAT_R16G16_SINT,
        ],
        depth: false,
    },
    Family {
        typeless: DXGI_FORMAT_R32_TYPELESS,
        members: &[DXGI_FORMAT_D32_FLOAT, DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R32_SINT],
        depth: true,
    },
    Family {
        typeless: DXGI_FORMAT_R24G8_TYPELESS,
        members: &[DXGI_FORMAT_D24_UNORM_S8_UINT, DXGI_FORMAT_R24_UNORM_X8_TYPELESS, DXGI_FORMAT_X24_TYPELESS_G8_UINT],
        depth: true,
    },
    Family {
        typeless: DXGI_FORMAT_R8G8_TYPELESS,
        members: &[DXGI_FORMAT_R8G8_UNORM, DXGI_FORMAT_R8G8_UINT, DXGI_FORMAT_R8G8_SNORM, DXGI_FORMAT_R8G8_SINT],
        depth: false,
    },
    Family {
        typeless: DXGI_FORMAT_R16_TYPELESS,
        members: &[
            DXGI_FORMAT_D16_UNORM,
            DXGI_FORMAT_R16_FLOAT,
            DXGI_FORMAT_R16_UNORM,
            DXGI_FORMAT_R16_UINT,
            DXGI_FORMAT_R16_SNORM,
            DXGI_FORMAT_R16_SINT,
        ],
        depth: true,
    },
    Family {
        typeless: DXGI_FORMAT_R8_TYPELESS,
        members: &[DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8_UINT, DXGI_FORMAT_R8_SNORM, DXGI_FORMAT_R8_SINT],
        depth: false,
    },
    Family { typeless: DXGI_FORMAT_BC1_TYPELESS, members: &[DXGI_FORMAT_BC1_UNORM, DXGI_FORMAT_BC1_UNORM_SRGB], depth: false },
    Family { typeless: DXGI_FORMAT_BC2_TYPELESS, members: &[DXGI_FORMAT_BC2_UNORM, DXGI_FORMAT_BC2_UNORM_SRGB], depth: false },
    Family { typeless: DXGI_FORMAT_BC3_TYPELESS, members: &[DXGI_FORMAT_BC3_UNORM, DXGI_FORMAT_BC3_UNORM_SRGB], depth: false },
    Family { typeless: DXGI_FORMAT_BC4_TYPELESS, members: &[DXGI_FORMAT_BC4_UNORM, DXGI_FORMAT_BC4_SNORM], depth: false },
    Family { typeless: DXGI_FORMAT_BC5_TYPELESS, members: &[DXGI_FORMAT_BC5_UNORM, DXGI_FORMAT_BC5_SNORM], depth: false },
    Family {
        typeless: DXGI_FORMAT_B8G8R8A8_TYPELESS,
        members: &[DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB],
        depth: false,
    },
    Family {
        typeless: DXGI_FORMAT_B8G8R8X8_TYPELESS,
        members: &[DXGI_FORMAT_B8G8R8X8_UNORM, DXGI_FORMAT_B8G8R8X8_UNORM_SRGB],
        depth: false,
    },
    Family { typeless: DXGI_FORMAT_BC6H_TYPELESS, members: &[DXGI_FORMAT_BC6H_UF16, DXGI_FORMAT_BC6H_SF16], depth: false },
    Family { typeless: DXGI_FORMAT_BC7_TYPELESS, members: &[DXGI_FORMAT_BC7_UNORM, DXGI_FORMAT_BC7_UNORM_SRGB], depth: false },
];

fn family(f: DXGI_FORMAT) -> Option<&'static Family> {
    FAMILIES.iter().find(|fam| fam.typeless == f || fam.members.contains(&f))
}

/// The typeless format of `f`'s family, if it has one.
pub fn typeless(f: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    family(f).map(|fam| fam.typeless)
}

/// Whether `f` is a depth or depth-stencil format (or its family is one: a typeless depth texture).
pub fn is_depth(f: DXGI_FORMAT) -> bool {
    matches!(
        f,
        DXGI_FORMAT_D32_FLOAT | DXGI_FORMAT_D16_UNORM | DXGI_FORMAT_D24_UNORM_S8_UINT | DXGI_FORMAT_D32_FLOAT_S8X24_UINT
    )
}

/// Whether a storage texture of `f` gets an R32_UINT alias for image atomics (a 32-bit format other than R32, the
/// card has no atomics on): its castable list takes R32_UINT.
pub fn r32_alias(f: DXGI_FORMAT) -> bool {
    matches!(
        f,
        DXGI_FORMAT_R8G8B8A8_UNORM
            | DXGI_FORMAT_R8G8B8A8_UINT
            | DXGI_FORMAT_R8G8B8A8_SNORM
            | DXGI_FORMAT_R8G8B8A8_SINT
            | DXGI_FORMAT_R10G10B10A2_UNORM
            | DXGI_FORMAT_R10G10B10A2_UINT
            | DXGI_FORMAT_R16G16_FLOAT
            | DXGI_FORMAT_R16G16_UNORM
            | DXGI_FORMAT_R16G16_UINT
            | DXGI_FORMAT_R11G11B10_FLOAT
    )
}

/// What a host texture is made as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostFormat {
    pub format: DXGI_FORMAT,
    /// The castable-format list (empty: none).
    pub castable: Vec<DXGI_FORMAT>,
}

/// The host form of a storage texture of format `f`: as [`host_format`], with R32_UINT castable where [`r32_alias`].
pub fn host_format_storage(f: DXGI_FORMAT, relaxed: bool) -> HostFormat {
    let mut h = host_format(f, relaxed);
    if relaxed && r32_alias(f) && h.format == f && !h.castable.contains(&DXGI_FORMAT_R32_UINT) {
        h.castable.push(DXGI_FORMAT_R32_UINT);
    }
    h
}

/// The 32-bit colour formats: the console views a texture in any format of its element size (the title makes an
/// R32_UINT texture and views it as R9G9B9E5), and with relaxed casting the host takes them all as castable.
const COLOUR_32: [DXGI_FORMAT; 22] = [
    DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R32_SINT, DXGI_FORMAT_R32_FLOAT,
    DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_FORMAT_R8G8B8A8_UINT, DXGI_FORMAT_R8G8B8A8_SNORM,
    DXGI_FORMAT_R8G8B8A8_SINT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
    DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R10G10B10A2_UINT,
    DXGI_FORMAT_R16G16_FLOAT, DXGI_FORMAT_R16G16_UNORM, DXGI_FORMAT_R16G16_UINT, DXGI_FORMAT_R16G16_SNORM,
    DXGI_FORMAT_R16G16_SINT, DXGI_FORMAT_R11G11B10_FLOAT, DXGI_FORMAT_R9G9B9E5_SHAREDEXP,
    DXGI_FORMAT_B8G8R8X8_UNORM, DXGI_FORMAT_B8G8R8X8_UNORM_SRGB, DXGI_FORMAT_R10G10B10_XR_BIAS_A2_UNORM,
];

/// A format as the host has it. The console's 16-bit depth with 8-bit stencil (118) and its views (119 depth, 120
/// stencil) have no D3D12 format; the 24-bit ones stand in (D24_UNORM_S8_UINT, R24_UNORM_X8_TYPELESS,
/// X24_TYPELESS_G8_UINT).
pub fn pc_format(f: DXGI_FORMAT) -> DXGI_FORMAT {
    match f.0 {
        118 => DXGI_FORMAT_D24_UNORM_S8_UINT,
        119 => DXGI_FORMAT_R24_UNORM_X8_TYPELESS,
        120 => DXGI_FORMAT_X24_TYPELESS_G8_UINT,
        _ => f,
    }
}

/// The host form of a title texture of format `f`; `relaxed`: the card has relaxed format casting.
pub fn host_format(f: DXGI_FORMAT, relaxed: bool) -> HostFormat {
    let f = pc_format(f);
    let mut h = host_format_family(f, relaxed);
    if relaxed && h.format == f && COLOUR_32.contains(&f) {
        for m in COLOUR_32 {
            if m != f && !h.castable.contains(&m) {
                h.castable.push(m);
            }
        }
    }
    h
}

fn host_format_family(f: DXGI_FORMAT, relaxed: bool) -> HostFormat {
    let none = HostFormat { format: f, castable: Vec::new() };
    let Some(fam) = family(f) else { return none };
    if fam.depth {
        // A depth texture is typeless; a colour member of a depth family (R32_FLOAT) stays as it is.
        return if is_depth(f) { HostFormat { format: fam.typeless, castable: Vec::new() } } else { none };
    }
    if f == fam.typeless || !relaxed {
        return HostFormat { format: fam.typeless, castable: Vec::new() };
    }
    HostFormat { format: f, castable: fam.members.iter().copied().filter(|&m| m != f).collect() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_formats_keep_every_family_view_possible() {
        let srgb = host_format(DXGI_FORMAT_R8G8B8A8_UNORM, true);
        assert_eq!(srgb.format, DXGI_FORMAT_R8G8B8A8_UNORM);
        assert!(srgb.castable.contains(&DXGI_FORMAT_R8G8B8A8_UNORM_SRGB) && srgb.castable.contains(&DXGI_FORMAT_R8G8B8A8_UINT));
        assert!(!srgb.castable.contains(&DXGI_FORMAT_R8G8B8A8_UNORM), "not itself");
        assert_eq!(host_format(DXGI_FORMAT_R8G8B8A8_UNORM, false).format, DXGI_FORMAT_R8G8B8A8_TYPELESS);
        assert_eq!(host_format(DXGI_FORMAT_D32_FLOAT, true), HostFormat { format: DXGI_FORMAT_R32_TYPELESS, castable: vec![] });
        assert_eq!(host_format(DXGI_FORMAT_D24_UNORM_S8_UINT, true).format, DXGI_FORMAT_R24G8_TYPELESS);
        assert_eq!(host_format(DXGI_FORMAT(118), true).format, DXGI_FORMAT_R24G8_TYPELESS, "the console's 16-bit depth with stencil");
        assert_eq!(pc_format(DXGI_FORMAT(119)), DXGI_FORMAT_R24_UNORM_X8_TYPELESS);
        assert_eq!(host_format(DXGI_FORMAT_R32_FLOAT, true).format, DXGI_FORMAT_R32_FLOAT, "colour member of a depth family");
        assert_eq!(host_format(DXGI_FORMAT_R11G11B10_FLOAT, true).format, DXGI_FORMAT_R11G11B10_FLOAT, "no family");
        assert_eq!(host_format(DXGI_FORMAT_BC7_TYPELESS, true).format, DXGI_FORMAT_BC7_TYPELESS);
        assert_eq!(typeless(DXGI_FORMAT_BC1_UNORM_SRGB), Some(DXGI_FORMAT_BC1_TYPELESS));
        // Every family's members are unique to it.
        for f in FAMILIES {
            for m in f.members {
                assert_eq!(FAMILIES.iter().filter(|g| g.members.contains(m)).count(), 1, "{m:?}");
            }
        }
    }
}
