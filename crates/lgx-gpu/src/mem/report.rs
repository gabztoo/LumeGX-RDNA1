//! The card memory report (every 30 s): what the driver says the process uses of each heap and its budget, beside
//! what lgx holds by kind (card images live and in the grave, the title memory's VRAM blocks and ReBAR, host buffers).

use std::sync::atomic::{AtomicU64, Ordering};

/// Programs translated that walk the title's trees by themselves, and so find an empty one.
pub static WALKERS: AtomicU64 = AtomicU64::new(0);

/// Starts the reporter once.
pub fn start() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new().name("lgx mem report".into()).spawn(|| {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(30));
                report();
            }
        });
    });
}

/// What the layer aims to stay under on the card, of a budget.
pub fn target(host: &crate::host::Host, budget: u64) -> u64 {
    let heaps = host.dev.mem_props.memory_heaps_as_slice().iter();
    let size = heaps.filter(|h| h.flags.contains(ash::vk::MemoryHeapFlags::DEVICE_LOCAL)).map(|h| h.size).max().unwrap_or(0);
    budget.saturating_sub(super::heap::headroom(size))
}

/// The card's number for Windows, low and high half.
pub fn card_number(host: &crate::host::Host) -> Option<(u32, i32)> {
    lgx_vk::seat::luid(&host.dev).map(|l| (l.LowPart, l.HighPart))
}

/// The layer's memory on the card by what it is for, without what is free in its blocks, for the performance panel.
#[derive(Debug, Clone, Copy, Default)]
pub struct Held {
    pub streamed: u64,
    pub textures: u64,
    pub title_memory: u64,
    pub fed_heap: u64,
    pub ray_tracing: u64,
    /// Buffers and small images of the layer's own.
    pub bind: u64,
    pub free: u64,
}

pub fn held(host: &crate::host::Host) -> Held {
    use lgx_vk::ledger::Owner;
    let bytes = lgx_vk::ledger::bytes();
    let of = |o: Owner| bytes[o as usize];
    let (taken, out) = host.memory.vram_blocks();
    let free = [super::moved::free_on_card().min(of(Owner::Slabs)), super::heap::free_on_card().min(of(Owner::Images)), taken.saturating_sub(out).min(of(Owner::TitleBlocks))];
    Held {
        streamed: of(Owner::Slabs) - free[0],
        textures: of(Owner::Images) - free[1] + of(Owner::Targets),
        title_memory: of(Owner::TitleBlocks) - free[2],
        fed_heap: of(Owner::Mapped),
        ray_tracing: of(Owner::Trees),
        bind: of(Owner::Buffers) + of(Owner::Untiler) + of(Owner::Other),
        free: free.iter().sum(),
    }
}

/// Every allocation of the layer on the card, by owner, and what the driver says is in use past them: its own memory
/// (pipelines' code, scratch, command memory and the like).
fn owners(host: &crate::host::Host) {
    use lgx_vk::ledger::{self, Owner};
    let mib = |b: u64| b >> 20;
    let held = ledger::bytes();
    let used: u64 = host.dev.heap_budgets().iter().filter(|h| h.2).map(|h| h.0).sum();
    let swapchain = ledger::SWAPCHAIN_BYTES.load(Ordering::Relaxed);
    let counted = held.iter().sum::<u64>() + swapchain;
    let of = |o: Owner| mib(held[o as usize]);
    tracing::info!(
        images_mib = of(Owner::Images),
        targets_mib = of(Owner::Targets),
        slabs_mib = of(Owner::Slabs),
        title_blocks_mib = of(Owner::TitleBlocks),
        mapped_mib = of(Owner::Mapped),
        buffers_mib = of(Owner::Buffers),
        untiler_mib = of(Owner::Untiler),
        trees_mib = of(Owner::Trees),
        other_mib = of(Owner::Other),
        swapchain_mib = mib(swapchain),
        driver_mib = mib(used.saturating_sub(counted)),
        heap_used_mib = mib(used),
        pipelines = ledger::PIPELINES.load(Ordering::Relaxed),
        pipeline_binaries_mib = mib(ledger::PIPELINE_BINARY_BYTES.load(Ordering::Relaxed)),
        "lgx mem: card allocations by owner"
    );
}

static ALSO: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// `f` says its part in each report too (the streaming memory's, which is kept above this crate).
pub fn also(f: fn()) {
    let _ = ALSO.set(f);
}

