//! The Vulkan layer's switches that are on by themselves on a Radeon RX 5000 card: what runs on the RX 5700 XT were made
//! and measured with. (On other cards that are not RDNA4 one alone: `LGX_SPIRV`.) Each stays the player's where the
//! environment says anything of it, and `LGX_BY_CARD=0` leaves all of them alone.
//!
//! They are put into the environment, not asked for one by one: a switch is read in many places, some before there is a
//! device, and a run that starts itself again hands them on.

use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1};

use crate::amdgen::{self, AmdGen};

/// `0`: no switch is set by the card.
pub const BY_CARD: &str = "LGX_BY_CARD";

/// The pixel programs that run in the console's own code, by the first digits of their names.
const PIXELS: &str = "9ab13df9,a3c827bd,93666c09,ed3d4f9d,bed3abaa,5d9196ba,a234cac5,39cc95fb,8e70a602,dfbc77d6,69aabd5d,a8000c5c,\
    3ed68103,5c4516b6,026f84f8,957fc3f6,e572d6bc,adeda405,f409d0cb,30dc9987,9c69651e,58dbe5fd,d064f214,542b7254,\
    da65eecb,62aab19d,7074075d,4623b6cf,63d7bd38,7e040f4d,74b8fcf4,c68f33cd,6a6d1789,46bfb5fd,26c71937,2f4138be,\
    80c84033,6532f849,e668ad56,108b5227,c35dc001,57de5aad,fcc6445c,a4235c42,36b1502c,e4ad75c9,541ebdf1,7d53cdd0,\
    ab79a9ac,b40f6d85,033897bc,d681c15d,ab2e3004,cb003504,55b1c8db,d55b3e7e,5d2504f8,c6b692b1,b055169b,b1416d84,\
    070aaba8,62ea5e04,56f17e93,2e23e61d,edf07a29,77c952ce,42bc7938,3ecba0af,94dfbef2,33826f24,b1ae4cd0,1f1fba11,\
    fa86ff1a,d68d7c01,83771f70,18932889,5566bc8b,341cfdae,3b116877,da422cc1,13128747,c84c6b65,ab040e90,4ddd5744,\
    1d7d088d,0b60494d,1cd0261b,db578990,b40a33fb,d11694e2";

/// On any RX 5000 card.
const RX5000: &[(&str, &str)] = &[
    // The title's programs: SPIR-V of our own making, and the console's code itself.
    ("LGX_SPIRV", "1"),
    ("LGX_NATIVE", "1"),
    ("LGX_NATIVE_PIXELS", PIXELS),
    ("LGX_NODE_JOINED", "1"),
    // Programs written for these cards in place of the title's.
    ("LGX_OURS", "1"),
    ("LGX_QUAD_MASK", "1"),
    ("LGX_LOOP_LIMIT", "16384"),
    ("LGX_GUARD_DISPATCH", "1"),
    ("LGX_CABLES_PLAIN", "1"),
    // The light, as the player chose it, and what the D3D12 layer leaves out of it too.
    ("LGX_LIGHT_PATH", "auto"),
    ("LGX_GATHER_HALF", "1"),
    ("LGX_FOG_STEPS", "20"),
    ("LGX_NO_FOG_LAMPS", "1"),
    // Pipelines: those play asks for, made at the menu and kept.
    ("LGX_MENU_BATCH", "1"),
    ("LGX_LISTED_ONLY", "1"),
    ("LGX_BIAS_AT_DRAW", "1"),
    ("LGX_PIPELINE_STORE", "1"),
    ("LGX_EARLY_KEYS", "1"),
    ("LGX_KEEP_DRAWN", "1"),
    ("LGX_LEARN_COMPUTE", "1"),
    // Draws, passes and barriers.
    ("LGX_INDIRECT", "1"),
    ("LGX_STREAM_LEAN", "1"),
    ("LGX_LEAN_DRAWS", "1"),
    ("LGX_MERGE_PASSES", "1"),
    ("LGX_FOLD_CLEARS", "1"),
    ("LGX_SCOPED_BARRIERS", "1"),
    ("LGX_NARROW_BARRIERS", "1"),
    ("LGX_NAMED_BARRIERS", "2"),
    ("LGX_DEPTH_BOUNDS", "1"),
    // What of a light or a glow is hidden: without it all of it is seen, through walls too.
    ("LGX_OCCLUSION", "1"),
    // Images.
    ("LGX_COPY_TEXTURES", "1"),
    ("LGX_CPU_READS", "1"),
    ("LGX_DISCARD_NEED", "1"),
    ("LGX_CARD_UNTILE", "1"),
    ("LGX_IMAGE_FORMATS", "1"),
    ("LGX_FLOAT_LISTS", "1"),
    ("LGX_DEPTH_KEPT", "1"),
    ("LGX_TARGET_POOL", "1"),
    ("LGX_PLANES", "1"),
    // Queues and the picture's way to the screen.
    ("LGX_ONE_QUEUE", "1"),
    ("LGX_COMPUTE_QUEUE", "1"),
    ("LGX_SENDER", "1"),
    ("LGX_PAGES_BEHIND", "1"),
    ("LGX_JOIN_PROLOGUE", "1"),
    ("LGX_REUSE_SUBMITS", "1"),
    ("LGX_MENU_PACING", "1"),
    // Memory.
    ("LGX_HEAP_ON_DEMAND", "1"),
    ("LGX_FOLD_WRITES", "1"),
    ("LGX_STREAM", "1"),
    ("LGX_SHARED_POOLS", "1"),
    ("LGX_TITLE_BLOCK_MIB", "16"),
];

