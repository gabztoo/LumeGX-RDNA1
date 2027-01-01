//! the lgx startup path walked in a process of its
//! own (the layer choice is process-wide), in the order `larp run` takes it: the layer chosen, the title's render
//! imports bound to it, the hooks it takes, the G slot, then, with an adapter asked (`LGX_HARNESS_ADAPTER=warp` or
//! `card`), the device made through the export the title calls (`Host::get_or_create` behind it), the pager behind
//! the title's entry points, and the files a first run brings back: the counters TSV and a capture asked for with `now`.
//! Never runs the title.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use larp_core::render::{Hook, Layer};
use larp_hle::modules::d3d12x;

/// The title's imports the render path binds (title 1.0.2.1 import table, `fn.py --sql` on `imports`): DLL,
/// symbol, the import slot's VA.
const RENDER_IMPORTS: &[(&str, &str, u64)] = &[
    ("d3d12_xs.dll", "D3D12ConfigureVirtualMemoryX", 0x1_4679_3C08),
    ("d3d12_xs.dll", "D3D12SerializeVersionedRootSignature", 0x1_4679_3C10),
    ("d3d12_xs.dll", "D3D12XboxCreateDevice", 0x1_4679_3C18),
    ("xg_xs.dll", "XGCreateTextureComputer", 0x1_4679_3F60),
    ("xg_xs.dll", "XGSuggestSwizzleMode", 0x1_4679_3F68),
    ("xmem.dll", "XMemAlloc", 0x1_4679_3A00),
    ("xmem.dll", "XMemAllocDefault", 0x1_4679_3A08),
    ("xmem.dll", "XMemAllocatePhysicalPages", 0x1_4679_3A10),
    ("xmem.dll", "XMemFree", 0x1_4679_3A18),
    ("xmem.dll", "XMemFreeDefault", 0x1_4679_3A20),
    ("xmem.dll", "XMemFreePhysicalPages", 0x1_4679_3A28),
    ("xmem.dll", "XMemGetWorkingSetStatistics", 0x1_4679_3A30),
    ("xmem.dll", "XMemIsToolsMemAvailable", 0x1_4679_3A38),
    ("xmem.dll", "XMemMapPhysicalPages", 0x1_4679_3A40),
    ("xmem.dll", "XMemMapPhysicalPagesScatter", 0x1_4679_3A48),
    ("xmem.dll", "XMemTransferMemory", 0x1_4679_3A50),
    ("xmem.dll", "XMemVirtualAlloc", 0x1_4679_3A58),
];

fn export(dll: &str, name: &str) -> Option<usize> {
    let module = larp_hle::registry().iter().find(|m| m.serves(dll))?;
    module.exports.iter().find(|e| e.name == name).map(|e| e.address)
}

/// The title's pager globals and lock, as the pager's entry points read them.
static USED: AtomicU64 = AtomicU64::new(0);
static BUDGET: AtomicU64 = AtomicU64::new(u64::MAX);
static STARVED: AtomicU64 = AtomicU64::new(0);
static PEAK: AtomicU64 = AtomicU64::new(0);
static LOCKS: AtomicU64 = AtomicU64::new(0);
extern "system" fn lock(_: usize) {
    LOCKS.fetch_add(1, Ordering::Relaxed);
}
extern "system" fn unlock(_: usize) {}

