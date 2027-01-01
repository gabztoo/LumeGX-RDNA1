//! `xmem.dll` under the lgx render layer (M21/M22a): title
//! memory the card reads is served by the layer's title memory
//! (`lgx_gpu::mem::TitleMemory`), not by this module's own sections.
//!
//! - 32-bit reservations go to the G slot, reserved before the title runs
//!   in place of the low-4 GiB cushion ([`reserve_g_slot`]).
//! - Committed GPU memory is served at once by title memory (the card's
//!   view at the same address, `lgx_vk::mem::TitleMemory`); write-combined
//!   heap memory uses the startup ReBAR mapping when available.
//! - Physical pages mapped into a reservation the card reads: the card's view
//!   of the range follows the pages mapped there (the `remapped` hook), so
//!   no page needs a home of its own ([`home`] counts none).
//!
//! Everything here runs only when lgx is selected ([`on`]); with beta2 the
//! module's paths are the ones it always had.

use std::ffi::c_void;
use std::sync::atomic::AtomicU64;

use larp_core::render::Layer;
use lgx_gpu::mem::{Class, title};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_DECOMMIT, MEM_PRESERVE_PLACEHOLDER, MEM_RELEASE, MEM_RESERVE_PLACEHOLDER, PAGE_PROTECTION_FLAGS, PAGE_READWRITE, VirtualFree, VirtualProtect,
};

use super::{ADDRESS_32BIT, HOST_PROTECTION, MIB, PAGE, PAGES_2M, PAGES_64K, PAGES_64K_BIT, Physical};

/// Whether the lgx render layer is selected.
pub(super) fn on() -> bool {
    super::super::d3d12x::selected() == Layer::Lgx
}

/// Reserves the G slot for the title's 32-bit memory, before the title runs
/// and before the host device (whose driver would take low address space).
pub(super) fn reserve_g_slot() {
    match title().reserve_g() {
        Ok(free) => tracing::info!(free_mb = free >> 20, "xmem: G slot reserved for 32-bit title memory (lgx)"),
        Err(e) => tracing::error!("xmem: G slot not reserved (lgx): {e}"),
    }
}

/// The addresses XMem `flags` allow under lgx: the G slot for 32-bit memory,
/// else beta2's range narrowed to the title window, whose GPU addresses the
/// host claimed before the title ran (`lgx_gpu::mem::title::WINDOW`).
pub(super) fn address_range(flags: u64) -> (usize, usize) {
    if flags & ADDRESS_32BIT != 0 {
        let g = usize::from(title().g_slot()) << 31;
        return (g, g + (1 << 31) - 1);
    }
    let (lo, hi) = super::address_range(flags);
    let (lo, hi) = lgx_gpu::mem::in_window(lo as u64, hi as u64);
    (lo as usize, hi as usize)
}

