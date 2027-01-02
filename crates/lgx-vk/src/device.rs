//! The Vulkan device: the AMD card, the extension set the design needs, a graphics+compute queue and a
//! transfer queue, the feature chain (pipeline_binary and maintenance5 linked raw), timeline semaphores.

use crate::card::{CardFacts, Generation};
use crate::ffi::{self, PbFeatures, PipelineBinaryFns};
use crate::{Error, Result};
use ash::vk;
use std::ffi::{CStr, c_void};
use std::sync::{Arc, Mutex, OnceLock};

use crate::queues::Shared;

/// One queue; Vulkan wants submissions to a queue externally synchronised.
pub struct Queue {
    pub family: u32,
    pub raw: Mutex<vk::Queue>,
}

/// What the rest of the crate needs to know about the card.
#[derive(Debug, Clone)]
pub struct Caps {
    pub name: String,
    pub driver_info: String,
    /// AMD's own Windows driver, not another one for the same cards.
    pub amd_driver: bool,
    pub driver_version: u32,
    /// Pipeline cache UUID: changes with the driver build; tags binaries and carriers on disk.
    pub cache_uuid: [u8; 16],
    /// VRAM, GPU only.
    pub vram_type: u32,
    /// Coherent CPU access to the primary local heap, when enabled.
    pub rebar_type: Option<u32>,
    /// Host RAM, coherent.
    pub host_type: u32,
    pub host_import_align: u64,
    pub max_buffer_size: u64,
    /// One piece of memory may lie under many pages of a sparse buffer.
    pub sparse_aliased: bool,
    pub descriptor_sizes: DescriptorSizes,
    pub mesh_shader: bool,
    pub ray_query: bool,
    /// Trees can be built from the title's memory, and a hit asked for its triangle's corners ([`TREES`]).
    pub position_fetch: bool,
    pub anti_lag: bool,
    /// VK_EXT_depth_clip_enable: clipping at the near and far planes apart from the clamp of depth.
    pub depth_clip: bool,
    /// VK_KHR_maintenance8: image copies between a depth or stencil plane and a colour image.
    pub plane_copies: bool,
    /// VK_EXT_conservative_rasterization.
    pub conservative: bool,
    /// Depth bounds tests.
    pub depth_bounds: bool,
    /// Triangles drawn as their edges.
    pub wireframe: bool,
    /// The largest rendering area (width, height).
    pub max_area: [u32; 2],
    pub floats: FloatControls,
    pub card: CardFacts,
    /// Descriptor buffers may hold any kind of resource in one array ([`DESCRIPTOR_SETS`]).
    pub descriptor_sets: bool,
}

/// What a program may ask of the card's floating point (`VkPhysicalDeviceFloatControlsProperties`); by width: 16, 32, 64.
#[derive(Debug, Clone, Copy)]
pub struct FloatControls {
    /// Signed zeros, infinities and NaNs are kept. (The translator asks this of every program.)
    pub keeps_special: [bool; 3],
    pub flushes: [bool; 3],
    pub rounds_toward_zero: [bool; 3],
    /// Denormals are kept, and results rounded to nearest even, where a program asks for it.
    pub keeps_denormals: [bool; 3],
    pub rounds_to_nearest: [bool; 3],
    /// Which widths can have a denormal or a rounding mode of their own.
    pub denormals: vk::ShaderFloatControlsIndependence,
    pub rounding: vk::ShaderFloatControlsIndependence,
}

impl FloatControls {
    fn of(p: &vk::PhysicalDeviceFloatControlsProperties) -> Self {
        let on = |all: [vk::Bool32; 3]| all.map(|b| b != 0);
        Self {
            keeps_special: on([p.shader_signed_zero_inf_nan_preserve_float16, p.shader_signed_zero_inf_nan_preserve_float32, p.shader_signed_zero_inf_nan_preserve_float64]),
            flushes: on([p.shader_denorm_flush_to_zero_float16, p.shader_denorm_flush_to_zero_float32, p.shader_denorm_flush_to_zero_float64]),
            rounds_toward_zero: on([p.shader_rounding_mode_rtz_float16, p.shader_rounding_mode_rtz_float32, p.shader_rounding_mode_rtz_float64]),
            keeps_denormals: on([p.shader_denorm_preserve_float16, p.shader_denorm_preserve_float32, p.shader_denorm_preserve_float64]),
            rounds_to_nearest: on([p.shader_rounding_mode_rte_float16, p.shader_rounding_mode_rte_float32, p.shader_rounding_mode_rte_float64]),
            denormals: p.denorm_behavior_independence,
            rounding: p.rounding_mode_independence,
        }
    }

    /// A program may have 32-bit denormals flushed and the other widths left alone.
    pub fn flushes_32_alone(&self) -> bool {
        self.flushes[1] && self.denormals != vk::ShaderFloatControlsIndependence::NONE
    }

    /// A program may have results of 16 and 64 bits rounded toward zero and those of 32 left alone.
    pub fn rounds_16_and_64_toward_zero(&self) -> bool {
        self.rounds_toward_zero[0] && self.rounds_toward_zero[2] && self.rounding != vk::ShaderFloatControlsIndependence::NONE
    }

