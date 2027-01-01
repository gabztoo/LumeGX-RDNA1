//! `d3d12_xs.dll`: virtual memory setup, device creation, root signature
//! serialization, from the render layer chosen at startup ([`select`]):
//! beta2 (`larp-gpu`, the default) or lgx (`lgx-gpu`). The device and
//! everything it creates live in that layer.

use std::ffi::c_void;
use std::fmt;
use std::ops::Range;
use std::sync::{LazyLock, OnceLock};

use larp_core::render::{Hook, Layer, RemapEvent, RenderLayer};
use larp_gpu::device;
use lgx_gpu_common::object::{HRESULT, Iid, Object};

use crate::{HleExport, HleModule};

/// Device creation; first hands the device the title's general allocator
/// (`XMemAlloc`, which honours the title's hooks) for resource memory.
extern "system" fn create_device(
    adapter: *const c_void,
    parameters: *const u32,
    iid: *const Iid,
    out: *mut *const Object,
) -> HRESULT {
    larp_gpu::resource::use_allocator(super::xmem::XMemAlloc, super::xmem::XMemFree);
    larp_gpu::on_failure(host_gpu_failed);
    larp_gpu::on_failure_ahead(|what| larp_loader::log_crash_ahead(&format!("larp: host GPU failure: {what}")));
    device::create(adapter, parameters, iid, out)
}

/// A host GPU failure ends the run like a crash: reported to the crash log,
/// then the process ends as the console ends a title, with `code` (why the
/// device was removed).
fn host_gpu_failed(what: &str, code: u32) -> ! {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
    larp_loader::log_crash_whole(&format!("larp: host GPU failure: {what}"));
    // SAFETY: ends our own process.
    unsafe { TerminateProcess(GetCurrentProcess(), code) };
    unreachable!("the process has ended")
}

/// Keeps the host's translations of the title's shaders in `dir` (a
/// folder of the cache) across runs, and its compiled pipelines beside it
/// (`pipelines`).
pub fn use_shader_cache(dir: std::path::PathBuf) {
    // (Beside its compiled pipelines, where those are kept: a data folder made anew must not forget what play used.)
    lgx_gpu::pso::cache::use_dir(dir.with_file_name("lgx"));
    if let Some(dir) = lgx_gpu::pso::cache::dir() {
        lgx_gpu::pso::table::use_dir(dir);
    }
    larp_gpu::pipeline::use_pipeline_cache(dir.with_file_name("pipelines"));
    // (the mesh programs run as records an earlier run removed the device at, beside the
    // learned pixel programs)
    larp_gpu::records_learned::use_dir(&dir);
    larp_gpu::records_learned::drop_wrong(&dir.join("no-live-quads-learned.txt"));
    larp_gpu::firsttargets::use_dir(&dir);
    larp_gpu::shader_cache::use_shader_cache(dir);
}

pub use larp_gpu::pipeline::{look_at_stall, stacks_at_stall, title_watchdog, use_mesh_reads, use_shipped_pipelines};
/// Our own compiled shaders in place of translations, for the run's start and the offline
/// translator.
pub use larp_gpu::shader_replace;

/// The shader program sets shipped for this build of the title (`larp_game::hot_programs`): what lgx makes before
/// the menu takes input.
pub fn use_hot_programs(text: &'static str) {
    lgx_gpu::pso::table::use_list(text);
}

/// Whether the title gets no input yet: pipelines are made while its menu stands.
pub fn holding_input() -> bool {
    if selected() == Layer::Lgx {
        return lgx_gpu::pso::table::holding_input();
    }
    larp_gpu::pipeline::holding_input()
}

/// Holds the calling title thread until every queued pipeline is made.
pub fn wait_until_all_made() {
    if selected() == Layer::Lgx {
        return lgx_gpu::pso::table::wait_until_all_made();
    }
    layer().wait_until_all_made();
}

/// At the end of a run: what the pipeline cache has not written yet.
pub fn save_pipeline_cache() {
    layer().save_pipeline_cache();
}

/// The title's watchdog heartbeat is at `at`: it is fed while the title's
/// threads wait for pipelines.
pub fn feed_watchdog_at(at: usize) {
    if selected() == Layer::Lgx {
        return lgx_gpu::pso::table::feed_watchdog_at(at);
    }
    larp_gpu::pipeline::feed_watchdog_at(at);
}