/// `XMemVirtualAlloc` at an address of ours, when title memory serves it:
/// a 32-bit reservation (a placeholder in the G slot), or committed memory
/// the card reads (a placeholder served at once). `None`: the host path as
/// before.
pub(super) fn virtual_alloc(size: usize, kind: u32, flags: u64, protect: u32) -> Option<*mut c_void> {
    let class = Class::of(flags, protect);
    let commit = kind & MEM_COMMIT != 0;
    let len = (size as u64).next_multiple_of(PAGE as u64);
    let align = if kind & (PAGES_2M | PAGES_64K_BIT) == PAGES_2M { 2 * MIB as u64 } else { 0 };
    let mem = title();
    // The mapped heap is ready even without the allocator detours. Its driver mapping
    // must never be recommitted or passed to VirtualProtect or VirtualFree.
    if larp_gpu::regions::is_wc_heap(kind, flags, protect) {
        let (lowest, highest) = address_range(flags);
        if let Some(at) = mem.take_mapped_heap(len, lowest as u64, highest as u64, align) {
            said_for_run_1(at, len, kind, flags, class, true);
            tracing::info!(at = format_args!("{at:#x}"), mib = len >> 20, local = true, "xmem: write-combined heap (lgx)");
            super::super::d3d12x::reserved(at as usize, size, kind, flags, protect, false);
            return Some(at as *mut c_void);
        }
    }
    // The write-combined heap, committed as its allocator hands it out (`crate::lgx::handed_out`).
    if larp_gpu::wcdemand::on_demand(kind, flags, protect) {
        let (lowest, highest) = address_range(flags);
        let at = mem
            .reserve_heap(len, lowest as u64, highest as u64, align)
            .inspect_err(|e| tracing::warn!(size, "XMemVirtualAlloc: the write-combined heap is committed whole: {e}"));
        if let Ok(at) = at {
            tracing::info!(at = format_args!("{at:#x}"), mib = len >> 20, local = mem.resolve(at) == Some(None), "xmem: write-combined heap (lgx)");
            super::super::d3d12x::reserved(at as usize, size, kind & !MEM_COMMIT, flags, protect, false);
            return Some(at as *mut c_void);
        }
    }
    let at = if !commit && class == Class::Graphics32 {
        mem.take_g(len, align).inspect_err(|e| tracing::warn!(size, "XMemVirtualAlloc: 32-bit placeholder not in the G slot: {e}")).ok()?
    } else if commit && class.windowed() {
        let (lowest, highest) = address_range(flags);
        mem.reserve_served(len, class, lowest as u64, highest as u64, align)
            .inspect_err(|e| tracing::warn!(size, flags = format_args!("{flags:#x}"), "XMemVirtualAlloc: not served by title memory: {e}"))
            .ok()?
    } else {
        return None;
    };
    let host = protect & HOST_PROTECTION;
    if commit && host != 0 && host != PAGE_READWRITE {
        let mut old: PAGE_PROTECTION_FLAGS = 0;
        // SAFETY: the range was just served read-write; only its protection changes.
        if unsafe { VirtualProtect(at as *const c_void, len as usize, host, &mut old) } == 0 {
            tracing::warn!(at = format_args!("{at:#x}"), protect = format_args!("{protect:#x}"), "XMemVirtualAlloc: protection not applied");
        }
    }
    tracing::debug!(
        size,
        kind = format_args!("{kind:#x}"),
        flags = format_args!("{flags:#x}"),
        at = format_args!("{at:#x}"),
        ?class,
        "XMemVirtualAlloc: placed by title memory (lgx)"
    );
    said_for_run_1(at, len, kind, flags, class, false);
    super::super::d3d12x::reserved(at as usize, size, kind, flags, protect, false);
    if !commit && (kind & PAGES_64K == PAGES_64K || kind & MEM_RESERVE_PLACEHOLDER != 0) {
        super::physical().reservations.insert(at as usize, size);
    }
    Some(at as *mut c_void)
}

/// The title's own `VirtualFree` (textures with memory of their own, 0x144FB0460; the render-target pool when the
/// graphics settings change, 0x142473690). Under lgx the card's view of the range goes with it: left behind, it would be
/// taken for the view of whatever Windows places there next.
pub(super) extern "system" fn virtual_free(at: *mut c_void, size: usize, kind: u32) -> i32 {
    if !on() || at.is_null() {
        // SAFETY: the caller's arguments, unchanged.
        return unsafe { VirtualFree(at, size, kind) };
    }
    let base = at as u64;
    // The title's 32-bit block, partly in card memory, is cut already: a part that is a placeholder of its own cannot be
    // cut out again. What is card memory is not given back.
    if lgx_gpu::mem::ring::owns(base) && (kind & MEM_RELEASE != 0 && lgx_gpu::mem::ring::on_card(base) || kind == MEM_RELEASE | MEM_PRESERVE_PLACEHOLDER) {
        return 1;
    }
    if lgx_gpu::mem::in_mixed_heap(base) {
        // (The title's heap, partly mapped card memory: its addresses and pages stay for the run.)
        return 1;
    }
    if kind == MEM_RELEASE && title().serves(base) {
        return match title().release_served(base) {
            Ok(()) => 1,
            Err(e) => {
                tracing::warn!(at = format_args!("{base:#x}"), "VirtualFree: title memory not released: {e}");
                0
            }
        };
    }
    if kind == MEM_RELEASE {
        title().let_go(base);
    }
    // SAFETY: the caller's arguments, unchanged.
    let done = unsafe { VirtualFree(at, size, kind) };
    if done != 0 && kind == MEM_DECOMMIT {
        title().uncommitted(base, size as u64);
    }
    done
}

