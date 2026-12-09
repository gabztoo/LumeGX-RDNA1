//! `LARP_POST_SWEEP=1` (a test switch): which of the title's passes over
//! the finished frame puts the white veil over a room in daylight.
//!
//! On the RX 5700 XT a house in daylight stood under a white veil with
//! streaks of light, whatever way the camera looked (play63, play64): the
//! ambient fill at 0 left it, and the exposure's upper bound lowered by up
//! to 5 EV changed nothing, so it is light in the frame itself, not the
//! exposure opening on a dark room. Every few seconds the sweep leaves out
//! one group of passes that add light over the frame (fog, the diffusion
//! in-scattering, volumetric light, the wide bloom, the glare), shown in
//! the window's title: the step that takes the veil away names its passes.
//! A pass left out is not drawn or dispatched (as `LARP_SKIP_PIPELINES`
//! does): one that blends into the frame takes its light away; one that
//! writes a target of its own (the glare's) leaves that target as it was.

use std::sync::OnceLock;

/// The groups the sweep steps through, each left out in turn: a name for
/// the window's title and its programs' hashes.
const STEPS: [(&str, &[&str]); 6] = [
    ("tudo ligado", &[]),
    (
        "sem névoa",
        &[
            "192417d57619528e", // PS_ApplyFog
            "569883d1fd592988", // PS_FogComposite
            "5449569da99f021b", // PS_FogCompositeOrtho
            "474040c934538356", // PS_FogCompositeTemporal
            "97d60e1b62004e01", // PS_FogCompositeOrthoTemporal
            "c3f65a5eb6b8cbb3", // PS_FogVolumeProxy
        ],
    ),
    (
        "sem in-scattering",
        &[
            "738d38d6515d3176", // CS_ApplyDiffusionInScattering
            "2c2075d881142585", // CS_ApplyDiffusionInScattering_HeatHaze
            "1a90e86251be0059", // CS_IndirectApplyDiffusionInScattering
            "731a39171b568298", // CS_IndirectApplyDiffusionInScattering_HeatHaze
        ],
    ),
    (
        "sem luz volumétrica",
        &[
            "15c34c906ac8b908", // PSSpotLightAtmosphericVolumetric
            "11cc34a2210283c5", // PS_VolumeLight_Interleave_Reconstruction_Weighted
            "44075920b0228c00", // PS_VolumeLight_Interleave_Reconstruction_Unweighted_AlphaClipped
            "0b00690f7f32433e", // PS_VolumeLight_Interleave_Reconstruction_VFX
            "dac1252d7f9df5a9", // PS_VolumeLight_Dither_Reconstruction
        ],
    ),
    (
        "sem bloom largo",
        &[
            "5460ce5f3b925eee", // PS_UpSampleBloomFilterBlend
        ],
    ),
    (
        "sem glare",
        &[
            "4273011b11446435", // PS_FlareMask
            "691ab0d539b9f51e", // PS_GlareBlurPass_0
            "d141233c6ef29641", // PS_MaskedGlareBlurPass_0
            "1fce7acf22f4114c", // PS_GlareBlurPass_1
            "006794232f2fade3", // PS_MaskedGlareBlurPass_1
            "09232bae5a0a5570", // PS_GlareBlurPass_2
            "f31b34d5d5e2350b", // PS_MaskedGlareBlurPass_2
            "33752667e35cad09", // PS_GlareBlurPass_3
            "22526786097531d7", // PS_MaskedGlareBlurPass_3
            "357225cb9dbd788c", // PS_GlareBlurPass_4
            "8829e7675ec570c8", // PS_MaskedGlareBlurPass_4
            "839fde69821ee364", // PS_GlareBlurPass_5
            "0cfb15a83018861d", // PS_MaskedGlareBlurPass_5
            "736a6cca2e05cb59", // PS_GlareBlurPass_6
            "36764dfea1cdca71", // PS_MaskedGlareBlurPass_6
            "5760126ef26add10", // PS_GlareBlurPass_7
            "c2d6b48c105719e2", // PS_MaskedGlareBlurPass_7
        ],
    ),
];

const STEP_SECONDS: u64 = 5;

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_POST_SWEEP").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!(
                seconds = STEP_SECONDS,
                steps = ?STEPS.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
                "post sweep: the passes over the finished frame are left out a group at a time (LARP_POST_SWEEP)"
            );
        }
        on
    })
}

/// The step now, counted from the first question.
fn step() -> usize {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    let n = START.get_or_init(std::time::Instant::now).elapsed().as_secs() / STEP_SECONDS;
    (n as usize) % STEPS.len()
}

/// The hash of a program of `hashes` the step now leaves out.
pub(crate) fn left_out<'a>(hashes: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    if !on() {
        return None;
    }
    let group = STEPS[step()].1;
    if group.is_empty() {
        return None;
    }
    hashes.into_iter().find(|h| group.contains(h))
}

/// For the window's title: the step now while sweeping.
pub(crate) fn title() -> String {
    if on() { format!(" | passes: {}", STEPS[step()].0) } else { String::new() }
}

#[cfg(test)]
mod tests {
    use super::STEPS;

    #[test]
    fn every_hash_is_a_program_hash_and_in_one_group() {
        let all: Vec<&str> = STEPS.iter().flat_map(|(_, g)| g.iter().copied()).collect();
        for h in &all {
            assert_eq!(h.len(), 16, "{h}");
            assert!(h.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()), "{h}");
            assert_eq!(all.iter().filter(|o| *o == h).count(), 1, "{h}");
        }
        assert!(STEPS[0].1.is_empty());
    }
}
