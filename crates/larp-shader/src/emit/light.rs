//! What of a translation depends on which light a run draws (larp-gpu's `twolights`): whether the console's structure walks
//! are kept, become host ray queries or walk an empty structure (`lower::lowered_walks`, `lower::host_ray_queries`,
//! `lower::empty_walks`), and how the walking programs read their nodes (`lower::node_reads`). Everything else is made the
//! same with either light, so the shader cache keeps one translation of it for both.
//!
//! A new place of the translator that asks one of these must be reached only by programs [`by_light`] names. The check tool
//! (larp-gpu's `shader_manifest`) holds that against every program of its corpus.

use crate::native::NativeProgram;

/// The switch of `crate::SWITCHES` that the light sets.
pub const SWITCH: &str = "LARP_EMPTY_WALKS";
/// The paths of [`super::key::REVISIONS`] that only programs of [`by_light`] take.
pub(super) const REVISIONS: [&str; 2] = ["empty_walks", "lowered_walks"];

/// The structure builder's programs the title dispatches by a number of threads (`lower`).
pub(super) const BUILDER_BY_THREADS: [u64; 4] =
    [0xcaa7_8b8c_a62b_c3d6, 0x2891_8b71_50a7_aad5, 0x4ddd_6f97_02fa_b2a7, 0x5062_bc7a_48e8_42f8];

/// Whether `container` with these `programs` may be translated another way with the other light: one has a node test of the
/// console's structures, or is of their builder (`crate::spill`, and [`BUILDER_BY_THREADS`] by name, as not every collection
/// the check tool is run with has those). Says yes too often rather than too seldom.
pub fn by_light(container: &[u8], programs: &[NativeProgram]) -> bool {
    let name = u64::from_be_bytes(blake3::hash(container).as_bytes()[..8].try_into().expect("8 bytes"));
    BUILDER_BY_THREADS.contains(&name) || programs.iter().any(|p| crate::spill::is_spilled(p) || node_test(&p.code) || node_test(&p.patched_code()))
}

/// Whether a dword of `code` could be the first of an `image_bvh_intersect_ray` or `image_bvh64_intersect_ray`: looked for
/// in every dword, not decoded, so that code which does not decode hides none.
fn node_test(code: &[u8]) -> bool {
    code.chunks_exact(4).any(|w| {
        let w = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
        w >> 26 == 0x3c && matches!(w >> 18 & 0x7f | (w & 1) << 7, 0xe6 | 0xe7)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_tests_are_found_by_their_dword() {
        let words = |w: &[u32]| w.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
        let mimg = |op: u32| 0x3c << 26 | (op & 0x7f) << 18 | op >> 7;
        for op in 0..=0xff {
            assert_eq!(node_test(&words(&[0xbf80_0000, mimg(op), 0])), matches!(op, 0xe6 | 0xe7), "{op:x}");
        }
        // (with address registers that do not follow each other, and every flag between)
        assert!(node_test(&words(&[mimg(0xe7) | 0b110 | 0x3ff << 8])));
        assert!(!node_test(&[]));
        // The same names as the decoder's.
        for op in [0xe6, 0xe7] {
            let code = words(&[mimg(op), 0, 0xbf81_0000]);
            assert!(crate::gfx10::decode(&code).unwrap()[0].name().unwrap().starts_with("image_bvh"));
        }
    }

    #[test]
    fn what_the_light_changes_is_named_as_the_keys_name_it() {
        assert!(crate::SWITCHES.contains(&SWITCH));
        for name in REVISIONS {
            assert!(crate::emit::key::REVISIONS.iter().any(|r| r.0 == name), "{name}");
        }
    }
}