/// The memory lines a first run reads (at info: a release build logs no debug lines): every
/// 32-bit placement, every reservation of 256 MiB or more, and class V allocations (the first 64, then each at or
/// above 2^40, with `P >> 40`).
fn said_for_run_1(at: u64, len: u64, kind: u32, flags: u64, class: Class, card: bool) {
    static CLASS_V: AtomicU64 = AtomicU64::new(0);
    let (at_s, flags_s, kind_s) = (format!("{at:#x}"), format!("{flags:#x}"), format!("{kind:#x}"));
    if class == Class::Graphics32 || len >= 16 * MIB as u64 {
        tracing::info!(at = %at_s, len, kind = %kind_s, flags = %flags_s, ?class, "xmem: title memory placed (lgx)");
    }
    if card {
        let n = CLASS_V.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if n < 64 || at >= 1 << 40 {
            tracing::info!(at = %at_s, len, above_40_bits = at >> 40, n, "xmem: write-combined memory in class V (lgx)");
        }
    }
}

/// Physical pages mapped at `base`: the card's view follows the mapping
/// (`lgx_gpu::mem::TitleMemory::remapped`), so every page is where the card
/// reads it. Returns how many are not: none.
pub(super) fn home(_physical: &mut Physical, _base: usize, _pages: &[usize]) -> u64 {
    0
}

/// A freed page: nothing of ours to give back.
pub(super) fn freed(_physical: &Physical, _page: &super::Page) {}

#[cfg(test)]
mod tests {
    use super::{address_range, on};

    /// beta2 (the default; no test selects a layer) takes none of these
    /// paths: every call into this module in `xmem.rs` is behind [`on`].
    /// Their 32-bit range is the G slot; every other range is beta2's.
    #[test]
    fn beta2_takes_none_of_the_lgx_paths() {
        assert!(!on(), "the default layer is beta2");
        for flags in [0u64, 3, 0x21, 0x23, 0x181, 0x183, 0x283, 0x1003, 0x5003] {
            assert_eq!(address_range(flags), (0x40_0000_0000, 0x7F_FFFF_FFFF), "lgx: the title window, flags {flags:#x}");
        }
        assert_eq!(super::super::address_range(7), (0, u32::MAX as usize), "beta2: anywhere below 4 GiB");
        assert_eq!(address_range(7), (0x8000_0000, 0xFFFF_FFFF), "lgx: the G slot");
        assert_eq!(address_range(0x27), (0x8000_0000, 0xFFFF_FFFF));
    }