/// A temporary folder, gone with the test.
struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn lgx_startup_path_reaches_the_layer_from_selection_to_run_1_files() {
    // The switches a first run sets, before anything reads them (one test in this process).
    let temp = Temp(std::env::temp_dir().join(format!("lgx-startup-{}", std::process::id())));
    std::fs::create_dir_all(&temp.0).unwrap();
    let counters = temp.0.join("lgx-counters.tsv");
    let captures = temp.0.join("captures");
    // SAFETY: set before any thread of the layer reads the environment.
    unsafe {
        std::env::set_var(lgx_gpu::counters::COUNTERS_VAR, format!("{}|1", counters.display()));
        std::env::set_var(lgx_gpu::capture::CAPTURE_VAR, &captures);
    }

    // Selection, as `run` does it before binding.
    d3d12x::select(Layer::Lgx).expect("lgx chosen first");
    assert!(larp_hle::lgx::on());
    assert_eq!(d3d12x::select(Layer::Beta2).map_err(|e| e.chosen), Err(Layer::Lgx), "the choice holds");

    // Every render import the title binds is served, device creation by lgx.
    let unserved: Vec<_> = RENDER_IMPORTS.iter().filter(|(dll, name, _)| export(dll, name).is_none_or(|a| a == 0)).collect();
    assert!(unserved.is_empty(), "unserved render imports: {unserved:?}");
    let create = export("d3d12_xs.dll", "D3D12XboxCreateDevice").unwrap();
    assert_eq!(create, lgx_gpu::obj::create_device as *const () as usize);

    // The hooks: lgx drops beta2's binding hooks and the host structures (C6).
    let layer = d3d12x::layer();
    for hook in [Hook::Pieces, Hook::GlobalTables, Hook::DescriptorTables, Hook::ConstantUploads, Hook::HeapEvents, Hook::WcheapFinal, Hook::ViewPoolFree, Hook::Bvh] {
        assert!(!layer.wants(hook), "{hook:?}");
    }
    for hook in [Hook::StreamPager, Hook::Mips, Hook::Copyback, Hook::StreamedFinal, Hook::VideoPlanes, Hook::FenceWait, Hook::Upscaler] {
        assert!(layer.wants(hook), "{hook:?}");
    }

    // The G slot before the device, as `run` reserves it.
    larp_hle::modules::xmem::reserve_low4g_cushion();

    type CreateDevice = unsafe extern "system" fn(*const u32, *const u32, *const [u8; 16], *mut *mut std::ffi::c_void) -> i32;
    // SAFETY: the export is lgx's device creation, of this signature.
    let create: CreateDevice = unsafe { std::mem::transmute(create) };
    let mut out = std::ptr::dangling_mut();
    // SAFETY: no parameters: refused, the out pointer cleared.
    assert!(unsafe { create(std::ptr::null(), std::ptr::null(), std::ptr::null(), &mut out) } < 0);
    assert!(out.is_null());

    let adapter = std::env::var("LGX_HARNESS_ADAPTER").unwrap_or_default().to_ascii_lowercase();
    if adapter != "warp" && adapter != "card" && adapter != "hw" {
        eprintln!("no adapter asked: device creation, pager and files skipped");
        return;
    }
    if adapter == "warp" {
        // SAFETY: before the host is made.
        unsafe { std::env::set_var("LGX_ADAPTER", "warp") };
    }

    // The host made before the title runs, as `run` makes it; the title's device creation then takes that one.
    larp_hle::lgx::prepare_host();
    let early = lgx_gpu::host::Host::get().map(std::ptr::from_ref).expect("the host made before the title");

    // Device creation as the title calls it: version, the device interface.
    let parameters = [lgx_gpu::obj::device::INTERFACE_VERSION, 0, 0, 0, 0, 0, 0, 0];
    let iid = lgx_gpu::obj::device::IID_DEVICE11;
    let mut device = std::ptr::null_mut();
    // SAFETY: the title's call shape.
    let hr = unsafe { create(std::ptr::null(), parameters.as_ptr(), &iid, &mut device) };
    assert!(hr >= 0 && !device.is_null(), "device creation: {hr:#x}");
    assert_eq!(lgx_gpu::host::Host::get().map(std::ptr::from_ref), Some(early), "the title's device creation took the host made before");
    assert!(lgx_gpu::obj::made_host().is_some());

    // The pager behind the title's entry points: an arena of title memory, a map handed out and given back under
    // the title's lock, the title's used count kept.
    let title = larp_hle::lgx::memory::PagerTitle {
        lock: 0x1000,
        lock_fn: lock as *const () as usize,
        unlock_fn: unlock as *const () as usize,
        used: USED.as_ptr() as usize,
        budget: BUDGET.as_ptr() as usize,
        starved: STARVED.as_ptr() as usize,
        peak: PEAK.as_ptr() as usize,
    };
    let arena = larp_hle::lgx::memory::open_pager(64 << 20, title).expect("pager arena");
    let mut map = vec![0u8; 16 + 24 * 2];
    map[0] = 1;
    map[1] = 1;
    map[16 + 16..16 + 24].copy_from_slice(&(1u64 << 20).to_le_bytes());
    map[40 + 16..40 + 24].copy_from_slice(&(3u64 << 20).to_le_bytes());
    // SAFETY: a map of the title's layout, ours.
    assert!(unsafe { larp_hle::lgx::memory::title_alloc_map(map.as_mut_ptr()) });
    let first = u64::from_le_bytes(map[24..32].try_into().unwrap());
    assert_eq!(first, arena, "the CPU chunk from the arena's start");
    assert_eq!(u64::from_le_bytes(map[8..16].try_into().unwrap()), first, "the map's base");
    assert_eq!(USED.load(Ordering::Relaxed), 4 << 20);
    // SAFETY: as above.
    unsafe { larp_hle::lgx::memory::title_free_map(map.as_mut_ptr()) };
    assert_eq!(USED.load(Ordering::Relaxed), 0);
    assert_eq!((PEAK.load(Ordering::Relaxed), LOCKS.load(Ordering::Relaxed)), (4 << 20, 2));

    // Presents: the counters TSV gets a row each (`|1`), the tee goes in at the first, a capture asked for with
    // `now` is written a present later.
    lgx_gpu::counters::present();
    assert!(lgx_gpu::capture::installed(), "the tee is in after the first present");
    // (The folder is made at the first capture written; `now` needs it there first.)
    std::fs::create_dir_all(&captures).unwrap();
    std::fs::write(captures.join("now"), b"").unwrap();
    for _ in 0..3 {
        lgx_gpu::counters::present();
    }
    lgx_gpu::capture::uninstall();
    lgx_gpu::counters::finish();
    let rows = std::fs::read_to_string(&counters).unwrap();
    assert!(rows.lines().count() >= 4, "a header and a row per present:\n{rows}");
    let written: Vec<_> = std::fs::read_dir(&captures).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert!(written.iter().any(|n| n.starts_with("lgx-capture-") && n.ends_with(".lgxcap")), "{written:?}");
    assert!(!captures.join("now").exists(), "`now` is taken");
}