/// Where the card has 8 GB: what the title's memory, its frame data and its streamed geometry take of it.
const WITH_8_GB: &[(&str, &str)] = &[
    ("LGX_CARD_GIB", "8"),
    ("LGX_POOL_ON_CARD", "1"),
    ("LGX_POOL_BUFFERS_SHARED", "1"),
    ("LGX_RING_ON_CARD", "1"),
    ("LGX_FRAME_HEAPS_ON_CARD", "2"),
    ("LGX_CARD_HEAP_MIB", "736"),
    ("LGX_CARD_RESERVE_MIB", "1100"),
    ("LGX_GIVE_BACK", "1"),
    ("LGX_KEPT_MB", "4096"),
    ("LGX_STREAM_ON_CARD", "1"),
    ("LGX_STREAM_ALL", "1"),
    ("LGX_SLABS_MIB", "768"),
    ("LGX_TREES_ON_CARD", "1"),
    ("LGX_CHUNK_PAGES", "1"),
    ("LGX_CHUNK_RETRY", "1"),
];

/// Where it has 6 GB (`LGX_CARD_GIB` is its own there): the same, with a quarter of the room for streamed geometry, and the
/// ray-tracing structures left in RAM, as that card draws the simple light.
const WITH_6_GB: &[(&str, &str)] = &[
    ("LGX_POOL_ON_CARD", "1"),
    ("LGX_RING_ON_CARD", "1"),
    ("LGX_FRAME_HEAPS_ON_CARD", "2"),
    ("LGX_CARD_HEAP_MIB", "736"),
    ("LGX_CARD_RESERVE_MIB", "256"),
    ("LGX_STREAM_ON_CARD", "1"),
    ("LGX_STREAM_ALL", "1"),
    ("LGX_SLABS_MIB", "256"),
    ("LGX_CHUNK_PAGES", "1"),
    ("LGX_CHUNK_RETRY", "1"),
];

/// What a card of `mib` MiB is sold as, in GiB.
fn gib(mib: u64) -> u64 {
    mib.div_ceil(1024)
}

/// Whether `cards` are all RX 5000 (the layer takes the first one Vulkan names), and there is one.
pub(crate) fn all_rx5000(cards: &[(Option<AmdGen>, u64)]) -> bool {
    !cards.is_empty() && cards.iter().all(|c| c.0 == Some(AmdGen::Rdna1))
}

/// The switches for `cards`, the PC's AMD cards with memory of their own (generation, MiB). All of them for RX 5000 cards
/// alone. Without `LGX_SPIRV` the title's programs become RDNA4 code: with a known card of another kind it is on.
fn switches(cards: &[(Option<AmdGen>, u64)]) -> Vec<(&'static str, String)> {
    if !all_rx5000(cards) {
        let other = cards.iter().any(|c| matches!(c.0, Some(g) if g != AmdGen::Rdna4));
        return if other { vec![("LGX_SPIRV", "1".into())] } else { Vec::new() };
    }
    let gib = cards.iter().map(|c| gib(c.1)).min().unwrap_or(0);
    let own = |list: &[(&'static str, &str)]| list.iter().map(|&(k, v)| (k, v.to_owned())).collect::<Vec<_>>();
    let mut set = own(RX5000);
    if gib >= 8 {
        set.extend(own(WITH_8_GB));
    } else {
        set.push(("LGX_CARD_GIB", gib.to_string()));
        if gib >= 6 {
            set.extend(own(WITH_6_GB));
        }
    }
    set
}

/// The PC's AMD cards with memory of their own.
pub(crate) fn cards() -> Vec<(Option<AmdGen>, u64)> {
    // SAFETY: plain queries.
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return Vec::new() };
    (0..)
        // SAFETY: as above.
        .map_while(|n| unsafe { factory.EnumAdapters1(n) }.ok())
        // SAFETY: as above.
        .filter_map(|a| unsafe { a.GetDesc1() }.ok())
        .filter(|d| d.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) == 0)
        .map(|d| (amdgen::card_ids(&d), (d.DedicatedVideoMemory >> 20) as u64))
        // (Graphics inside a processor have at most a small part of the PC's memory as their own.)
        .filter(|&((vendor, _), mib)| vendor == 0x1002 && mib >= 3 << 10)
        .map(|(ids, mib)| (amdgen::of_ids(Some(ids)), mib))
        .collect()
}

