//! Two programs of the title that read where no memory is on a card without mesh shaders (RX 5000), and lose the card by it:
//! the cut of projected decals, and the stencil prepass of a mirror's reflection. Left out there, as our D3D12 path leaves
//! them out, and with its switches to keep them.

use std::sync::OnceLock;

/// `CS_ProjDecalCut`.
const DECAL_CUT: u128 = 0xf3d296627e09e55ef0911101eca607df;
/// `MS_VS_TransformD_PositionOnly`, drawn with `PS_Prepass_StencilCulling`.
const MIRROR_PREPASS: u128 = 0xedee74f8bf6f1c82ef51f91d88e9dcb9;

/// The reason given for a dispatch of theirs.
pub const LEFT_OUT: &str = "a program that reads where no memory is, left out on this card";

/// The names left out, by what the two switches keep.
fn names(keep_decal_cut: bool, keep_mirror: bool) -> [Option<u128>; 2] {
    [(!keep_decal_cut).then_some(DECAL_CUT), (!keep_mirror).then_some(MIRROR_PREPASS)]
}

/// Whether the program of the index's name `name` is left out in this run.
pub(super) fn is_one(name: u128) -> bool {
    static NAMES: OnceLock<[Option<u128>; 2]> = OnceLock::new();
    let kept = |switch: &str| std::env::var(switch).is_ok_and(|v| v.trim() == "1");
    NAMES.get_or_init(|| names(kept("LARP_DECAL_CUT"), kept("LARP_MIRROR_PREPASS"))).contains(&Some(name))
        && crate::host::vk_made().is_some_and(|h| !h.caps.mesh_shaders())
}

/// Whether program `hash` is left out as one of them.
pub fn left_out(hash: &super::key::Hash) -> bool {
    super::admit::name(hash).is_some_and(is_one)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_switch_keeps_its_own_program() {
        assert_eq!(names(false, false), [Some(DECAL_CUT), Some(MIRROR_PREPASS)]);
        assert_eq!(names(true, false), [None, Some(MIRROR_PREPASS)]);
        assert_eq!(names(false, true), [Some(DECAL_CUT), None]);
    }
}