    /// A program may have results of 16 bits rounded to nearest even and their denormals kept, whatever it has of the others.
    pub fn exact_halves(&self) -> bool {
        let alone = |i| i != vk::ShaderFloatControlsIndependence::NONE;
        self.keeps_special[0] && self.keeps_denormals[0] && self.rounds_to_nearest[0] && alone(self.denormals) && alone(self.rounding)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct DescriptorSizes {
    pub sampler: usize,
    pub sampled_image: usize,
    pub storage_image: usize,
    pub uniform_texel: usize,
    pub storage_texel: usize,
    pub uniform_buffer: usize,
    pub storage_buffer: usize,
}

pub struct Device {
    pub entry: ash::Entry,
    pub instance: ash::Instance,
    pub pd: vk::PhysicalDevice,
    pub raw: ash::Device,
    /// Graphics + compute (+ transfer, sparse binding).
    pub gfx: Queue,
    /// A queue for compute alone, beside the graphics queue, where the run asks for it and the card has one
    /// ([`crate::queues`]).
    pub compute: Option<Queue>,
    /// A queue of its own for showing pictures in their time ([`crate::present::Screen`]), which waits for none of the title's
    /// work; of the family for compute alone, where that has one to spare.
    pub shows: Option<Queue>,
    /// Another of that family, where it has one left: pictures between the title's are made there beside its drawing.
    pub makes: Option<Queue>,
    /// A transfer-only queue, when the card has one.
    pub transfer: Option<Queue>,
    pub db: ash::ext::descriptor_buffer::Device,
    pub emh: ash::ext::external_memory_host::Device,
    /// VK_KHR_maintenance5: index buffers bound with their size.
    pub m5: ash::khr::maintenance5::Device,
    /// VK_EXT_device_fault, where the driver has it: what faulted when the device was lost ([`Device::fault_report`]).
    pub fault: Option<ash::ext::device_fault::Device>,
    pub shader_info: Option<ash::amd::shader_info::Device>,
    /// VK_KHR_calibrated_timestamps, where the driver has it: the card's clock, read from the CPU.
    pub clock: Option<ash::khr::calibrated_timestamps::Device>,
    /// VK_AMD_buffer_marker, where the driver has it: GPU breadcrumbs for the sync trail.
    pub marker: Option<ash::amd::buffer_marker::Device>,
    /// `vkCmdDrawMeshTasks*EXT`, where the card has mesh shaders.
    pub mesh: Option<ash::ext::mesh_shader::Device>,
    /// Programs may export stencil.
    pub stencil_export: bool,
    /// VK_EXT_shader_object, where the driver has it: stages without pipelines.
    pub objects: Option<ash::ext::shader_object::Device>,
    /// VK_EXT_descriptor_heap, where the driver has it.
    pub heap: Option<ffi::HeapFns>,
    /// The layouts of the descriptor buffer route, where the run takes it ([`BUFFER_ROUTE`]).
    pub buffer_route: Option<crate::route::Layouts>,
    /// Compiled pipelines are kept through the older pipeline cache: the RX 5700 XT's driver (26.12.1) ends the process
    /// when asked for a pipeline's binaries.
    pub plain_cache: bool,
    /// The driver takes finished machine code ([`crate::direct`]): ours for the RX 5000 cards.
    pub direct: Option<crate::direct::Direct>,
    /// What our own driver has beside Vulkan; none with any other.
    pub lgxd: Option<crate::lgxd::Lgxd>,
    pub surface: ash::khr::surface::Instance,
    pub win32_surface: ash::khr::win32_surface::Instance,
    pub swapchain: ash::khr::swapchain::Device,
    pub pb: PipelineBinaryFns,
    pub mem_props: vk::PhysicalDeviceMemoryProperties,
    pub caps: Caps,
    /// (Heap, bytes) cut off it to play a smaller card ([`CARD_GIB`]).
    cut: (usize, u64),
}

// SAFETY: every Vulkan handle here is either thread-safe by the spec or (queues) behind a Mutex.
unsafe impl Send for Device {}

impl Device {
    /// Per memory heap: (bytes the process uses, the driver's budget for it, device local), from
    /// VK_EXT_memory_budget (zeros without it). The driver tells what was asked of it; what Windows counts beyond that,
    /// the card's page tables above all, is added to the largest device-local heap: the budget holds for both.
    pub fn heap_budgets(&self) -> Vec<(u64, u64, bool)> {
        let mut b = vk::PhysicalDeviceMemoryBudgetPropertiesEXT::default();
        let mut p = vk::PhysicalDeviceMemoryProperties2::default().push_next(&mut b);
        // SAFETY: the physical device of this instance.
        unsafe { self.instance.get_physical_device_memory_properties2(self.pd, &mut p) };
        let n = self.mem_props.memory_heap_count as usize;
        let local = |i: usize| self.mem_props.memory_heaps[i].flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL);
        if let Some(i) = (0..n).filter(|&i| local(i)).max_by_key(|&i| self.mem_props.memory_heaps[i].size)
            && let Ok(seat) = crate::seat::ask(self)
        {
            b.heap_usage[i] += seat.uncounted();
        }
        (0..n)
            .map(|i| {
                let budget = b.heap_budget[i].saturating_sub(if i == self.cut.0 { self.cut.1 } else { 0 });
                (b.heap_usage[i], budget, local(i))
            })
            .collect()
    }
}
unsafe impl Sync for Device {}

const REQUIRED: [&CStr; 6] = [
    ash::ext::descriptor_buffer::NAME,
    ash::ext::external_memory_host::NAME,
    c"VK_KHR_pipeline_binary",
    ash::khr::maintenance5::NAME,
    ash::khr::swapchain::NAME,
    ash::khr::push_descriptor::NAME,
];

const OPTIONAL: [&CStr; 24] = [
    ash::ext::robustness2::NAME,
    ash::amd::buffer_marker::NAME,
    ash::ext::memory_budget::NAME,
    ash::ext::device_fault::NAME,
    ash::ext::mesh_shader::NAME,
    ash::khr::acceleration_structure::NAME,
    ash::khr::ray_query::NAME,
    ash::khr::deferred_host_operations::NAME,
    ash::amd::shader_info::NAME,
    c"VK_AMD_anti_lag",
    c"VK_EXT_descriptor_heap",
    c"VK_KHR_shader_untyped_pointers",
    ash::ext::shader_object::NAME,
    ash::khr::fragment_shader_barycentric::NAME,
    c"VK_AMD_shader_explicit_vertex_parameter",
    ash::ext::depth_clip_enable::NAME,
    c"VK_KHR_maintenance8",
    ash::ext::conservative_rasterization::NAME,
    c"VK_KHR_compute_shader_derivatives",
    ash::ext::shader_image_atomic_int64::NAME,
    ash::ext::shader_stencil_export::NAME,
    ash::khr::shader_clock::NAME,
    ash::khr::ray_tracing_position_fetch::NAME,
    ash::khr::calibrated_timestamps::NAME,
];

/// Set before the device is made: no program's machine code will be asked for. With VK_AMD_shader_info the driver keeps
/// the text its compiler worked on with every pipeline, some ten times the machine code.
pub static NO_SHADER_INFO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Set before the device is made: trees for ray tracing will be built from the title's memory. Without it the device and
/// the title's buffers are made as if there were none.
pub static TREES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Set before the device is made: the descriptor buffer route will be used ([`crate::route::Buffer`]).
pub static DESCRIPTOR_SETS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Keeps compiled pipelines through the older pipeline cache on any card ([`Device::plain_cache`]).
pub static PLAIN_CACHE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Set before the device is made: the run takes its descriptors through descriptor buffers, and the device is made without
/// the descriptor heap, as on a driver that has none ([`Device::buffer_route`]).
pub static BUFFER_ROUTE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Set before the device is made: the card is taken for one of this many GiB (`LGX_CARD_GIB`; 0: as it is). Its local
/// heap is told that large and its budget as much smaller, so what the runtime sizes by them is sized for that card.
/// The driver itself holds nothing back.
pub static CARD_GIB: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Set before the device is made: on a card of less than this many GiB memory is given a rank by its owner
/// ([`crate::ledger`]), for Windows to go by when the card is full. The extension is not even asked for otherwise: with
/// it the driver ranks nothing by itself any more.
pub static RANKS_BELOW_GIB: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether memory is ranked on the card with these heaps, played as one of `gib` GiB.
fn ranks_asked(mut props: vk::PhysicalDeviceMemoryProperties, gib: u64, below: u64) -> bool {
    let (i, _) = shrink(&mut props, gib);
    props.memory_heaps[i].size < below.saturating_mul(1 << 30)
}

/// The bytes a heap of `size` lacks to be one of `gib` GiB (0: none asked, or it is no larger).
fn cut_to(size: u64, gib: u64) -> u64 {
    if gib == 0 { 0 } else { size.saturating_sub(gib.saturating_mul(1 << 30)) }
}

/// Takes the largest device-local heap of `props` for one of `gib` GiB: (its index, the bytes cut off it).
fn shrink(props: &mut vk::PhysicalDeviceMemoryProperties, gib: u64) -> (usize, u64) {
    let local = |i: &usize| props.memory_heaps[*i].flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL);
    let Some(i) = (0..props.memory_heap_count as usize).filter(local).max_by_key(|&i| props.memory_heaps[i].size) else { return (0, 0) };
    let cut = cut_to(props.memory_heaps[i].size, gib);
    props.memory_heaps[i].size -= cut;
    (i, cut)
}

