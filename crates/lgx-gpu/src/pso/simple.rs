//! The simple light: a flat fill without rays, the one our D3D12 path draws with `LARP_SIMPLE_FLAT` (larp-gpu,
//! `screenprobes_flat.hlsl`). For a Radeon RX 5000 card, where the player chose it or the rays have no room
//! ([`crate::trees`] decides).
//!
//! Outdoors a probe has the light of the title's sky that way, in a room one even light; reflections that meet nothing on
//! the screen and the light of dust and smoke take theirs from the same. Five programs of ours (`ours/flat`) stand in for
//! the title's with its own tables, and what only sends or shades rays is left out ([`left_out`]). The title's structures
//! are not built, and a view of one shows the structure with nothing in it.
//!
//! Two things the programs need are not in all their tables: the stencil beside the scene's depth, whose bit 3 marks a room,
//! and the title's cube of sky and ground. Their views go into slots of ours when a dispatch that has them in its tables is
//! recorded ([`note`]), written by the card in the order of its work.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};

use ash::vk;
use lgx_vk::card::Generation;
use lgx_vk::spirv::RESOURCE_SLOT;

use super::key::Hash;
use crate::host::Host;
use crate::tex::image::{CardImage, ViewKey};

/// Slots of ours (`ours/flat/flat.glsl`).
const CUBE: u64 = 2;
const STENCIL: u64 = 3;

/// Whether this card has the programs for it.
pub(crate) fn possible(host: &Host) -> bool {
    super::spirv::on() && host.dev.buffer_route.is_some() && host.dev.caps.card.generation == Some(Generation::Gfx10_1)
}

/// Whether it is the light of this run.
pub fn on() -> bool {
    crate::trees::simple()
}

/// What is left out with it, by the names the title's programs begin with: the probes' rays and what sorts and shades them,
/// the shading of what reflections hit (the lists keep the hits of other scenes then), the lamps' shadow rays (they would
/// write a listed block as lit, where the shadow map's result stands), and the haze volumes inside houses (lit as if no wall
/// held the sun back). As on our D3D12 path.
const LEFT_OUT: [&str; 9] = [
    "CS_ScreenProbes_ActivateRays_",
    "CS_ScreenProbes_EvaluateRayRequests_",
    "CS_ScreenProbes_GenerateRayBins_",
    "CS_ScreenProbes_GenerateShaderBins_",
    "CS_ScreenProbes_TraceRays_",
    "CS_ScreenProbe_RayMiss_",
    "CS_RaytracingResolve_",
    "CS_TraceShadowRays_Checkerboard_",
    "PS_FogVolumeProxy_",
];

/// The reason given for a dispatch of theirs.
pub const WHY: &str = "rays, left out with the simple light";

fn named_out(name: &str) -> bool {
    LEFT_OUT.iter().any(|begin| name.starts_with(begin))
}

/// The title's name of a program (`CS_<name>_<hash>_Wrapped`), as its container holds it.
fn entry_name(container: &[u8]) -> Option<&str> {
    const END: &[u8] = b"_Wrapped";
    let end = container.windows(END.len()).position(|w| w == END)? + END.len();
    let start = container[..end].iter().rposition(|b| !(b.is_ascii_alphanumeric() || *b == b'_')).map_or(0, |i| i + 1);
    std::str::from_utf8(&container[start..end]).ok()
}

