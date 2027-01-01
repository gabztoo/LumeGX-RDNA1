//! What the system layer does for the lgx render layer at the title hooks it keeps or adds: every
//! path here runs only when lgx is selected ([`on`]); with beta2 (the default) the hooks take the paths they always
//! had, and nothing in this module is reached.
//!
//! - [`bvh`]: the title's calls into its ray-tracing structure builder (`XboxBvhBuilder.dll`), observed for the
//!   address-width check and passed to the builder as they came.
//! - [`constants`]: the title's constant heap, and an overflow for the blocks it cannot place.
//! - [`gate`]: the title's memory-gate store, followed by a check of the layer's held gates.
//! - [`memory`]: the memory hooks (pager, streamed chunks, landed storage reads, video planes, copyback) handing
//!   what they hear to the layer's receivers.

pub mod bvh;
pub mod constants;
pub mod gate;
pub mod memory;
pub mod mips;
mod mvfg;
pub mod upscale;

use larp_core::render::Layer;
pub use lgx_gpu::trees::light_preference;

/// Whether the lgx render layer is selected.
pub fn on() -> bool {
    crate::modules::d3d12x::selected() == Layer::Lgx
}

/// Whether this layer draws the light without rays: nothing reads the title's ray-tracing scene then.
pub fn simple_light() -> bool {
    on() && lgx_gpu::trees::simple()
}

/// [`simple_light`], for what is placed before the title runs.
pub fn simple_light_at_start() -> bool {
    on() && lgx_gpu::trees::simple_at_start()
}

/// How the light chosen stands on this layer, as a line for the settings menu; empty where it is drawn.
pub fn light_status() -> String {
    status_of(lgx_gpu::trees::light(), lgx_gpu::trees::simple_asked()).map_or_else(String::new, |key| larp_core::i18n::text(key).to_owned())
}

fn status_of(drawn: lgx_gpu::trees::Light, simple_asked: bool) -> Option<&'static str> {
    use lgx_gpu::trees::Light;
    match drawn {
        Light::None => Some("status.light_left_out"),
        Light::Simple if !simple_asked => Some("status.light_no_rays"),
        _ => None,
    }
}

#[cfg(test)]
#[test]
fn the_menu_says_where_another_light_is_drawn() {
    use lgx_gpu::trees::Light;
    assert_eq!((status_of(Light::Simple, true), status_of(Light::Programs, false), status_of(Light::Card, false)), (None, None, None));
    assert!(status_of(Light::None, true).is_some() && status_of(Light::Simple, false).is_some());
}

/// Whether the streamed-texture back end serves the title's mip residency: lgx, with `LGX_STREAM` on.
pub fn stream_on() -> bool {
    crate::mips::routes(on(), lgx_gpu::stream::enabled())
}

/// The title's view-slot pool, replaced and checked (`lgx_gpu::desc::slots`).
pub use lgx_gpu::desc::slots;

/// Sets the layer's switches that are on by themselves on this PC's card.
pub use lgx_gpu_common::by_card::{set as switches_by_card, set_recorder as recorder_by_card};

/// Takes our own Vulkan driver for this process, where that is asked for.
pub use lgx_gpu_common::own_driver::choose as choose_driver;

/// Runs the process once more with the title's 32-bit addresses held from its start, where that is needed.
pub use lgx_gpu::mem::held::again;

/// Whether this PC makes the layer's device: the card and its driver, or why not.
pub use lgx_gpu::host::check;

/// Makes the lgx host device before the title runs (`lgx_gpu::host::Host::prepare`).
pub fn prepare_host() {
    lgx_gpu::mem::ring::feed_by(lgx_gpu::mem::ring::Feed {
        claim: larp_gpu::heapfeed::claimed_by_layer,
        // SAFETY: the layer's own mapping of card memory for the title's frame heaps, of their length, kept for the run
        // and written by the feed alone; the ring starts it once, and only if it was claimed.
        start: |from, to, into| unsafe { larp_gpu::heapfeed::feed_layer(from as usize, to as usize, into as usize) },
        wrote: |at, len| larp_gpu::heapfeed::written(at as usize, len as usize, larp_gpu::heapfeed::Event::Layer),
    });
    lgx_gpu::host::Host::prepare();
    if larp_core::switch::on("LGX_MENU_PACING") {
        lgx_gpu::pacing::pacing().use_intervals(larp_gpu::frame::vulkan_interval);
    }
    larp_gpu::latetick::by_vulkan();
    lgx_gpu::late::tell(lgx_gpu::late::Told {
        wanted: larp_gpu::latetick::wanted,
        begins: || {
            larp_gpu::inputage::submit_begins();
            larp_gpu::latetick::submit_begins();
        },
        slept: larp_gpu::latetick::slept,
        line: larp_gpu::latetick::line,
        idle: larp_gpu::latetick::idle,
        age: || {
            larp_gpu::inputage::line();
            larp_gpu::inputage::age_presented()
        },
    });
    if lgx_gpu::obj::present::overlay_enabled() {
        lgx_gpu::counters::on_snapshot(|s| {
            static CARD: std::sync::Once = std::sync::Once::new();
            if let Some(host) = lgx_gpu::host::vk_made() {
                // (For the system's word on how busy the card is.)
                CARD.call_once(|| {
                    if let Some((low, high)) = lgx_gpu::mem::report::card_number(host) {
                        larp_gpu::overlay::gpu::adapter(low, high);
                    }
                });
            }
            let making = if lgx_gpu::pso::table::held() { 0 } else { lgx_gpu::pso::table::counts()[2] };
            larp_gpu::overlay::perf::vulkan_frame(vulkan_figures, s.get(lgx_gpu::counters::Counter::ChunkCopyKib), making);
        });
    }
}