/// Set before the device is made: recorded work gets a text in front of it ([`crate::submit::label`]), for a profiler.
pub static LABELS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Links raw structures into a p_next chain (each starts with sType, pNext).
unsafe fn link(chain: &mut [*mut c_void]) {
    for w in chain.windows(2) {
        unsafe { (*w[0].cast::<vk::BaseOutStructure>()).p_next = w[1].cast() };
    }
    if let Some(&last) = chain.last() {
        unsafe { (*last.cast::<vk::BaseOutStructure>()).p_next = std::ptr::null_mut() };
    }
}

impl Device {
    /// The process-wide device for tests and tools; None when no AMD Vulkan device is present.
    pub fn shared() -> Option<Arc<Device>> {
        static DEV: OnceLock<Option<Arc<Device>>> = OnceLock::new();
        DEV.get_or_init(|| match Device::new() {
            Ok(d) => Some(Arc::new(d)),
            Err(e) => {
                eprintln!("lgx-vk: no device ({e}); card tests skip");
                None
            }
        })
        .clone()
    }

    #[allow(unused_assignments)] // feature structs are read through the raw chain
    pub fn new() -> Result<Device> {
        unsafe {
            let entry = ash::Entry::load().map_err(|e| Error::NoDevice(format!("vulkan-1.dll: {e}")))?;
            let app = vk::ApplicationInfo::default().application_name(c"lgx").api_version(vk::API_VERSION_1_3);
            let mut iexts = vec![ash::khr::surface::NAME.as_ptr(), ash::khr::win32_surface::NAME.as_ptr()];
            let labels = LABELS.load(std::sync::atomic::Ordering::Relaxed)
                && entry.enumerate_instance_extension_properties(None)?.iter().any(|e| CStr::from_ptr(e.extension_name.as_ptr()) == ash::ext::debug_utils::NAME);
            if labels {
                iexts.push(ash::ext::debug_utils::NAME.as_ptr());
            }
            // Without it a surface names no colour space but sRGB, so no HDR swapchain can be made.
            if entry.enumerate_instance_extension_properties(None)?.iter().any(|e| CStr::from_ptr(e.extension_name.as_ptr()) == ash::ext::swapchain_colorspace::NAME) {
                iexts.push(ash::ext::swapchain_colorspace::NAME.as_ptr());
            }
            let instance = entry
                .create_instance(&vk::InstanceCreateInfo::default().application_info(&app).enabled_extension_names(&iexts), None)
                .map_err(|e| Error::NoDevice(format!("instance: {e}")))?;
            let pd = instance
                .enumerate_physical_devices()?
                .into_iter()
                .find(|&p| {
                    let pr = instance.get_physical_device_properties(p);
                    pr.vendor_id == 0x1002 && pr.device_type == vk::PhysicalDeviceType::DISCRETE_GPU
                })
                .ok_or_else(|| Error::NoDevice("no discrete AMD device".into()))?;
            let have: Vec<String> = instance
                .enumerate_device_extension_properties(pd)?
                .iter()
                .map(|e| CStr::from_ptr(e.extension_name.as_ptr()).to_string_lossy().into_owned())
                .collect();
            let no_info = NO_SHADER_INFO.load(std::sync::atomic::Ordering::Relaxed);
            let has = |n: &CStr| have.iter().any(|h| h.as_bytes() == n.to_bytes()) && !(no_info && n == ash::amd::shader_info::NAME);
            if let Some(missing) = REQUIRED.iter().find(|n| !has(n)) {
                return Err(Error::NoDevice(format!("missing {missing:?}")));
            }
            let mut exts: Vec<*const i8> = REQUIRED.iter().map(|n| n.as_ptr()).collect();
            exts.extend(OPTIONAL.iter().filter(|n| has(n)).map(|n| n.as_ptr()));
            let mesh = has(ash::ext::mesh_shader::NAME);
            let rq = has(ash::khr::ray_query::NAME) && has(ash::khr::acceleration_structure::NAME) && has(ash::khr::deferred_host_operations::NAME);
            if !rq {
                exts.retain(|&e| {
                    let e = CStr::from_ptr(e);
                    e != ash::khr::ray_query::NAME && e != ash::khr::acceleration_structure::NAME
                });
            }
            let positions = rq && TREES.load(std::sync::atomic::Ordering::Relaxed) && has(ash::khr::ray_tracing_position_fetch::NAME);
            if !positions {
                exts.retain(|&e| CStr::from_ptr(e) != ash::khr::ray_tracing_position_fetch::NAME);
            }
            let anti_lag = has(c"VK_AMD_anti_lag");
            let buffer_route = BUFFER_ROUTE.load(std::sync::atomic::Ordering::Relaxed);
            if buffer_route {
                exts.retain(|&e| CStr::from_ptr(e) != c"VK_EXT_descriptor_heap");
            }
            let sets = (buffer_route || DESCRIPTOR_SETS.load(std::sync::atomic::Ordering::Relaxed)) && has(ash::ext::mutable_descriptor_type::NAME);
            if sets {
                exts.push(ash::ext::mutable_descriptor_type::NAME.as_ptr());
            }
            let mut fmutable = vk::PhysicalDeviceMutableDescriptorTypeFeaturesEXT::default();
            let asked_ranks = ranks_asked(
                instance.get_physical_device_memory_properties(pd),
                CARD_GIB.load(std::sync::atomic::Ordering::Relaxed),
                RANKS_BELOW_GIB.load(std::sync::atomic::Ordering::Relaxed),
            );
            let ranks = asked_ranks && has(ash::ext::memory_priority::NAME);
            let pageable = ranks && has(ash::ext::pageable_device_local_memory::NAME);
            if ranks {
                exts.push(ash::ext::memory_priority::NAME.as_ptr());
            }
            if pageable {
                exts.push(ash::ext::pageable_device_local_memory::NAME.as_ptr());
            }
            let mut franks = vk::PhysicalDeviceMemoryPriorityFeaturesEXT::default();
            let mut fpageable = vk::PhysicalDevicePageableDeviceLocalMemoryFeaturesEXT::default();

            // Feature chain: query what the card supports, enable all of it. With robust buffers a program the driver
            // compiles reads zeros past a buffer's end, as on the console, not the buffer's first bytes; with null
            // descriptors a slot of 32 zero bytes is a view of nothing for every kind of access (without, some buffer
            // reads go to address 0 and the card is lost). Neither makes programs longer (167 of the title's).
            let mut f2 = vk::PhysicalDeviceFeatures2::default();
            let mut f11 = vk::PhysicalDeviceVulkan11Features::default();
            let mut f12 = vk::PhysicalDeviceVulkan12Features::default();
            let mut f13 = vk::PhysicalDeviceVulkan13Features::default();
            let mut fdb = vk::PhysicalDeviceDescriptorBufferFeaturesEXT::default();
            let mut fm5 = vk::PhysicalDeviceMaintenance5FeaturesKHR::default();
            let mut fpb = PbFeatures { s_type: ffi::ST_PIPELINE_BINARY_FEATURES, p_next: std::ptr::null_mut(), pipeline_binaries: 0 };
            let mut fms = vk::PhysicalDeviceMeshShaderFeaturesEXT::default();
            let mut fas = vk::PhysicalDeviceAccelerationStructureFeaturesKHR::default();
            let mut frq = vk::PhysicalDeviceRayQueryFeaturesKHR::default();
            let mut fpos = vk::PhysicalDeviceRayTracingPositionFetchFeaturesKHR::default();
            let mut ffault = vk::PhysicalDeviceFaultFeaturesEXT::default();
            let fault = has(ash::ext::device_fault::NAME);
            let untyped = has(c"VK_KHR_shader_untyped_pointers");
            let heap = !buffer_route && untyped && has(c"VK_EXT_descriptor_heap");
            let (objects, bary) = (has(ash::ext::shader_object::NAME), has(ash::khr::fragment_shader_barycentric::NAME));
            let mut fobj = vk::PhysicalDeviceShaderObjectFeaturesEXT::default();
            let mut fbary = vk::PhysicalDeviceFragmentShaderBarycentricFeaturesKHR::default();
            let clip = has(ash::ext::depth_clip_enable::NAME);
            let mut fclip = vk::PhysicalDeviceDepthClipEnableFeaturesEXT::default();
            let m8 = has(c"VK_KHR_maintenance8");
            let mut fm8 = ffi::Maintenance8Features { s_type: ffi::ST_MAINTENANCE_8_FEATURES, p_next: std::ptr::null_mut(), maintenance8: 0 };
            let mut fheap = ffi::HeapFeatures { s_type: ffi::ST_DESCRIPTOR_HEAP_FEATURES, p_next: std::ptr::null_mut(), descriptor_heap: 0, capture_replay: 0 };
            let mut funtyped = ffi::UntypedPointersFeatures { s_type: ffi::ST_UNTYPED_POINTERS_FEATURES, p_next: std::ptr::null_mut(), untyped_pointers: 0 };
            // What translated programs use where the card has it.
            let (derivatives, image64) = (has(c"VK_KHR_compute_shader_derivatives"), has(ash::ext::shader_image_atomic_int64::NAME));
            let mut fderiv = vk::PhysicalDeviceComputeShaderDerivativesFeaturesNV { s_type: vk::StructureType::PHYSICAL_DEVICE_COMPUTE_SHADER_DERIVATIVES_FEATURES_NV, ..Default::default() };
            let mut fimage64 = vk::PhysicalDeviceShaderImageAtomicInt64FeaturesEXT::default();
            let clock = has(ash::khr::shader_clock::NAME);
            let mut fclock = vk::PhysicalDeviceShaderClockFeaturesKHR::default();
            let mut chain: Vec<*mut c_void> = vec![
                (&raw mut f2).cast(),
                (&raw mut f11).cast(),
                (&raw mut f12).cast(),
                (&raw mut f13).cast(),
                (&raw mut fdb).cast(),
                (&raw mut fm5).cast(),
                (&raw mut fpb).cast(),
            ];
            if mesh {
                chain.push((&raw mut fms).cast());
            }
            if rq {
                chain.push((&raw mut fas).cast());
                chain.push((&raw mut frq).cast());
            }
            if positions {
                chain.push((&raw mut fpos).cast());
            }
            if fault {
                chain.push((&raw mut ffault).cast());
            }
            if objects {
                chain.push((&raw mut fobj).cast());
            }
            if bary {
                chain.push((&raw mut fbary).cast());
            }
            if clip {
                chain.push((&raw mut fclip).cast());
            }
            if m8 {
                chain.push((&raw mut fm8).cast());
            }
            if derivatives {
                chain.push((&raw mut fderiv).cast());
            }
            if image64 {
                chain.push((&raw mut fimage64).cast());
            }
            if clock {
                chain.push((&raw mut fclock).cast());
            }
            if heap {
                chain.push((&raw mut fheap).cast());
            }
            if untyped {
                chain.push((&raw mut funtyped).cast());
            }
            let robust = has(ash::ext::robustness2::NAME);
            let mut frob = vk::PhysicalDeviceRobustness2FeaturesEXT::default();
            if robust {
                chain.push((&raw mut frob).cast());
            }
            if sets {
                chain.push((&raw mut fmutable).cast());
            }
            if ranks {
                chain.push((&raw mut franks).cast());
            }
            if pageable {
                chain.push((&raw mut fpageable).cast());
            }
            link(&mut chain);
            instance.get_physical_device_features2(pd, &mut f2);
            let need = [
                ("sparse_binding", f2.features.sparse_binding),
                ("sparse_residency_buffer", f2.features.sparse_residency_buffer),
                ("buffer_device_address_capture_replay", f12.buffer_device_address_capture_replay),
                ("timeline_semaphore", f12.timeline_semaphore),
                ("synchronization2", f13.synchronization2),
                ("dynamic_rendering", f13.dynamic_rendering),
                ("descriptor_buffer", fdb.descriptor_buffer),
                ("maintenance5", fm5.maintenance5),
                ("pipeline_binaries", fpb.pipeline_binaries),
            ];
            if let Some((n, _)) = need.iter().find(|(_, v)| *v == 0) {
                return Err(Error::NoDevice(format!("feature {n} not supported")));
            }
            let ranks = ranks && franks.memory_priority != 0;
            if !ranks {
                exts.retain(|&e| {
                    let e = CStr::from_ptr(e);
                    e != ash::ext::memory_priority::NAME && e != ash::ext::pageable_device_local_memory::NAME
                });
            }
            // (Not asked for: the title's coordinates are in bounds, and the hardware's own bounds hold. Vulkan 1.3's
            // `robust_image_access` stays on. AMD's open driver treats the two as one: by its source its shader compiler reads
            // neither, but both are in the key of its pipeline cache.)
            frob.robust_image_access2 = 0;
            // (AMD's driver answers `maintenance4` with the smallest tiling for every image: before RDNA 4 a target of 1280x720
            // then has blocks of 256 bytes and no colour compression. Nothing here needs the feature. `LGX_SMALL_TILES=1`: as before.)
            if !std::env::var("LGX_SMALL_TILES").is_ok_and(|v| v == "1") {
                f13.maintenance4 = 0;
            }
            f2.features.robust_buffer_access = frob.robust_buffer_access2;
            fas.acceleration_structure_capture_replay = 0;
            fms.primitive_fragment_shading_rate_mesh_shader = 0;
            // Device create takes the same chain with f2 as a pNext member (pEnabledFeatures null).
            let fams = instance.get_physical_device_queue_family_properties(pd);
            let gfx_family = fams
                .iter()
                .position(|q| q.queue_flags.contains(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE | vk::QueueFlags::SPARSE_BINDING))
                .ok_or_else(|| Error::NoDevice("no graphics+compute+sparse queue".into()))? as u32;
            let xfer_family = fams
                .iter()
                .position(|q| q.queue_flags.contains(vk::QueueFlags::TRANSFER) && !q.queue_flags.intersects(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE))
                .map(|i| i as u32);
            let apart_family = fams
                .iter()
                .position(|q| q.queue_flags.contains(vk::QueueFlags::COMPUTE) && !q.queue_flags.contains(vk::QueueFlags::GRAPHICS))
                .map(|i| i as u32);
            let compute_family = apart_family.filter(|_| crate::queues::asked());
            // (Behind the title's own, where that has one of them.)
            let shows_at = u32::from(compute_family.is_some());
            let shows_family = apart_family.filter(|&f| fams[f as usize].queue_count > shows_at);
            let makes_at = shows_at + 1;
            let makes_family = shows_family.filter(|&f| fams[f as usize].queue_count > makes_at);
            let prio = [1.0f32; 3];
            let gfx_prio = &prio[..1];
            let mut qci = vec![vk::DeviceQueueCreateInfo::default().queue_family_index(gfx_family).queue_priorities(gfx_prio)];
            if let Some(x) = xfer_family {
                qci.push(vk::DeviceQueueCreateInfo::default().queue_family_index(x).queue_priorities(gfx_prio));
            }
            if let Some(c) = compute_family.or(shows_family) {
                let count = usize::from(compute_family.is_some()) + usize::from(shows_family.is_some()) + usize::from(makes_family.is_some());
                qci.push(vk::DeviceQueueCreateInfo::default().queue_family_index(c).queue_priorities(&prio[..count]));
            }
            let mut dci = vk::DeviceCreateInfo::default().queue_create_infos(&qci).enabled_extension_names(&exts);
            dci.p_next = (&raw const f2).cast();
            let raw = instance.create_device(pd, &dci, None).map_err(|e| Error::NoDevice(format!("device: {e}")))?;

            let pb = PipelineBinaryFns::load(&instance, raw.handle()).ok_or_else(|| Error::NoDevice("pipeline binary entry points".into()))?;
            let props = instance.get_physical_device_properties(pd);
            let mut mem_props = instance.get_physical_device_memory_properties(pd);
            let mut dbp = vk::PhysicalDeviceDescriptorBufferPropertiesEXT::default();
            let mut hostp = vk::PhysicalDeviceExternalMemoryHostPropertiesEXT::default();
            let mut m4 = vk::PhysicalDeviceMaintenance4Properties::default();
            let mut drv = vk::PhysicalDeviceDriverProperties::default();
            let mut floats = vk::PhysicalDeviceFloatControlsProperties::default();
            let mut p2 = vk::PhysicalDeviceProperties2::default();
            let mut pchain: Vec<*mut c_void> =
                vec![(&raw mut p2).cast(), (&raw mut dbp).cast(), (&raw mut hostp).cast(), (&raw mut m4).cast(), (&raw mut drv).cast(), (&raw mut floats).cast()];
            let mut waves = vk::PhysicalDeviceSubgroupSizeControlProperties::default();
            pchain.push((&raw mut waves).cast());
            let mut meshp = vk::PhysicalDeviceMeshShaderPropertiesEXT::default();
            if mesh {
                pchain.push((&raw mut meshp).cast());
            }
            link(&mut pchain);
            instance.get_physical_device_properties2(pd, &mut p2);
            let card = CardFacts {
                generation: Generation::of(props.device_id),
                compute_shared: props.limits.max_compute_shared_memory_size,
                mesh_shared: meshp.max_mesh_shared_memory_size,
                task_shared: meshp.max_task_shared_memory_size,
                stage_io_16: f11.storage_input_output16 != 0,
                fragment_barycentric: bary && fbary.fragment_shader_barycentric != 0,
                // (The cards that need the buffer route have only these.)
                amd_barycentric: has(c"VK_AMD_shader_explicit_vertex_parameter") && (buffer_route || !bary || fbary.fragment_shader_barycentric == 0),
                pixel_wave_size: !buffer_route && waves.required_subgroup_size_stages.contains(vk::ShaderStageFlags::FRAGMENT),
                linear_derivatives: derivatives && fderiv.compute_derivative_group_linear != 0,
            };

            let find = |want: vk::MemoryPropertyFlags, avoid: vk::MemoryPropertyFlags| {
                (0..mem_props.memory_type_count).find(|&i| {
                    let f = mem_props.memory_types[i as usize].property_flags;
                    f.contains(want) && !f.intersects(avoid)
                })
            };
            let amd = vk::MemoryPropertyFlags::DEVICE_COHERENT_AMD | vk::MemoryPropertyFlags::DEVICE_UNCACHED_AMD;
            let dl = vk::MemoryPropertyFlags::DEVICE_LOCAL;
            let hv = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
            let vram_type = find(dl, hv | amd).ok_or_else(|| Error::NoDevice("no VRAM type".into()))?;
            let rebar_type = mapped_type(&mem_props, vram_type, !bar_disabled());
            let caps = Caps {
                name: CStr::from_ptr(props.device_name.as_ptr()).to_string_lossy().into_owned(),
                driver_info: CStr::from_ptr(drv.driver_info.as_ptr()).to_string_lossy().into_owned(),
                amd_driver: drv.driver_id == vk::DriverId::AMD_PROPRIETARY,
                driver_version: props.driver_version,
                cache_uuid: props.pipeline_cache_uuid,
                vram_type,
                rebar_type,
                host_type: find(hv, dl | amd).ok_or_else(|| Error::NoDevice("no host type".into()))?,
                host_import_align: hostp.min_imported_host_pointer_alignment,
                max_buffer_size: m4.max_buffer_size,
                sparse_aliased: f2.features.sparse_residency_aliased != 0,
                descriptor_sizes: DescriptorSizes {
                    sampler: dbp.sampler_descriptor_size,
                    sampled_image: dbp.sampled_image_descriptor_size,
                    storage_image: dbp.storage_image_descriptor_size,
                    uniform_texel: dbp.robust_uniform_texel_buffer_descriptor_size.max(dbp.uniform_texel_buffer_descriptor_size),
                    storage_texel: dbp.robust_storage_texel_buffer_descriptor_size.max(dbp.storage_texel_buffer_descriptor_size),
                    uniform_buffer: dbp.uniform_buffer_descriptor_size,
                    storage_buffer: dbp.storage_buffer_descriptor_size,
                },
                mesh_shader: mesh && fms.mesh_shader != 0,
                ray_query: rq && fas.acceleration_structure != 0 && frq.ray_query != 0,
                position_fetch: positions && fpos.ray_tracing_position_fetch != 0,
                anti_lag,
                depth_clip: clip && fclip.depth_clip_enable != 0,
                plane_copies: m8 && fm8.maintenance8 != 0,
                conservative: has(ash::ext::conservative_rasterization::NAME),
                depth_bounds: f2.features.depth_bounds != 0,
                wireframe: f2.features.fill_mode_non_solid != 0,
                max_area: [props.limits.max_framebuffer_width, props.limits.max_framebuffer_height],
                floats: FloatControls::of(&floats),
                card,
                descriptor_sets: sets && fmutable.mutable_descriptor_type != 0,
            };
            tracing::info!(card = ?caps.card, "lgx vk: the card's facts");
            tracing::info!(floats = ?caps.floats, "lgx vk: what programs may ask of floating point");
            if caps.floats.keeps_special != [true; 3] {
                tracing::warn!("lgx vk: programs ask for signed zeros, infinities and NaNs to be kept, which the card does not do for every width");
            }
            if labels {
                crate::submit::label_with(ash::ext::debug_utils::Device::new(&instance, &raw));
            }
            let buffer_route = match buffer_route {
                false => None,
                true if !caps.descriptor_sets => {
                    return Err(Error::NoDevice("the descriptor buffer route needs mutable descriptor types".into()));
                }
                true => Some(crate::route::Layouts::new(&raw, crate::route::VIEW_SLOTS, crate::route::VIEW_SAMPLERS)?),
            };
            crate::ledger::rank(ranks);
            if asked_ranks {
                tracing::info!(ranks, pageable = ranks && fpageable.pageable_device_local_memory != 0, "lgx vk: card memory has a rank by its owner (LGX_MEMORY_PRIORITY)");
            }
            let cut = shrink(&mut mem_props, CARD_GIB.load(std::sync::atomic::Ordering::Relaxed));
            let compute = compute_family.map(|f| Queue { family: f, raw: Mutex::new(raw.get_device_queue(f, 0)) });
            if let Some(c) = &compute {
                crate::queues::share(gfx_family, c.family);
            }
            if crate::queues::asked() {
                tracing::info!(family = compute_family, "lgx vk: the card's compute queue (LGX_COMPUTE_QUEUE)");
            }
            let transfer = xfer_family.map(|f| Queue { family: f, raw: Mutex::new(raw.get_device_queue(f, 0)) });
            Ok(Device {
                gfx: Queue { family: gfx_family, raw: Mutex::new(raw.get_device_queue(gfx_family, 0)) },
                compute,
                shows: shows_family.map(|f| Queue { family: f, raw: Mutex::new(raw.get_device_queue(f, shows_at)) }),
                makes: makes_family.map(|f| Queue { family: f, raw: Mutex::new(raw.get_device_queue(f, makes_at)) }),
                transfer,
                db: ash::ext::descriptor_buffer::Device::new(&instance, &raw),
                emh: ash::ext::external_memory_host::Device::new(&instance, &raw),
                m5: ash::khr::maintenance5::Device::new(&instance, &raw),
                fault: (fault && ffault.device_fault != 0).then(|| ash::ext::device_fault::Device::new(&instance, &raw)),
                shader_info: has(ash::amd::shader_info::NAME).then(|| ash::amd::shader_info::Device::new(&instance, &raw)),
                clock: has(ash::khr::calibrated_timestamps::NAME).then(|| ash::khr::calibrated_timestamps::Device::new(&instance, &raw)),
                marker: has(ash::amd::buffer_marker::NAME).then(|| ash::amd::buffer_marker::Device::new(&instance, &raw)),
                stencil_export: has(ash::ext::shader_stencil_export::NAME),
                mesh: (mesh && fms.mesh_shader != 0).then(|| ash::ext::mesh_shader::Device::new(&instance, &raw)),
                objects: (objects && fobj.shader_object != 0).then(|| ash::ext::shader_object::Device::new(&instance, &raw)),
                heap: if heap && fheap.descriptor_heap != 0 && funtyped.untyped_pointers != 0 { ffi::HeapFns::load(&instance, raw.handle()) } else { None },
                surface: ash::khr::surface::Instance::new(&entry, &instance),
                win32_surface: ash::khr::win32_surface::Instance::new(&entry, &instance),
                swapchain: ash::khr::swapchain::Device::new(&instance, &raw),
                pb,
                buffer_route,
                plain_cache: PLAIN_CACHE.load(std::sync::atomic::Ordering::Relaxed) || drv.driver_id == vk::DriverId::AMD_PROPRIETARY && Generation::of(props.device_id) == Some(Generation::Gfx10_1),
                direct: crate::direct::Direct::of(&instance, raw.handle()),
                lgxd: crate::lgxd::Lgxd::of(&instance, raw.handle()),
                mem_props,
                caps,
                cut,
                entry,
                instance,
                pd,
                raw,
            })
        }
    }

