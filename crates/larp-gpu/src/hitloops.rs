//! `LARP_RT_HIT_LOOPS` (`0`: off, `1`: without the light cache's): the title's loops over the materials of ray-traced hits, left out
//! where the shading of hits is ([`crate::pipeline`], `CS_RaytracingResolve_*`).
//!
//! The reflections (0x143594A70, once for each of two kinds of hits) and the screen probes
//! (0x14356BD00) record one indirect dispatch for each kind of material, some hundreds. Every one of
//! them sets a program `CS_RaytracingResolve_<material>`, the only programs of that technique; on a
//! host without ray queries those have no pipeline here, and each dispatch is dropped once it has been
//! recorded. The title has a way past each loop, for no material at all, and is sent down it: the
//! passes behind (the misses', the screen's) set all they use themselves and still run.
//!
//! The title's light cache has three more of them (0x143575930, 0x14357B990, 0x143582A00), over the same
//! materials and with the same test for none. What stands before and behind each loop (the bindings, the
//! work of the lists, the misses) still runs.
//!
//! The idea and the two places are as in ReVIctory (`nort_prune.rs`, GPL-3.0); the code is our own.

use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

/// Not 0: the loops are left out. The title's own code reads it (`apps/larp` `hitloops.rs`).
pub static LEFT_OUT: AtomicU8 = AtomicU8::new(0);

/// Whether they may be: unless `LARP_RT_HIT_LOOPS=0`.
pub fn asked() -> bool {
    !std::env::var("LARP_RT_HIT_LOOPS").is_ok_and(|v| v.trim() == "0")
}

/// Whether the light cache's three are to be passed by with the others: unless `LARP_RT_HIT_LOOPS` is `1` (or `0`).
pub fn asked_all() -> bool {
    std::env::var("LARP_RT_HIT_LOOPS").map_or(true, |v| !matches!(v.trim(), "0" | "1"))
}

/// Once the host's ray queries are known, before the title records a frame of the world.
pub(crate) fn decide() {
    let out = asked() && crate::pipeline::hit_shading_left_out();
    LEFT_OUT.store(u8::from(out), Relaxed);
}
