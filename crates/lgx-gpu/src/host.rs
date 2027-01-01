//! The host device: the Vulkan card (`lgx_vk`), title memory in place on it, card-native descriptors, the
//! GFX10 → GFX12 buffer format table, pipelines from translated binaries, and the caps read once ([`Caps`]).
//!
//! One per process, made at the first ask ([`Host::get_or_create`], or [`vk`]): by [`Host::prepare`] before the title
//! runs, or by the title's first reservation, whichever comes first. A failure is kept and returned again.

use std::sync::{Arc, OnceLock};

use lgx_vk::desc::{Descriptors, FormatTable};
use lgx_vk::mem::TitleMemory;
use lgx_vk::pipeline::Pipelines;

/// Title pages the card has nothing for show zeros, whatever kind of load reads them ([`TitleMemory::fill_empty`]).
pub const FILL_EMPTY: &str = "LGX_FILL_EMPTY";

/// On wherever memory can lie under more than one page, unless switched off.
pub fn fills_empty(dev: &lgx_vk::Device) -> bool {
    larp_core::switch::on_or(FILL_EMPTY, dev.caps.sparse_aliased)
}

/// Zeros also in the gaps of the title's window, where it never had memory. Asked for with the console's own code, which
/// checks no address it reads.
pub const FILL_GAPS: &str = "LGX_FILL_GAPS";

/// Whether [`FILL_GAPS`] holds.
pub fn fills_gaps() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on_or(FILL_GAPS, crate::pso::native::asked()))
}

/// The first 4 GiB are shown a second time, [`LOW_AT`], with zeros where the title has nothing, and the scalar loads of the
/// console's own code from them go there ([`lgx_isa::navi10::translate`]). The title reads at offsets from pointers that are
/// null, and nobody can have those addresses themselves: AMD's driver ends the process that asks for them.
pub const LOW_READS: &str = "LGX_LOW_READS";

/// Where: right below the title's window, whose first page is what a read past the end of them meets. In steps of 4 GiB.
const LOW_AT: u8 = 0x3F;

/// Why there is no host device.
#[derive(Clone, Debug, thiserror::Error)]
pub enum HostError {
    #[error("lgx host: no Vulkan card: {0}")]
    NoCard(String),
    #[error("lgx host: {0}")]
    Vulkan(String),
}

/// What the layer reads of the card.
#[derive(Clone, Debug, Default)]
pub struct Caps {
    pub adapter_name: String,
    pub driver: String,
    pub rebar: bool,
    pub mesh_shaders: bool,
    pub ray_query: bool,
    pub anti_lag: bool,
}

impl Caps {
    fn of(c: &lgx_vk::device::Caps) -> Caps {
        Caps {
            adapter_name: c.name.clone(),
            driver: c.driver_info.clone(),
            rebar: c.rebar_type.is_some(),
            mesh_shaders: c.mesh_shader,
            ray_query: c.ray_query,
            anti_lag: c.anti_lag,
        }
    }

    pub fn rebar(&self) -> bool {
        self.rebar
    }

    pub fn mesh_shaders(&self) -> bool {
        self.mesh_shaders
    }
}

/// The host: the card and what the layer keeps on it.
pub struct Host {
    pub dev: Arc<lgx_vk::Device>,
    pub dispatch_limits: Option<[u32; 3]>,
    pub memory: Arc<TitleMemory>,
    pub(crate) wc: Option<crate::mem::wc::Heap>,
    /// The title's write-combined heap with parts of it in card memory, where it is not all there.
    pub(crate) wc_parts: Option<crate::mem::wc::Mixed>,
    pub desc: Descriptors,
    /// The format table at its fixed address (`None` where the address was taken: raw V#s keep the console format).
    pub format_table: Option<FormatTable>,
    pub pipelines: Pipelines,
    pub caps: Caps,
    /// Why a program must not read an address unchecked: what has no zeros under it. `None`: it may.
    pub unsafe_reads: Option<String>,
    /// Where the console's own code finds the first 4 GiB for its scalar loads ([`LOW_READS`]).
    pub low: Option<u8>,
}

static HOST: OnceLock<Result<Host, HostError>> = OnceLock::new();