/// The title's code is about to run: its watchdog is fed until its first picture, for a bounded time.
pub fn title_begins() {
    if selected() == Layer::Beta2 {
        larp_gpu::pipeline::title_begins();
    }
}

/// The render layer, chosen once.
static SELECTED: OnceLock<Layer> = OnceLock::new();

/// A second, different choice of render layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlreadySelected {
    pub chosen: Layer,
    pub asked: Layer,
}

impl fmt::Display for AlreadySelected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "render layer {} asked, but {} is already in use", self.asked, self.chosen)
    }
}

impl std::error::Error for AlreadySelected {}

/// Chooses the render layer, before the first import is bound. Asking again
/// for the same layer is fine; a different one is refused (the first lookup
/// of the exports, or any call to the layer, fixes the default, beta2).
pub fn select(layer: Layer) -> Result<(), AlreadySelected> {
    let chosen = *SELECTED.get_or_init(|| chosen(layer));
    if chosen == layer {
        Ok(())
    } else {
        let refused = AlreadySelected { chosen, asked: layer };
        tracing::error!("{refused}");
        Err(refused)
    }
}

/// Whether lgx was chosen; asking fixes no choice of layer.
pub(crate) fn lgx_chosen() -> bool {
    SELECTED.get() == Some(&Layer::Lgx)
}

/// The render layer in use; beta2 unless [`select`] said otherwise first.
pub fn selected() -> Layer {
    *SELECTED.get_or_init(|| chosen(Layer::default()))
}

/// `layer` chosen: the present side (`lgx-present`) gets its host access;
/// lgx gets the title allocator and the failure report first.
fn chosen(layer: Layer) -> Layer {
    match layer {
        Layer::Beta2 => larp_gpu::register_present(),
        Layer::Lgx => {
            // As beta2's device creation does: the title's general allocator
            // for resource memory, and a host GPU failure ends the run.
            lgx_gpu::obj::use_allocator(super::xmem::XMemAlloc, super::xmem::XMemFree);
            lgx_gpu_common::registry::on_failure(host_gpu_failed);
            lgx_present::set_host(&lgx_gpu::Lgx);
        }
    }
    layer
}

/// Sets what runs after each present, on both layers' present paths (only the chosen layer presents).
pub fn on_present(hook: fn()) {
    larp_gpu::queue::on_present(hook);
    lgx_gpu::pacing::on_present(hook);
}

/// Frames begun so far, from the chosen layer's frame waits (beta2's before a layer is chosen; asking does not fix
/// the choice).
pub fn current_frame() -> u64 {
    match SELECTED.get() {
        Some(Layer::Lgx) => lgx_gpu::pacing::current(),
        _ => larp_gpu::frame::current(),
    }
}

/// Sets the handler the presenter window hands its messages to, on both layers' windows (only the chosen layer
/// opens one); returns beta2's previous handler, as before.
pub fn on_presenter_message(handler: Option<larp_gpu::WindowMessageHandler>) -> Option<larp_gpu::WindowMessageHandler> {
    lgx_present::swap::on_message(handler);
    larp_gpu::on_presenter_message(handler)
}

/// The title made its top-level window `hwnd`: lgx presents into it (the first one counts) and opens no window of
/// its own. beta2 keeps its presenter window; asking fixes no choice of layer.
pub fn title_window(hwnd: usize) {
    if hwnd != 0 {
        lgx_gpu::obj::present::use_window(lgx_present::swap::Window::Title { hwnd });
        if crate::lgx::on() {
            larp_gpu::shown_by_vulkan(hwnd);
        }
    }
}

/// The render layer in use.
pub fn layer() -> &'static dyn RenderLayer {
    render_layer(selected())
}

/// The title reserved `[base, base + len)` (see [`RenderLayer::reserved`]).
pub(crate) fn reserved(base: usize, len: usize, kind: u32, flags: u64, protect: u32, title_placed: bool) {
    layer().reserved(base as u64, len as u64, kind, flags, protect, title_placed);
}

