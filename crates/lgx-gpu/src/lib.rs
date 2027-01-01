//! The lgx render layer: the title's D3D12.X device on Vulkan (`lgx-vk`), every title call recorded on the title's
//! own thread straight into a Vulkan command buffer, title memory read by the card where it lives, the title's
//! descriptors written card-native, and the title's programs translated by `lgx-isa` into carrier pipelines.
//!
//! Chosen at startup with `LUMEGX_RENDER=lgx` or `larp run --render lgx`;
//! off by default. Device creation makes the host device ([`host::Host`])
//! behind the object model ([`sub::HostQueues`]).
//!
//! This crate never depends on `larp-gpu`: the two layers build side by
//! side and meet only at [`larp_core::render`].

pub mod capture;
mod caption;
pub mod counters;
pub mod desc;
pub mod diag;
pub mod hook;
pub mod host;
pub mod mem;
pub mod obj;
pub mod late;
pub mod pacing;
pub mod pso;
pub mod rec;
pub mod setup;
pub mod stream;
pub mod sub;
pub mod tex;
pub mod trees;

use std::ops::Range;
use std::sync::LazyLock;

use larp_core::render::{Hook, HleExport, RemapEvent, RenderLayer};
use lgx_present::{HostAccess, ListAccess};
use windows::Win32::Graphics::Direct3D12::{ID3D12CommandQueue, ID3D12Device};

/// The layer, as the system layer sees it.
#[derive(Debug, Clone, Copy, Default)]
pub struct Lgx;

/// The layer's own `d3d12_xs.dll` entries. Virtual memory setup, root
/// signature serialization (`lgx-gpu-common`) and the device id are
/// layer-neutral: the system layer serves the same ones beta2 does.
static EXPORTS: LazyLock<[HleExport; 1]> = LazyLock::new(|| {
    [HleExport {
        name: "D3D12XboxCreateDevice",
        address: obj::create_device as *const () as usize,
    }]
});

impl RenderLayer for Lgx {
    fn exports(&self) -> &'static [HleExport] {
        &*EXPORTS
    }

    /// Records the reservation and its class: physical pages
    /// first mapped in a class the card reads live in that slot's window
    /// (`mem::TitleMemory::page_home`); committed GPU memory was served
    /// already by the system layer's call to `mem::TitleMemory::reserve_served`.
    fn reserved(&self, base: u64, len: u64, kind: u32, flags: u64, protect: u32, title_placed: bool) {
        let class = mem::title().reserved(base, len, kind, flags, protect);
        diag::xmem_flags(base, len, flags);
        tracing::debug!(
            base = format_args!("{base:#x}"),
            len,
            kind = format_args!("{kind:#x}"),
            flags = format_args!("{flags:#x}"),
            protect = format_args!("{protect:#x}"),
            title_placed,
            ?class,
            "lgx mem: title reservation"
        );
    }

    /// The linearity check: pages the windows do not hold where
    /// they are mapped are counted; the card does not see them there.
    fn remapped(&self, ev: &RemapEvent) {
        // The card's view of the range follows the pages now mapped there.
        mem::title().remapped(ev.range.clone());
        if ev.nonlinear == 0 {
            return;
        }
        let total = mem::title().counts().nonlinear_pages.fetch_add(ev.nonlinear, std::sync::atomic::Ordering::Relaxed) + ev.nonlinear;
        if total == ev.nonlinear || total.is_power_of_two() {
            tracing::warn!(
                from = format_args!("{:#x}", ev.range.start),
                to = format_args!("{:#x}", ev.range.end),
                pages = ev.nonlinear,
                total,
                "lgx mem: physical pages mapped where their window does not hold them (the card reads other bytes there)"
            );
        }
    }

    /// Title memory is the card's in place; counted on its end. The
    /// texture watch opens the range across the write (a kernel write into a
    /// read-only page fails) and marks it written at its end.
    fn kernel_write(&self, range: Range<u64>, begin: bool) {
        if !begin {
            mem::written(range.start, range.end.saturating_sub(range.start));
            tex::announce(range.start, range.end.saturating_sub(range.start), tex::image::Source::Wrote);
            mem::title().counts().kernel_writes.fetch_add(range.end.saturating_sub(range.start), std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn wait_until_all_made(&self) {}

    /// At the end of a run: the counters TSV's last rows (`lgx.counters`).
    fn save_pipeline_cache(&self) {
        counters::finish();
    }

    fn ask_texture_drop(&self, _levels: u32) {}

    fn texture_drop_status(&self) -> String {
        String::new()
    }

    fn wants(&self, hook: Hook) -> bool {
        match hook {
            Hook::StreamPager
            | Hook::Mips
            | Hook::Copyback
            | Hook::StreamedFinal
            | Hook::VideoPlanes
            | Hook::FenceWait
            | Hook::Reflex
            | Hook::RenderPhases
            | Hook::RenderPhasesCreate
            | Hook::Upscaler
            | Hook::Capacities
            | Hook::RangeAllocator
            | Hook::RecordingThreads => true,
            Hook::HeapEvents => mem::ring::feeds(),
            Hook::Pieces
            | Hook::GlobalTables
            | Hook::DescriptorTables
            | Hook::ConstantUploads
            | Hook::WcheapFinal
            | Hook::ViewPoolFree
            | Hook::Bvh => false,
        }
    }
}

/// The present side's view of the layer (`lgx-present`): the
/// host device and graphics queue once device creation made them (asking
/// never makes them). The host
/// list at a title list's point (`with_list`, R15) is not served yet: none.
impl HostAccess for Lgx {
    /// No D3D12 device: the present path is the layer's own Vulkan swapchain ([`obj::present`]).
    fn device(&self) -> Option<&ID3D12Device> {
        None
    }

    fn graphics_queue(&self) -> Option<&ID3D12CommandQueue> {
        None
    }

    fn with_list(&self, _title_list: usize, _f: &mut dyn FnMut(&mut dyn ListAccess)) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_only_device_creation() {
        let exports = Lgx.exports();
        assert_eq!(exports.len(), 1);
        assert_eq!(exports[0].name, "D3D12XboxCreateDevice");
        assert_eq!(exports[0].address, obj::create_device as *const () as usize);
    }

    #[test]
    fn device_creation_fails_and_clears_the_out_pointer() {
        use std::ptr::{null, null_mut};
        let mut out = std::ptr::dangling_mut::<std::ffi::c_void>();
        // SAFETY: `out` is a local pointer slot.
        let hr = unsafe { obj::create_device(null(), null(), null(), &mut out) };
        assert_eq!(hr, obj::E_FAIL);
        assert!(out.is_null());
        // SAFETY: a null out pointer is allowed, and not written.
        let hr = unsafe { obj::create_device(null(), null(), null(), null_mut()) };
        assert_eq!(hr, obj::E_FAIL);
    }

    #[test]
    fn host_access_has_no_device_or_list_yet() {
        let host: &dyn HostAccess = &Lgx;
        assert!(host.device().is_none());
        assert!(host.graphics_queue().is_none());
        assert!(!host.with_list(0x1000, &mut |_| unreachable!()));
    }

    #[test]
    fn drops_the_beta2_binding_hooks() {
        for hook in [Hook::Pieces, Hook::DescriptorTables, Hook::Bvh] {
            assert!(!Lgx.wants(hook), "{hook:?}");
        }
        assert!(Lgx.wants(Hook::FenceWait));
    }
}