/// Tells the device's maker what this run asks of it.
fn ask_of_device() {
    // (Only programs in machine code are fitted to what the driver tells of its own.)
    lgx_vk::device::NO_SHADER_INFO.store(crate::pso::spirv::on(), std::sync::atomic::Ordering::Relaxed);
    lgx_vk::device::TREES.store(crate::trees::request_native(), std::sync::atomic::Ordering::Relaxed);
    lgx_vk::device::BUFFER_ROUTE.store(crate::pso::spirv::on(), std::sync::atomic::Ordering::Relaxed);
    lgx_vk::device::CARD_GIB.store(crate::mem::heap::card_gib(), std::sync::atomic::Ordering::Relaxed);
    // (On a card of 15 GiB or more only where it is asked for: nothing gets full there.)
    let ranks_below = if larp_core::switch::is_set("LGX_MEMORY_PRIORITY") { if larp_core::switch::on("LGX_MEMORY_PRIORITY") { u64::MAX } else { 0 } } else { 15 };
    lgx_vk::device::RANKS_BELOW_GIB.store(ranks_below, std::sync::atomic::Ordering::Relaxed);
    lgx_vk::device::PLAIN_CACHE.store(larp_core::switch::on("LGX_PLAIN_CACHE"), std::sync::atomic::Ordering::Relaxed);
    // (`LGX_CRASH_LABELS`: labels in the form AMD's crash analysis shows.)
    let crash = larp_core::switch::on("LGX_CRASH_LABELS");
    lgx_vk::submit::LABEL_REGIONS.store(crash, std::sync::atomic::Ordering::Relaxed);
    lgx_vk::device::LABELS.store(crash || larp_core::switch::on_or("LGX_LABELS", false), std::sync::atomic::Ordering::Relaxed);
}

/// Makes the device as the run would, and lets it go: the card and its driver, or why there is none. For a process of its own.
pub fn check() -> Result<String, HostError> {
    ask_of_device();
    let dev = lgx_vk::Device::new().map_err(|e| HostError::NoCard(e.to_string()))?;
    if dev.caps.card.generation != Some(lgx_vk::card::Generation::Gfx10_1) {
        return Err(HostError::NoCard(format!("the Vulkan layer is made for Radeon RX 5000 cards, and this is {}", dev.caps.name)));
    }
    if dev.buffer_route.is_none() {
        return Err(HostError::NoCard(format!("driver {} has no descriptor buffers", dev.caps.driver_info)));
    }
    Ok(format!("{}, driver {} {}", dev.caps.name, dev.caps.driver_version, dev.caps.driver_info))
}

/// The process's host; `None` without a usable card (logged once).
pub fn vk() -> Option<&'static Host> {
    Host::get_or_create().ok()
}

/// The host if it was made; never makes it.
pub fn vk_made() -> Option<&'static Host> {
    Host::get()
}