    /// The title's own calls for its 32-bit block (0x141E86440), cut as it cuts it.
    #[test]
    #[ignore = "run alone with LGX_RING_ON_CARD=1 LGX_SPIRV=1"]
    fn the_titles_32_bit_block_lies_in_card_memory() {
        use super::super::{XMemAllocatePhysicalPages, XMemMapPhysicalPages, XMemVirtualAlloc};
        use lgx_gpu::mem::{ring, slow_to_read};
        use std::ptr::null_mut;
        if let Some(code) = lgx_gpu::mem::held::again() {
            return assert_eq!(code, 0, "the second process");
        }
        assert!(lgx_gpu::mem::held::held());
        super::super::super::d3d12x::select(super::Layer::Lgx).unwrap();
        assert!(on() && ring::on());
        super::reserve_g_slot();
        let started = std::time::Instant::now();
        // (As in a run, other threads start meanwhile: each stack is a reservation that could take the place.)
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    let _ = std::thread::Builder::new().stack_size(4 << 20).spawn(|| std::thread::sleep(std::time::Duration::from_millis(20)));
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            });
            crate::lgx::prepare_host();
            done.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        println!("the host was made in {:?}", started.elapsed());
        const M: usize = 1 << 20;
        // (length, protection, whether it is card memory)
        let pieces = [(10 * M, 0x1004, false), (M, 0x1404, true), (27 * M, 0x8404, true), (47 * M, 0x2404, true), (100 * M, 0x2004, false)];
        let all: usize = pieces.iter().map(|p| p.0).sum();
        assert_eq!(all, 193_986_560);
        let base = XMemVirtualAlloc(null_mut(), all, 0x42000, 7, 1) as usize;
        assert_eq!(base, 0x8010_0000);
        let starts: Vec<usize> = pieces.iter().scan(base, |at, p| { *at += p.0; Some(*at - p.0) }).collect();
        for (&at, p) in starts.iter().zip(&pieces).take(4) {
            assert_eq!(super::virtual_free(at as *mut _, p.0, 0x8002), 1);
        }
        for (&at, p) in starts.iter().zip(&pieces) {
            assert_eq!(XMemVirtualAlloc(at as *mut _, p.0, 0x2040_6000, 39, p.1) as usize, at);
        }
        let mut n = all / 0x1_0000;
        let mut pages = vec![0usize; n];
        assert_eq!(XMemAllocatePhysicalPages(640, &mut n, pages.as_mut_ptr()), 1);
        let mut next = 0;
        for k in [3, 4, 0, 1, 2] {
            let count = pieces[k].0 / 0x1_0000;
            assert_eq!(XMemMapPhysicalPages(starts[k] as *mut _, count, pages[next..].as_ptr()) as usize, starts[k]);
            next += count;
        }
        // The first and the last word of each piece, and the middle.
        let at: Vec<u64> = starts.iter().zip(&pieces).flat_map(|(&s, p)| [s, s + p.0 / 2, s + p.0 - 4]).map(|a| a as u64).collect();
        for (k, &a) in at.iter().enumerate() {
            // SAFETY: the title's memory, mapped above.
            unsafe { (a as *mut u32).write_volatile(0xA000 + k as u32) };
            assert_eq!(unsafe { (a as *const u32).read_volatile() }, 0xA000 + k as u32);
        }
        // (The view heap is the CPU's RAM: the card sees what our writers tell of, and all there was at the first look.)
        let seen = ring::card_words(&at);
        assert_eq!(seen[3..], (3..15).map(|k| 0xA000 + k).collect::<Vec<u32>>());
        lgx_gpu::mem::written(base as u64, pieces[0].0 as u64);
        assert_eq!(ring::card_words(&at)[..3], [0xA000, 0xA001, 0xA002]);
        for (k, p) in pieces.iter().enumerate() {
            assert_eq!(slow_to_read(at[3 * k], 4), p.2, "piece {k}");
        }
        let heap = lgx_gpu::host::vk().unwrap();
        heap.memory.show(base as u64, 38 << 20).unwrap();
        let table = ring::tables(4 << 20).unwrap();
        // SAFETY: committed memory of ours.
        unsafe { (table as *mut u32).write_volatile(77) };
        assert_eq!(ring::card_words(&[table]), [77]);
        // The title takes it down piece by piece.
        for (&at, p) in starts.iter().zip(&pieces) {
            assert!(!XMemMapPhysicalPages(at as *mut _, p.0 / 0x1_0000, std::ptr::null()).is_null());
        }
    }
}