    /// A memory type index among `bits` with `want` flags.
    pub fn mem_type(&self, bits: u32, want: vk::MemoryPropertyFlags) -> Option<u32> {
        (0..self.mem_props.memory_type_count)
            .find(|&i| bits & (1 << i) != 0 && self.mem_props.memory_types[i as usize].property_flags.contains(want))
    }

    pub fn buffer_address(&self, b: vk::Buffer) -> u64 {
        unsafe { self.raw.get_buffer_device_address(&vk::BufferDeviceAddressInfo::default().buffer(b)) }
    }

    /// After a device loss: the driver's account of the fault (faulting GPU addresses and their kind, vendor codes),
    /// one line each. `None` without VK_EXT_device_fault or when the driver has nothing to say.
    pub fn fault_report(&self) -> Option<Vec<String>> {
        let f = self.fault.as_ref()?;
        unsafe {
            let mut counts = vk::DeviceFaultCountsEXT::default();
            let _ = (f.fp().get_device_fault_info_ext)(self.raw.handle(), &mut counts, std::ptr::null_mut());
            let mut addrs = vec![vk::DeviceFaultAddressInfoEXT::default(); counts.address_info_count as usize];
            let mut vendor = vec![vk::DeviceFaultVendorInfoEXT::default(); counts.vendor_info_count as usize];
            counts.vendor_binary_size = 0;
            let mut info = vk::DeviceFaultInfoEXT::default();
            info.p_address_infos = addrs.as_mut_ptr();
            info.p_vendor_infos = vendor.as_mut_ptr();
            let _ = (f.fp().get_device_fault_info_ext)(self.raw.handle(), &mut counts, &mut info);
            let text = |c: &[std::ffi::c_char]| CStr::from_ptr(c.as_ptr()).to_string_lossy().into_owned();
            let mut out = vec![format!("fault: {}", text(&info.description))];
            for a in &addrs {
                out.push(format!("fault address {:#x} (precision {:#x}) {:?}", a.reported_address, a.address_precision, a.address_type));
            }
            for v in &vendor {
                out.push(format!("fault vendor {}: code {:#x} data {:#x}", text(&v.description), v.vendor_fault_code, v.vendor_fault_data));
            }
            Some(out)
        }
    }