/// Whether program `hash` is left out.
pub fn left_out(hash: &Hash) -> bool {
    static KNOWN: Mutex<Option<HashMap<Hash, bool>>> = Mutex::new(None);
    if !on() || *hash == [0; 32] {
        return false;
    }
    if let Some(&out) = lock(&KNOWN).get_or_insert_default().get(hash) {
        return out;
    }
    let Some(container) = super::spirv::container(hash) else { return false };
    let out = entry_name(&container).is_some_and(named_out);
    lock(&KNOWN).get_or_insert_default().insert(*hash, out);
    out
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Where a view of ours comes from: the program whose tables have it, the user word of the table, the slots that may hold
/// it, and the slot of ours.
struct Taken {
    program: u128,
    word: usize,
    slots: &'static [u32],
    ours: u64,
}

const TAKEN: [Taken; 2] = [
    // `CS_ScreenProbes_ActivateProbes`: the scene's depth.
    Taken { program: 0x3fec567b239f1d474f81745f6f0de1c2, word: 4, slots: &[0xac0 / 32], ours: STENCIL },
    // `CS_RayMiss`: its cubes, one of them the sky and the ground together.
    Taken { program: 0xc845d2bb84c0fe3a5730d3153c32541b, word: 4, slots: &[0xd00 / 32, 0xe80 / 32, 0xfc0 / 32], ours: CUBE },
];

/// The layer's hashes of those programs, as their pipelines are made.
static WATCHED: [OnceLock<Hash>; TAKEN.len()] = [const { OnceLock::new() }; TAKEN.len()];

/// The pipeline of program `hash` was made.
pub fn made(hash: &Hash) {
    if !on() {
        return;
    }
    let name = super::admit::name(hash);
    for (w, _) in WATCHED.iter().zip(&TAKEN).filter(|(_, t)| Some(t.program) == name) {
        _ = w.set(*hash);
    }
}

/// What a slot of ours shows: its words, and the images it showed last, kept until the card is long past them.
#[derive(Default)]
struct Shown {
    words: [u8; 32],
    images: VecDeque<Arc<CardImage>>,
}

const KEPT: usize = 4;
static SHOWN: [Mutex<Option<Shown>>; TAKEN.len()] = [const { Mutex::new(None) }; TAKEN.len()];

/// A dispatch of program `hash` is about to be recorded into `cb`, outside a pass, with these user words.
pub fn note(host: &Host, cb: vk::CommandBuffer, hash: &Hash, user: &[u32]) {
    if !on() {
        return;
    }
    let Some(k) = WATCHED.iter().position(|w| w.get() == Some(hash)) else { return };
    let Taken { word, slots, ours, .. } = TAKEN[k];
    let table = u64::from(user[word]);
    let found = slots.iter().find_map(|slot| {
        let words = crate::mem::peek::<8>(table + RESOURCE_SLOT * u64::from(*slot))?;
        let (image, key, _) = crate::tex::image::naming(&words)?;
        let words = if ours == STENCIL { stencil_of(&image, key) } else { sky_of(&image, key) }?;
        Some((image, words))
    });
    let Some((image, words)) = found else {
        static SAID: [std::sync::Once; TAKEN.len()] = [const { std::sync::Once::new() }; TAKEN.len()];
        SAID[k].call_once(|| {
            tracing::warn!("lgx simple light: {} not found in the game's tables", if ours == STENCIL { "the stencil that marks rooms is" } else { "the sky's cube is" });
        });
        return;
    };
    let Some(view) = host.memory.heap() else { return };
    let mut shown = lock(&SHOWN[k]);
    let shown = shown.get_or_insert_default();
    if shown.words == words {
        return;
    }
    shown.words = words;
    shown.images.push_back(image);
    if shown.images.len() > KEPT {
        shown.images.pop_front();
    }
    // SAFETY: a recording command buffer of this thread, outside a pass.
    unsafe { view.put_in_order(&host.dev.raw, cb, ours * RESOURCE_SLOT, &words) };
}

/// The view of the stencil beside the depth a view `key` of `image` shows.
fn stencil_of(image: &CardImage, key: ViewKey) -> Option<[u8; 32]> {
    let has = matches!(image.format, vk::Format::D16_UNORM_S8_UINT | vk::Format::D24_UNORM_S8_UINT | vk::Format::D32_SFLOAT_S8_UINT);
    has.then(|| image.words(ViewKey { format: vk::Format::UNDEFINED, mips: 1, depth_only: true, stencil: true, ..key }, false)).flatten()
}

/// The view `key` of `image`, if it is the cube of sky and ground: six faces of packed floats.
fn sky_of(image: &CardImage, key: ViewKey) -> Option<[u8; 32]> {
    (key.view_type == vk::ImageViewType::CUBE && image.format == vk::Format::B10G11R11_UFLOAT_PACK32).then(|| image.words(key, false)).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rays_are_left_out_by_name() {
        for name in [
            "CS_ScreenProbes_TraceRays_RayBinning_BVH_Mixed_ShaderBinning_WithFar_43a82a92_Wrapped",
            "CS_ScreenProbes_EvaluateRayRequests_RayBinning_19e9e6fd_Wrapped",
            "CS_RaytracingResolve_a26571a0_Wrapped",
            "CS_TraceShadowRays_Checkerboard_c568be8a_Wrapped",
        ] {
            let container = [b"\0\x12", name.as_bytes(), b"\0more"].concat();
            assert!(entry_name(&container) == Some(name) && named_out(name), "{name}");
        }
        // What ours stand in for, and what works without rays.
        for name in ["CS_ScreenProbes_ActivateProbes_d60186e6_Wrapped", "CS_RayMiss_de6b91a6_Wrapped", "CS_ResolveScreenSpace_GBufferSSR_0_Wrapped", "PS_Sky_0_Wrapped"] {
            assert!(!named_out(name), "{name}");
        }
        assert_eq!(entry_name(b"no name"), None);
    }

    /// The numbers in the programs' source are the slots written here, and no others of the layer's use them.
    #[test]
    fn the_programs_read_the_slots_written_here() {
        let source = include_str!("ours/flat/flat.glsl");
        assert!(source.contains(&format!("const uint STENCIL = {STENCIL}, CUBE = {CUBE};")));
        assert!(TAKEN.iter().all(|t| t.ours > 0 && t.ours < 4), "slot 4 and on are windows of the layer's");
    }
}