fn vulkan_figures() -> Option<larp_gpu::overlay::perf::VulkanFigures> {
    let host = lgx_gpu::host::vk_made()?;
    let mut totals = [(0u64, 0u64); 2];
    for (used, budget, local) in host.dev.heap_budgets() {
        let entry = &mut totals[usize::from(local)];
        entry.0 += used;
        entry.1 += budget;
    }
    use larp_gpu::overlay::perf::{VulkanFigures, VulkanLight};
    use lgx_gpu::trees::Light;
    let held = lgx_gpu::mem::report::held(host);
    Some(VulkanFigures {
        adapter: host.caps.adapter_name.to_string(),
        local: totals[1],
        shared: totals[0],
        target: lgx_gpu::mem::report::target(host, totals[1].1),
        streamed: held.streamed,
        textures: held.textures,
        title_memory: held.title_memory,
        fed_heap: held.fed_heap,
        ray_tracing: held.ray_tracing,
        bind: held.bind,
        free: held.free,
        light: match lgx_gpu::trees::light() {
            Light::Card => VulkanLight::Card,
            Light::Programs => VulkanLight::Shaders,
            Light::Simple => VulkanLight::Simple,
            Light::None => VulkanLight::None,
        },
        builds: lgx_gpu::trees::BUILT.load(std::sync::atomic::Ordering::Relaxed),
        pipelines: lgx_gpu::pso::table::counts(),
    })
}

/// Whether the write-combined heap is to be committed as the title's allocator hands it out (`LGX_HEAP_ON_DEMAND`).
pub fn heap_on_demand() -> bool {
    larp_core::switch::on("LGX_HEAP_ON_DEMAND")
}

/// The allocator handed out `[at, at + len)`: its pages get memory before the caller has the address.
pub fn handed_out(at: u64, len: u64) {
    if at != 0 {
        lgx_gpu::mem::title().handed_out(at, len);
    }
}

/// The title's write-combined heap laid out by what each allocation is for (`LGX_CARD_HEAP_MIB`).
pub use lgx_gpu::mem::{apart, by_class};

/// Whether that is asked for.
pub fn heap_by_class() -> bool {
    std::env::var(lgx_gpu::mem::CARD_HEAP).is_ok_and(|v| !v.trim().is_empty())
}

/// Whether `[at, at + len)` is committed, readable memory (a check before reading a pointer the title passed when
/// its layout is inferred, not read in the title's code).
pub(crate) fn readable(at: usize, len: usize) -> bool {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_GUARD, PAGE_NOACCESS, VirtualQuery,
    };
    if at == 0 || len == 0 {
        return false;
    }
    let Some(end) = at.checked_add(len) else { return false };
    let mut p = at;
    while p < end {
        // SAFETY: a query into a local; any address may be asked.
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        let got = unsafe { VirtualQuery(p as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
        if got == 0 || info.State != MEM_COMMIT || info.Protect & (PAGE_NOACCESS | PAGE_GUARD) != 0 || info.Protect == 0 {
            return false;
        }
        p = info.BaseAddress as usize + info.RegionSize;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{on, readable};

    #[test]
    fn lgx_paths_are_off_under_beta2() {
        assert!(!on(), "no test selects a layer: beta2");
    }

    #[test]
    fn readable_knows_a_live_block_from_null_and_free_memory() {
        let block = vec![0u8; 4096];
        assert!(readable(block.as_ptr() as usize, block.len()));
        assert!(!readable(0, 8));
        assert!(!readable(block.as_ptr() as usize, 0));
        assert!(!readable(usize::MAX - 4, 8), "wraps");
    }
}