    /// After a loss, with our own driver and its notes on: between which programs each queue was.
    pub fn last_programs(&self) -> Option<Vec<String>> {
        self.lgxd.as_ref()?.last_programs(self.raw.handle())
    }

    /// Waits for the queues to drain (tests, teardown).
    pub fn wait_idle(&self) {
        for q in std::iter::once(&self.gfx).chain(&self.compute).chain(&self.makes).chain(&self.shows) {
            let q = q.raw.lock().unwrap();
            // SAFETY: a live queue, held.
            unsafe {
                let _ = self.raw.queue_wait_idle(*q);
            }
        }
    }

    /// The card's queues that take the title's work: 0 for graphics, 1 for compute where there is one.
    pub fn card_queue(&self, card: usize) -> &Queue {
        self.compute.as_ref().filter(|_| card == 1).unwrap_or(&self.gfx)
    }
}

/// A host-visible buffer with a device address, owned (tests, small internal tables, read-backs).
pub struct HostBuffer {
    dev: Arc<Device>,
    pub buffer: vk::Buffer,
    pub memory: vk::DeviceMemory,
    pub ptr: *mut u8,
    pub addr: u64,
    pub len: u64,
    /// In VRAM mapped for the CPU, and the bytes allocated.
    card: (bool, u64),
}