impl Host {
    /// The run's host, made at the first call.
    pub fn get_or_create() -> Result<&'static Host, HostError> {
        Self::init(false)
    }

    fn init(startup: bool) -> Result<&'static Host, HostError> {
        HOST.get_or_init(|| {
            let started = std::time::Instant::now();
            let host = Host::create(startup)?;
            let c = &host.caps;
            tracing::info!(
                card = %c.adapter_name,
                driver = %c.driver,
                rebar = c.rebar,
                mesh = c.mesh_shaders,
                ray_query = c.ray_query,
                format_table = host.format_table.is_some(),
                ms = started.elapsed().as_millis() as u64,
                "lgx host: Vulkan device made"
            );
            if host.dev.lgxd.is_none() && lgx_gpu_common::own_driver::asked() {
                tracing::warn!("lgx host: LGX_DRIVER is set, but this is not our own driver (the Vulkan loader takes none that way in a process with administrator rights)");
            }
            Ok(host)
        })
        .as_ref()
        .map_err(Clone::clone)
    }

    /// The run's host, if [`Host::get_or_create`] has made it.
    pub fn get() -> Option<&'static Host> {
        HOST.get().and_then(|h| h.as_ref().ok())
    }

    fn create(startup: bool) -> Result<Host, HostError> {
        ask_of_device();
        let request = crate::mem::wc::Heap::requested(startup);
        let mut high = crate::mem::wc::High::default();
        if request.is_some() {
            high.hold(65536, crate::mem::WINDOW.start);
            high.hold(1 << 40, 0x7fff_ffff_0000);
        }
        let dev = lgx_vk::Device::shared().ok_or_else(|| HostError::NoCard("no AMD Vulkan device with the extensions lgx needs".into()))?;
        let memory = TitleMemory::new(&dev).map_err(|e| HostError::Vulkan(e.to_string()))?;
        crate::mem::ring::place(&memory);
        let wc = request.and_then(|len| {
            high.hold(crate::mem::wc::END, 1 << 40);
            crate::mem::wc::Heap::make(&memory, &dev, len)
        });
        drop(high);
        let wc_parts = if startup && wc.is_none() { crate::mem::wc::Mixed::make(&memory, &dev) } else { None };
        // The title's GPU addresses, claimed before the driver allocates anything of the title's: the window above
        // 4 GiB and the G slot (32-bit memory).
        let g = crate::mem::title().g_range();
        let started = std::time::Instant::now();
        let filled = fills_empty(&dev);
        if filled {
            memory.fill_empty().map_err(|e| HostError::Vulkan(format!("no zeros under empty title pages: {e}")))?;
        }
        let window = crate::mem::WINDOW;
        let (lo, hi) = wc.as_ref().map_or((window.end, window.end), |h| (h.at, h.at + h.len));
        for w in [window.start..lo, hi..window.end, g.clone()].into_iter().filter(|w| !w.is_empty()) {
            memory.claim(w.start, w.end - w.start).map_err(|e| HostError::Vulkan(format!("title window {:#x}..{:#x} not claimed: {e}", w.start, w.end)))?;
        }
        let low = (filled && larp_core::switch::on_or(LOW_READS, crate::pso::native::asked())).then(|| memory.show_low(&g, LOW_AT)).and_then(|r| match r {
            Ok(()) => Some(LOW_AT),
            Err(e) => {
                tracing::error!("lgx host: no second view of the first 4 GiB ({LOW_READS}): {e}");
                None
            }
        });
        if filled {
            // (All of the G slot: programs read it by scalar loads ([`crate::pso::spirv`]). The window gets its zeros where
            // the title reserves.)
            memory.back_empty(g.start, g.end - g.start).map_err(|e| HostError::Vulkan(format!("no zeros under empty title pages: {e}")))?;
            tracing::info!(ms = started.elapsed().as_millis() as u64, "lgx host: empty title pages show zeros of ours ({FILL_EMPTY})");
        }
        let unsafe_reads = (!filled).then(|| format!("empty title pages have no zeros under them ({FILL_EMPTY})"));
        tracing::info!(window = format_args!("{:#x}..{:#x}", crate::mem::WINDOW.start, crate::mem::WINDOW.end), g = format_args!("{:#x}..{:#x}", g.start, g.end), "lgx host: title GPU addresses claimed");
        if crate::pso::spirv::on() {
            memory.view_as_heap(g.start, g.end - g.start).map_err(|e| HostError::Vulkan(format!("the title's descriptor heaps have no view: {e}")))?;
            if memory.own_descriptors_on_card() {
                crate::mem::proof::holds(crate::mem::proof::DESCRIPTORS);
            } else {
                crate::mem::proof::void("the layer's own descriptors lie in RAM");
            }
        }
        if let Err(e) = lgx_vk::desc::FormatTable::place_zero_page(&memory) {
            tracing::error!("lgx host: no zero page for null reads: {e}");
        }
        if crate::pso::spirv::on()
            && let Err(e) = crate::pso::spirv::place_pages(&memory)
        {
            tracing::error!("lgx host: no memory for the pages programs read and write beside the title's: {e}");
        }
        let desc = Descriptors::new(&dev);
        let format_table = match FormatTable::place(&desc, &memory) {
            Ok(t) => Some(t),
            Err(e) => {
                tracing::error!("lgx host: no format table: {e}");
                None
            }
        };
        crate::pso::cache::keep_pipelines(&dev);
        let pipelines = Pipelines::new(&dev, crate::pso::cache::dir().map(|d| d.join("carriers")), lgx_vk::desc::FORMAT_TABLE_VA);
        let dispatch_limits = larp_core::switch::on("LGX_GUARD_DISPATCH").then(|| {
            // SAFETY: the physical device belongs to this live instance.
            unsafe { dev.instance.get_physical_device_properties(dev.pd) }.limits.max_compute_work_group_count
        });
        Ok(Host { wc, wc_parts, dispatch_limits, caps: Caps::of(&dev.caps), dev, memory, desc, format_table, pipelines, unsafe_reads, low })
    }

    /// Makes the run's host now, before the title runs (the runner calls it): a driver's start can take seconds, and
    /// made at the title's own device creation that time runs under the title's 30 s hang watchdog. Logged with its
    /// time.
    pub fn prepare() {
        let started = std::time::Instant::now();
        match Self::init(true) {
            Ok(_) => tracing::info!(ms = started.elapsed().as_millis() as u64, "lgx host: made before the title runs"),
            Err(e) => tracing::error!(error = %e, "lgx host: not made before the title runs; title memory stays off the card"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The host on the card: made once, title memory at a title address in place (skipped without a card).
    #[test]
    fn the_host_serves_title_memory_in_place() {
        let Some(host) = vk() else {
            eprintln!("skipped: no Vulkan card");
            return;
        };
        assert!(std::ptr::eq(host, vk_made().unwrap()));
        assert!(!host.caps.adapter_name.is_empty());
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        let len = 1u64 << 20;
        // SAFETY: plain allocation of our own.
        let at = unsafe { VirtualAlloc(std::ptr::null(), len as usize, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as u64;
        assert_ne!(at, 0);
        let base = at.next_multiple_of(lgx_vk::mem::PAGE);
        let n = (at + len - base) & !(lgx_vk::mem::PAGE - 1);
        if host.memory.reserve(base, n, lgx_vk::mem::Placement::Host).is_ok() {
            host.memory.commit(base, n).unwrap();
            assert_eq!(host.memory.resolve(base + 8), Some((base, Some(lgx_vk::mem::Placement::Host))));
            host.memory.release(base).unwrap();
        }
        // SAFETY: ours, released whole.
        unsafe { VirtualFree(at as *mut _, 0, MEM_RELEASE) };
    }
}