/// Sets the switches for this PC's card where the environment says nothing of them. How many.
///
/// # Safety
/// No other thread reads or writes the environment, and nothing has read the switches yet.
pub unsafe fn set() -> usize {
    if !larp_core::switch::on_or(BY_CARD, true) {
        return 0;
    }
    let set: Vec<_> = switches(&cards()).into_iter().filter(|(name, _)| std::env::var_os(name).is_none()).collect();
    for (name, value) in &set {
        // SAFETY: the caller's.
        unsafe { std::env::set_var(name, value) };
    }
    set.len()
}

/// The draws recorded from the title's own state (`LARP_NATIVE`), with the same cards and under the same `LGX_BY_CARD`. Apart
/// from [`set`]: the D3D12 layer reads that switch too, so it is set once it is settled that Vulkan runs.
///
/// # Safety
/// As [`set`]'s.
pub unsafe fn set_recorder() {
    const RECORDER: &str = "LARP_NATIVE";
    if larp_core::switch::on_or(BY_CARD, true) && std::env::var_os(RECORDER).is_none() && all_rx5000(&cards()) {
        // SAFETY: the caller's.
        unsafe { std::env::set_var(RECORDER, "1") };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_pc_of_rx_5000_cards_gets_them() {
        let (navi10, navi21) = (Some(AmdGen::Rdna1), Some(AmdGen::Rdna2));
        let navi48 = (Some(AmdGen::Rdna4), 16_304);
        for none in [&[][..], &[navi48], &[(None, 8_176)]] {
            assert!(switches(none).is_empty(), "{none:?}");
        }
        // Not RDNA4 code for cards that are not RDNA4.
        for other in [&[(navi21, 16_368)][..], &[(navi10, 8_176), (navi21, 16_368)], &[navi48, (navi10, 8_176)]] {
            assert_eq!(switches(other), [("LGX_SPIRV", "1".to_owned())], "{other:?}");
        }
        let of = |mib: u64, name: &str| switches(&[(navi10, mib)]).iter().find(|s| s.0 == name).map(|s| s.1.clone());
        assert_eq!(of(8_176, "LGX_CARD_GIB").as_deref(), Some("8"));
        assert_eq!(of(8_176, "LGX_CARD_HEAP_MIB").as_deref(), Some("736"));
        assert_eq!(of(8_176, "LGX_SLABS_MIB").as_deref(), Some("768"));
        assert_eq!(of(8_176, "LGX_CARD_RESERVE_MIB").as_deref(), Some("1100"));
        // A card of 6 GB: its own size, and less for streamed geometry. Below that nothing of it.
        assert_eq!(of(6_128, "LGX_CARD_GIB").as_deref(), Some("6"));
        assert_eq!(of(6_128, "LGX_CARD_HEAP_MIB").as_deref(), Some("736"));
        assert_eq!(of(6_128, "LGX_SLABS_MIB").as_deref(), Some("256"));
        assert_eq!(of(4_080, "LGX_CARD_HEAP_MIB"), None);
        assert_eq!(of(6_128, "LGX_TREES_ON_CARD"), None);
        assert_eq!(of(6_128, "LGX_SPIRV").as_deref(), Some("1"));
    }

    #[test]
    fn each_switch_is_named_once() {
        for mib in [6_128, 8_176] {
            let mut names: Vec<_> = switches(&[(Some(AmdGen::Rdna1), mib)]).into_iter().map(|s| s.0).collect();
            let all = names.len();
            names.sort_unstable();
            names.dedup();
            assert_eq!(names.len(), all);
            // (Nothing the D3D12 layer reads: a PC that cannot run Vulkan goes on with that one.)
            assert!(names.iter().all(|n| n.starts_with("LGX_")));
        }
        assert!(PIXELS.split(',').all(|p| p.len() == 8 && p.bytes().all(|b| b.is_ascii_hexdigit())));
    }
}