unsafe impl Send for HostBuffer {}
unsafe impl Sync for HostBuffer {}

/// Also skip address steering when testing the host-only route.
pub fn bar_disabled() -> bool {
    std::env::var("LGX_NO_BAR").as_deref() == Ok("1")
}

fn mapped_type(props: &vk::PhysicalDeviceMemoryProperties, local: u32, enabled: bool) -> Option<u32> {
    use vk::MemoryPropertyFlags as F;
    if !enabled {
        return None;
    }
    // A small BAR can expose its own local heap. Leave that scarce space to the driver.
    let heap = props.memory_types[local as usize].heap_index;
    (0..props.memory_type_count).find(|&i| {
        let ty = props.memory_types[i as usize];
        ty.heap_index == heap && ty.property_flags.contains(F::DEVICE_LOCAL | F::HOST_VISIBLE | F::HOST_COHERENT)
            && !ty.property_flags.intersects(F::DEVICE_COHERENT_AMD | F::DEVICE_UNCACHED_AMD)
    })
}

/// The type that is `mapped` and among `bits`, or one like it: of its heap, with its properties. (AMD's driver has a second
/// row of types for memory that descriptors are read from: on an RX 5700 XT 8 to 11, where 10 is what 2 is elsewhere.)
fn mapped_among(props: &vk::PhysicalDeviceMemoryProperties, mapped: u32, bits: u32) -> Option<u32> {
    let like = |i: u32| {
        let (a, b) = (props.memory_types[i as usize], props.memory_types[mapped as usize]);
        (a.heap_index, a.property_flags) == (b.heap_index, b.property_flags)
    };
    std::iter::once(mapped).chain(0..props.memory_type_count).find(|&i| bits & (1 << i) != 0 && like(i))
}