fn report() {
    let Some(host) = crate::host::vk() else { return };
    let mib = |b: u64| b >> 20;
    let heaps: Vec<String> = host
        .dev
        .heap_budgets()
        .iter()
        .map(|&(used, budget, local)| format!("{}:{}/{}", if local { "vram" } else { "host" }, mib(used), mib(budget)))
        .collect();
    let (blocks, blocks_used) = host.memory.vram_blocks();
    let (shown, held) = host.memory.vram_shared();
    if shown > 0 {
        tracing::info!(addresses_mib = mib(shown), memory_mib = mib(held), "lgx mem: buffers of the title's render-target pool share card memory (LGX_POOL_BUFFERS_SHARED)");
    }
    let k = host.memory.counters();
    use crate::mem::retire::RETIRING_BYTES;
    use crate::tex::image::{LIVE_IMAGE_BYTES, LIVE_IMAGES};
    tracing::info!(
        heaps_used_over_budget_mib = %heaps.join(" "),
        images = LIVE_IMAGES.load(Ordering::Relaxed),
        images_mib = mib(LIVE_IMAGE_BYTES.load(Ordering::Relaxed)),
        retiring_mib = mib(RETIRING_BYTES.load(Ordering::Relaxed)),
        view_textures = crate::obj::resource::VIEW_TEXTURES_LIVE.load(Ordering::Relaxed),
        uploads_queued = crate::tex::image::queued().0,
        uploads_staged = crate::tex::image::queued().1,
        retire_pending = crate::mem::retire::pending_count(),
        title_textures_made = crate::obj::resource::TEXTURES_MADE.load(Ordering::Relaxed),
        title_textures_dropped = crate::obj::resource::TEXTURES_DROPPED.load(Ordering::Relaxed),
        tracked_addresses = crate::tex::image::tracked().0,
        tracked_alive = crate::tex::image::tracked().1,
        image_blocks_mib = mib(crate::mem::heap::BLOCK_BYTES.load(Ordering::Relaxed)),
        image_placed_mib = mib(crate::mem::heap::PLACED_BYTES.load(Ordering::Relaxed)),
        image_own_mib = mib(crate::mem::heap::OWN_BYTES.load(Ordering::Relaxed)),
        image_spilled_mib = mib(crate::mem::heap::SPILLED_BYTES.load(Ordering::Relaxed)),
        image_refused_for_budget = crate::mem::heap::REFUSED_FOR_BUDGET.load(Ordering::Relaxed),
        vram_blocks_mib = mib(blocks),
        vram_blocks_used_mib = mib(blocks_used),
        rebar_mib = mib(k.rebar),
        title_committed_mib = mib(k.committed),
        host_buffers_mib = mib(lgx_vk::device::HOST_BUFFER_BYTES[0].load(Ordering::Relaxed)),
        rebar_buffers_mib = mib(lgx_vk::device::HOST_BUFFER_BYTES[1].load(Ordering::Relaxed)),
        "lgx mem: card memory"
    );
    owners(host);
    crate::pso::drawn::report();
    crate::rec::leases::report();
    crate::mem::moved::report();
    crate::mem::target_pool::report();
    let walkers = WALKERS.load(Ordering::Relaxed);
    if walkers != 0 {
        tracing::info!(walkers, "lgx trees: programs that walk the empty tree by themselves");
    }
    let skips = crate::rec::skips::take();
    if !skips.is_empty() {
        tracing::info!(reasons = %skips.join("; "), "lgx: skipped since the last report");
    }
    if let Some(sites) = lgx_vk::submit::sites::take() {
        tracing::info!(sites = %sites, "lgx: barriers for all memory since the last report (LGX_BARRIER_SITES)");
    }
    let stepped: Vec<String> = crate::mem::title().stepped().iter().map(|&(len, held)| format!("{}/{}", mib(held), mib(len))).collect();
    tracing::info!(committed_of_mib = %stepped.join(" "), "lgx mem: areas committed in steps (by address, committed/total MiB)");
    if let Some(f) = ALSO.get() {
        f();
    }
    let c = crate::mem::title().counts();
    tracing::info!(
        remaps = c.remaps.load(Ordering::Relaxed),
        refreshes = c.refreshes.load(Ordering::Relaxed),
        parts = c.refreshed.load(Ordering::Relaxed),
        refresh_ms = c.refresh_us.load(Ordering::Relaxed) / 1000,
        longest_us_since_last = c.longest_refresh_us.swap(0, Ordering::Relaxed),
        bind_calls = k.bind_calls,
        binds = k.binds,
        bind_ms = k.bind_us / 1000,
        longest_bind_us = k.longest_bind_us,
        waits_ranges = c.card_waits.load(Ordering::Relaxed),
        waits_card_view = k.waits,
        "lgx mem: changes of the title's pages"
    );
    crate::sub::spent::report();
    crate::rec::capped::report();
    crate::rec::stream::report();
    if crate::stream::enabled() {
        crate::stream::facade::report();
    }
}