/// The title's page mappings over `[at, at + len)` changed; `nonlinear`
/// of the pages sit where the layer's windows do not hold them (see
/// [`RenderLayer::remapped`]).
pub(crate) fn remapped(at: usize, len: usize, nonlinear: u64) {
    layer().remapped(&RemapEvent { range: span(at, len), nonlinear });
}

/// The runtime is about to write title memory `[at, at + len)`.
pub(crate) fn kernel_write_begins(at: usize, len: usize) {
    layer().kernel_write(span(at, len), true);
}

/// The runtime's write into title memory `[at, at + len)` is done.
pub(crate) fn kernel_wrote(at: usize, len: usize) {
    layer().kernel_write(span(at, len), false);
}

fn span(at: usize, len: usize) -> Range<u64> {
    at as u64..(at as u64).saturating_add(len as u64)
}

fn render_layer(layer: Layer) -> &'static dyn RenderLayer {
    match layer {
        Layer::Beta2 => &Beta2,
        Layer::Lgx => &lgx_gpu::Lgx,
    }
}

/// The entries every layer serves alike: root signature serialization from
/// `lgx-gpu-common`; virtual memory setup and the device id still `larp-gpu`'s.
fn layer_neutral() -> [HleExport; 5] {
    [
        HleExport {
            name: "D3D12ConfigureVirtualMemoryX",
            address: device::configure_virtual_memory as *const () as usize,
        },
        HleExport {
            name: "D3D12SerializeRootSignature",
            address: lgx_gpu_common::root::serialize as *const () as usize,
        },
        HleExport {
            name: "D3D12SerializeVersionedRootSignature",
            address: lgx_gpu_common::root::serialize_versioned as *const () as usize,
        },
        // The AMD upscaler's (Series S).
        HleExport {
            name: "D3D12CreateRootSignatureDeserializer",
            address: lgx_gpu_common::root::create_deserializer as *const () as usize,
        },
        // A data import: the title reads the id at this address.
        HleExport {
            name: "IID_ID3D12Device",
            address: (&raw const device::IID) as usize,
        },
    ]
}

/// beta2's entries, in the order the module has always listed them.
static BETA2_EXPORTS: LazyLock<[HleExport; 6]> = LazyLock::new(|| {
    let [memory, serialize, versioned, deserializer, iid] = layer_neutral();
    let create = HleExport {
        name: "D3D12XboxCreateDevice",
        address: create_device as *const () as usize,
    };
    [memory, create, serialize, versioned, deserializer, iid]
});

/// beta2 (`larp-gpu`): forwards to what this crate called before the layers
/// were split.
struct Beta2;

impl RenderLayer for Beta2 {
    fn exports(&self) -> &'static [HleExport] {
        &*BETA2_EXPORTS
    }

    fn reserved(&self, base: u64, len: u64, kind: u32, flags: u64, protect: u32, title_placed: bool) {
        larp_gpu::regions::reserved(base as usize, len as usize, kind, flags, protect, title_placed);
    }

    /// beta2 hears of remaps through its own calls in `xmem` and
    /// [`larp_gpu::regions::mapped_pages_from`].
    fn remapped(&self, _ev: &RemapEvent) {}

    fn kernel_write(&self, range: Range<u64>, begin: bool) {
        let (at, len) = (range.start as usize, (range.end - range.start) as usize);
        if begin {
            larp_gpu::kernel_write_begins(at, len);
        } else {
            larp_gpu::kernel_wrote(at, len);
        }
    }

    fn wait_until_all_made(&self) {
        larp_gpu::pipeline::wait_until_all_made();
    }

    fn save_pipeline_cache(&self) {
        larp_gpu::pipeline::save_pipeline_cache();
    }

    fn ask_texture_drop(&self, levels: u32) {
        larp_gpu::cardmem::ask_texture_drop(levels);
    }

    fn texture_drop_status(&self) -> String {
        larp_gpu::cardmem::texture_drop_status()
    }

    /// Every hook installed today.
    fn wants(&self, _hook: Hook) -> bool {
        true
    }
}