fn try_mapped<T>(local: Option<u32>, host: Option<u32>, mut allocate: impl FnMut(u32) -> Result<T>) -> Result<T> {
    if let Some(index) = local {
        match allocate(index) {
            Err(Error::Vk(vk::Result::ERROR_OUT_OF_DEVICE_MEMORY | vk::Result::ERROR_MEMORY_MAP_FAILED)) if host.is_some() => {}
            other => return other,
        }
    }
    allocate(host.ok_or(Error::NoMemoryType)?)
}

impl HostBuffer {
    /// `vram`: in ReBAR VRAM (write-only for the CPU), else in host RAM.
    pub fn new(dev: &Arc<Device>, len: u64, usage: vk::BufferUsageFlags, vram: bool) -> Result<HostBuffer> {
        Self::of(dev, len, usage, vram, false, u32::MAX)
    }

    /// The same, of one of the memory types `among`: for memory that is bound to another buffer too.
    pub fn new_among(dev: &Arc<Device>, len: u64, usage: vk::BufferUsageFlags, vram: bool, among: u32) -> Result<HostBuffer> {
        Self::of(dev, len, usage, vram, false, among)
    }

    /// In host RAM the CPU caches, for bytes it reads back as it writes them (unpacking does). No other kind will do:
    /// an error where the card has none.
    pub fn cached(dev: &Arc<Device>, len: u64, usage: vk::BufferUsageFlags) -> Result<HostBuffer> {
        Self::of(dev, len, usage, false, true, u32::MAX)
    }

    fn of(dev: &Arc<Device>, len: u64, usage: vk::BufferUsageFlags, vram: bool, cached: bool, among: u32) -> Result<HostBuffer> {
        unsafe {
            let d = &dev.raw;
            // (Also by pictures made beside the title's work, where the run asks for no compute queue.)
            let families = [dev.gfx.family, dev.makes.as_ref().map_or(dev.gfx.family, |q| q.family)];
            let mut ci = vk::BufferCreateInfo::default()
                .size(len)
                .usage(usage | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS | vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST);
            if families[0] != families[1] {
                ci = ci.sharing_mode(vk::SharingMode::CONCURRENT).queue_family_indices(&families);
            }
            let buffer = d.create_buffer(&ci.shared(), None)?;
            let req = d.get_buffer_memory_requirements(buffer);
            let bits = req.memory_type_bits & among;
            let compatible = |i: &u32| bits & (1u32 << *i) != 0;
            let local = dev.caps.rebar_type.filter(|_| vram).and_then(|t| mapped_among(&dev.mem_props, t, bits));
            let host = Some(dev.caps.host_type).filter(|i| !cached && compatible(i)).or_else(|| {
                use vk::MemoryPropertyFlags as F;
                (0..dev.mem_props.memory_type_count).find(|i| {
                    let f = dev.mem_props.memory_types[*i as usize].property_flags;
                    compatible(i) && f.contains(F::HOST_VISIBLE | F::HOST_COHERENT) && (!cached || f.contains(F::HOST_CACHED))
                        && !f.intersects(F::DEVICE_LOCAL | F::DEVICE_COHERENT_AMD | F::DEVICE_UNCACHED_AMD)
                })
            });
            // Map before binding so a failed local map can reuse the same unbound buffer in RAM.
            let allocated = try_mapped(local, host, |mt| {
                let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
                let info = vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(mt).push_next(&mut flags);
                let memory = crate::ledger::allocate(d, &dev.mem_props, &info, crate::ledger::Owner::Buffers)?;
                match d.map_memory(memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()) {
                    Ok(ptr) => Ok((memory, ptr.cast(), Some(mt) == local)),
                    Err(e) => {
                        crate::ledger::free(d, memory);
                        Err(e.into())
                    }
                }
            });
            let (memory, ptr, card) = match allocated {
                Ok(a) => a,
                Err(e) => {
                    d.destroy_buffer(buffer, None);
                    return Err(e);
                }
            };
            if let Err(e) = d.bind_buffer_memory(buffer, memory, 0) {
                d.destroy_buffer(buffer, None);
                crate::ledger::free(d, memory);
                return Err(e.into());
            }
            let addr = dev.buffer_address(buffer);
            HOST_BUFFER_BYTES[usize::from(card)].fetch_add(req.size, std::sync::atomic::Ordering::Relaxed);
            if vram && !card {
                REFUSED_BUFFER_BYTES.fetch_add(req.size, std::sync::atomic::Ordering::Relaxed);
            }
            Ok(HostBuffer { dev: dev.clone(), buffer, memory, ptr, addr, len, card: (card, req.size) })
        }
    }

    /// Whether it is card memory (asked for as `vram`, and there was some).
    pub fn on_card(&self) -> bool {
        self.card.0
    }

    pub fn bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.len as usize) }
    }

    pub fn bytes_mut(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len as usize) }
    }
}

/// Bytes, since the start, of host buffers that were to be card memory and are the PC's.
pub static REFUSED_BUFFER_BYTES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Bytes of host buffers alive: [in host memory, in VRAM mapped for the CPU].
pub static HOST_BUFFER_BYTES: [std::sync::atomic::AtomicU64; 2] = [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];

