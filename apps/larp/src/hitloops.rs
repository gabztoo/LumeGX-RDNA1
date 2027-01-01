//! The title's loops over the materials of ray-traced hits (`larp_gpu::hitloops`), sent down the
//! title's own way for no material while that says so.

use std::sync::OnceLock;
use std::sync::atomic::Ordering::Relaxed;

use larp_hle::hitloops::{LEFT_OUT, asked, asked_all};

/// The title's function for the number of kinds of material and one more.
static BINS: OnceLock<usize> = OnceLock::new();

/// In place of the screen probes' question how many kinds there are, asked before the loop alone: one
/// is the misses', and the loop is passed by.
extern "system" fn bins() -> u32 {
    if LEFT_OUT.load(Relaxed) != 0 {
        return 1;
    }
    // SAFETY: the function this call named, which takes nothing.
    let title: extern "system" fn() -> u32 = unsafe { std::mem::transmute(*BINS.get().expect("placed before the call is replaced")) };
    title()
}

/// The title's function for the number of kinds of material.
static KINDS: OnceLock<usize> = OnceLock::new();

/// In place of the light cache's question how many kinds there are, asked before each of its three loops:
/// none, and the loop is passed by.
extern "system" fn kinds() -> u32 {
    if LEFT_OUT.load(Relaxed) != 0 {
        return 0;
    }
    // SAFETY: the function these calls named, which takes nothing.
    let title: extern "system" fn() -> u32 = unsafe { std::mem::transmute(*KINDS.get().expect("placed before the calls are replaced")) };
    title()
}

/// Places both in the image at `base`, unless `LARP_RT_HIT_LOOPS=0`; everything compared first. What
/// is left out is decided once the graphics device is known. Call before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    if !asked() {
        tracing::info!("loops over ray-traced hits' materials: recorded as before (LARP_RT_HIT_LOOPS=0)");
        return;
    }
    let Some(h) = larp_game::hooks::hooks(blake3_hex).and_then(|h| h.hit_loops) else {
        tracing::warn!("loops over ray-traced hits' materials: recorded as before: not known for this build (LARP_RT_HIT_LOOPS)");
        return;
    };
    // SAFETY: the image is mapped at `base`, with these offsets inside it (the table is for this exact image).
    let read = |at: usize, len: usize| Some(unsafe { std::slice::from_raw_parts((base + at) as *const u8, len) }.to_vec());
    if !h.holds(read) {
        tracing::warn!("loops over ray-traced hits' materials: recorded as before: other code at one of the places (LARP_RT_HIT_LOOPS)");
        return;
    }
    if asked_all() {
        if h.cache_holds(read) {
            let _ = KINDS.set(base + h.kinds.rva);
            // SAFETY: direct calls of this exact image, compared above, whose function takes nothing; no title code runs yet.
            let placed = h.cache.iter().filter(|c| unsafe { larp_loader::call_site(base + c.rva, &c.bytes, kinds as *const () as usize) }.is_ok()).count();
            tracing::info!("loops over ray-traced hits' materials: placed for {placed} of the light cache's 3 (LARP_RT_HIT_LOOPS)");
        } else {
            tracing::warn!("loops over ray-traced hits' materials: the light cache's are recorded as before: other code at one of the places");
        }
    }
    let _ = BINS.set(base + h.bins.rva);
    // SAFETY: a direct call of this exact image, compared above, whose function takes nothing; no title code runs yet.
    let probes = unsafe { larp_loader::call_site(base + h.probes.rva, &h.probes.bytes, bins as *const () as usize) };
    // SAFETY: compared above: the branch behind reads ZF alone, and both its ways set the flags anew before they read
    // them; the function makes calls. No title code runs yet.
    let reflections = unsafe { larp_loader::zero_when(base + h.reflections, &h.asks, &LEFT_OUT) };
    match (probes, reflections) {
        (Ok(()), Ok(())) => tracing::info!(
            "loops over ray-traced hits' materials: placed for the screen probes and the reflections, left out on a host \
             without ray tracing (LARP_RT_HIT_LOOPS)"
        ),
        (p, r) => tracing::warn!(
            "loops over ray-traced hits' materials: not placed everywhere (LARP_RT_HIT_LOOPS): the probes' {:?}, the reflections' {:?}",
            p.err().map(|e| e.to_string()),
            r.err().map(|e| e.to_string())
        ),
    }
}