/// The module for `layer`: its own entries, then the layer-neutral ones it
/// leaves out.
fn module_for(layer: Layer) -> HleModule {
    let own = render_layer(layer).exports();
    let mut exports = own.to_vec();
    exports.extend(layer_neutral().into_iter().filter(|n| own.iter().all(|e| e.name != n.name)));
    HleModule {
        name: "d3d12x",
        dlls: &["d3d12_xs.dll"],
        exports,
    }
}

pub(crate) fn module() -> HleModule {
    module_for(selected())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(module: &HleModule, name: &str) -> usize {
        let found: Vec<_> = module.exports.iter().filter(|e| e.name == name).collect();
        assert_eq!(found.len(), 1, "{name} in {}", module.name);
        found[0].address
    }

    const NAMES: [&str; 6] = [
        "D3D12ConfigureVirtualMemoryX",
        "D3D12XboxCreateDevice",
        "D3D12SerializeRootSignature",
        "D3D12SerializeVersionedRootSignature",
        "D3D12CreateRootSignatureDeserializer",
        "IID_ID3D12Device",
    ];

    #[test]
    fn beta2_module_is_the_six_entries_in_their_order() {
        let module = module_for(Layer::Beta2);
        let names: Vec<_> = module.exports.iter().map(|e| e.name).collect();
        assert_eq!(names, NAMES);
        assert_eq!(address(&module, "D3D12XboxCreateDevice"), create_device as *const () as usize);
        assert!(module.serves("D3D12_XS.DLL"));
    }

    /// The exports table as it was before the shared crate: the same six
    /// names in the same order, each at the function `larp-gpu` served it
    /// from (through its old paths, now re-exports).
    #[test]
    fn beta2_exports_table_is_unchanged() {
        let module = module_for(Layer::Beta2);
        let table: Vec<_> = module.exports.iter().map(|e| (e.name, e.address)).collect();
        let before = [
            ("D3D12ConfigureVirtualMemoryX", device::configure_virtual_memory as *const () as usize),
            ("D3D12XboxCreateDevice", create_device as *const () as usize),
            ("D3D12SerializeRootSignature", larp_gpu::root::serialize as *const () as usize),
            ("D3D12SerializeVersionedRootSignature", larp_gpu::root::serialize_versioned as *const () as usize),
            ("D3D12CreateRootSignatureDeserializer", larp_gpu::root::create_deserializer as *const () as usize),
            ("IID_ID3D12Device", (&raw const device::IID) as usize),
        ];
        assert_eq!(table, before);
    }

    #[test]
    fn layers_differ_in_device_creation_only() {
        let beta2 = module_for(Layer::Beta2);
        let lgx = module_for(Layer::Lgx);
        assert_eq!(lgx.exports.len(), NAMES.len());
        for name in NAMES {
            let (b, l) = (address(&beta2, name), address(&lgx, name));
            assert_ne!(b, 0, "{name}");
            if name == "D3D12XboxCreateDevice" {
                assert_ne!(b, l, "{name}");
                assert_eq!(l, lgx_gpu::obj::create_device as *const () as usize);
            } else {
                assert_eq!(b, l, "{name}");
            }
        }
    }

    #[test]
    fn default_layer_is_beta2() {
        assert_eq!(Layer::default(), Layer::Beta2);
        // No test selects a layer: the process-wide choice falls to the default.
        assert_eq!(selected(), Layer::Beta2);
        assert_eq!(select(Layer::Beta2), Ok(()));
        assert_eq!(
            select(Layer::Lgx),
            Err(AlreadySelected { chosen: Layer::Beta2, asked: Layer::Lgx })
        );
    }

    #[test]
    fn present_forwarding_reads_beta2_until_lgx_is_chosen() {
        // No test chooses lgx: the frame counter is beta2's, and asking fixes nothing.
        assert_eq!(current_frame(), larp_gpu::frame::current());
        fn take(_: *mut std::ffi::c_void, _: u32, _: usize, _: isize) -> bool {
            false
        }
        let before = on_presenter_message(Some(take));
        assert!(on_presenter_message(before).is_some_and(|h| std::ptr::fn_addr_eq(h, take as larp_gpu::WindowMessageHandler)));
    }

    #[test]
    fn beta2_wants_every_hook() {
        assert!(Hook::ALL.into_iter().all(|h| Beta2.wants(h)));
    }
}