impl Drop for HostBuffer {
    fn drop(&mut self) {
        HOST_BUFFER_BYTES[usize::from(self.card.0)].fetch_sub(self.card.1, std::sync::atomic::Ordering::Relaxed);
        unsafe {
            self.dev.raw.destroy_buffer(self.buffer, None);
            crate::ledger::free(&self.dev.raw, self.memory);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vk::ShaderFloatControlsIndependence as Independence;

    #[test]
    fn memory_is_ranked_on_small_cards() {
        let mut p = vk::PhysicalDeviceMemoryProperties { memory_heap_count: 2, ..Default::default() };
        p.memory_heaps[0] = vk::MemoryHeap { size: 32 << 30, flags: vk::MemoryHeapFlags::empty() };
        p.memory_heaps[1] = vk::MemoryHeap { size: 16 << 30, flags: vk::MemoryHeapFlags::DEVICE_LOCAL };
        assert!(!ranks_asked(p, 0, 15) && ranks_asked(p, 8, 15), "as it is, and played as one of 8 GiB");
        assert!(ranks_asked(p, 0, u64::MAX) && !ranks_asked(p, 8, 0), "asked for, and switched off");
    }

    #[test]
    fn a_smaller_card_is_cut_off_the_largest_local_heap() {
        let mut props = vk::PhysicalDeviceMemoryProperties { memory_heap_count: 3, ..Default::default() };
        let heap = |size, flags| vk::MemoryHeap { size, flags };
        props.memory_heaps[0] = heap(48 << 30, vk::MemoryHeapFlags::empty());
        props.memory_heaps[1] = heap(256 << 20, vk::MemoryHeapFlags::DEVICE_LOCAL);
        props.memory_heaps[2] = heap(32 << 30, vk::MemoryHeapFlags::DEVICE_LOCAL);
        assert_eq!(shrink(&mut props.clone(), 0).1, 0, "not asked");
        assert_eq!(shrink(&mut props.clone(), 64).1, 0, "a larger card than this one");
        assert_eq!(shrink(&mut props, 8), (2, 24 << 30));
        assert_eq!([0, 1, 2].map(|i| props.memory_heaps[i].size), [48 << 30, 256 << 20, 8 << 30]);
    }

    #[test]
    fn mapped_heap_must_share_the_primary_local_heap() {
        use vk::MemoryPropertyFlags as F;
        let mut props = vk::PhysicalDeviceMemoryProperties { memory_type_count: 3, memory_heap_count: 2, ..Default::default() };
        props.memory_types[0].property_flags = F::DEVICE_LOCAL;
        assert_eq!(mapped_type(&props, 0, true), None);
        props.memory_types[1].property_flags = F::DEVICE_LOCAL | F::HOST_VISIBLE | F::HOST_COHERENT;
        props.memory_types[1].heap_index = 1;
        assert_eq!(mapped_type(&props, 0, true), None);
        props.memory_types[2].property_flags = F::DEVICE_LOCAL | F::HOST_VISIBLE;
        assert_eq!(mapped_type(&props, 0, true), None);
        props.memory_types[2].property_flags |= F::HOST_COHERENT;
        assert_eq!(mapped_type(&props, 0, true), Some(2));
        assert_eq!(mapped_type(&props, 0, false), None);
    }

    /// The memory types of an RX 5700 XT's driver (26.12.1), in which a descriptor view takes 8 to 11 alone.
    #[test]
    fn a_buffer_that_takes_other_types_gets_the_mapped_type_among_them() {
        use vk::MemoryPropertyFlags as F;
        let (shared, uncached) = (F::HOST_VISIBLE | F::HOST_COHERENT, F::DEVICE_COHERENT_AMD | F::DEVICE_UNCACHED_AMD);
        let row = [(1, F::DEVICE_LOCAL), (0, shared), (1, F::DEVICE_LOCAL | shared), (0, shared | F::HOST_CACHED)];
        let mut props = vk::PhysicalDeviceMemoryProperties { memory_type_count: 16, memory_heap_count: 2, ..Default::default() };
        for i in 0..16 {
            let (heap_index, flags) = row[i % 4];
            props.memory_types[i] = vk::MemoryType { heap_index, property_flags: if i / 4 % 2 == 1 { flags | uncached } else { flags } };
        }
        let mapped = mapped_type(&props, 0, true).unwrap();
        assert_eq!(mapped, 2);
        assert_eq!(mapped_among(&props, mapped, u32::MAX), Some(2), "the usual one where it may be");
        assert_eq!(mapped_among(&props, mapped, 0xf00), Some(10));
        assert_eq!(mapped_among(&props, mapped, 0xaaaa), None, "host pages are no card memory");
        assert_eq!(mapped_among(&props, mapped, 0x4040), None, "memory the card does not cache is not like it");
        // The title's own pages may be of a type the same view takes.
        assert_eq!(0xaaaa & 0xf00, 0xa00);
    }

    #[test]
    fn mapped_retry_preserves_device_errors() {
        for failure in [vk::Result::ERROR_OUT_OF_DEVICE_MEMORY, vk::Result::ERROR_MEMORY_MAP_FAILED] {
            let mut attempts = Vec::new();
            let result = try_mapped(Some(2), Some(1), |i| {
                attempts.push(i);
                if i == 2 { Err(failure.into()) } else { Ok(i) }
            });
            assert_eq!(result.unwrap(), 1);
            assert_eq!(attempts, [2, 1]);
        }
        assert_eq!(try_mapped(None, Some(1), Ok).unwrap(), 1);
        assert!(matches!(try_mapped(None, None, Ok), Err(Error::NoMemoryType)));
        let lost = try_mapped::<()>(Some(2), Some(1), |i| {
            assert_eq!(i, 2);
            Err(vk::Result::ERROR_DEVICE_LOST.into())
        });
        assert!(matches!(lost, Err(Error::Vk(vk::Result::ERROR_DEVICE_LOST))));
    }

    /// A mode is only asked for where the card has it, and has it for that width alone.
    #[test]
    fn float_modes_follow_what_the_card_says() {
        let card = vk::PhysicalDeviceFloatControlsProperties {
            shader_denorm_flush_to_zero_float32: 1,
            shader_rounding_mode_rtz_float16: 1,
            shader_rounding_mode_rtz_float64: 1,
            denorm_behavior_independence: Independence::TYPE_32_ONLY,
            rounding_mode_independence: Independence::ALL,
            ..Default::default()
        };
        let of = |change: fn(&mut vk::PhysicalDeviceFloatControlsProperties)| {
            let mut p = card;
            change(&mut p);
            let f = FloatControls::of(&p);
            (f.flushes_32_alone(), f.rounds_16_and_64_toward_zero())
        };
        assert_eq!(of(|_| {}), (true, true));
        assert_eq!(of(|p| p.shader_denorm_flush_to_zero_float32 = 0), (false, true));
        assert_eq!(of(|p| p.denorm_behavior_independence = Independence::NONE), (false, true));
        assert_eq!(of(|p| p.shader_rounding_mode_rtz_float16 = 0), (true, false));
        assert_eq!(of(|p| p.shader_rounding_mode_rtz_float64 = 0), (true, false));
        assert_eq!(of(|p| p.rounding_mode_independence = Independence::NONE), (true, false));
        assert_eq!(FloatControls::of(&card).keeps_special, [false; 3]);
        // Halves as the console makes them, all of it or none.
        let halves = vk::PhysicalDeviceFloatControlsProperties {
            shader_signed_zero_inf_nan_preserve_float16: 1,
            shader_denorm_preserve_float16: 1,
            shader_rounding_mode_rte_float16: 1,
            ..card
        };
        assert!(FloatControls::of(&halves).exact_halves() && !FloatControls::of(&card).exact_halves());
        assert!(!FloatControls::of(&vk::PhysicalDeviceFloatControlsProperties { shader_denorm_preserve_float16: 0, ..halves }).exact_halves());
        assert!(!FloatControls::of(&vk::PhysicalDeviceFloatControlsProperties { rounding_mode_independence: Independence::NONE, ..halves }).exact_halves());
    }
}
