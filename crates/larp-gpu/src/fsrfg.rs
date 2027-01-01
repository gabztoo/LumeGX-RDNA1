//! AMD FSR frame generation: the second of [`crate::dlssfg`]'s two
//! generators, through AMD's runtime ([`crate::ffx`]), which runs the newest
//! version the card has (FSR 4's frame generation on the cards that have
//! it, else FSR 3.1's frame interpolation). It generates one frame to each
//! of the title's, the one in the middle.
//!
//! Version 3.1.6 also makes pictures of any moment, as many as it takes for a
//! frame rate ([`any_moment`], [`crate::fgrate`]): in a context whose passes are
//! ours ([`crate::fgcar::swap`], `patches/fsr3-any-moment.patch`). AMD's code
//! stays as it is, so the moment goes to the passes in constants that go
//! through it untouched ([`told`]), and it does not know of a pair's second
//! picture: that is one more dispatch of the same frame number, before which
//! the frame before, that each dispatch ends by overwriting, is put back
//! ([`Moments`]).
//!
//! It is driven by hand (`frame-interpolation-api.md`, "Dispatch frame
//! generation"): AMD's replacement swap chain is not made, since
//! [`crate::dlssfg`] shows and paces the pictures itself. The configuration
//! and the preparation name `FFX_FRAMEGENERATION_FLAG_NO_SWAPCHAIN_CONTEXT_NOTIFY`
//! (the generation has no flags), which keeps the
//! context off the swap chain, as AMD's sample does where it has no
//! replacement swap chain (`fsrapirendermodule.cpp`).
//!
//! A frame of the title's is given to it by three calls, in the order FSR 4
//! requires (`frame-interpolation-ml.md`, "Call order"), all recorded at the
//! title's present on [`crate::dlssfg`]'s list, on the graphics queue
//! (no asynchronous work): the configuration; the preparation, with the
//! frame's depth, motion vectors, jitter and camera, as the title gives
//! them to its own FidelityFX upscaler; and the generation, with the
//! title's picture in and the frame before it out. The three name one
//! frame number, one more than the last frame's: any other step, or a
//! reset, starts the generation anew.
//!
//! The context is not thread-safe (`frame-interpolation-api.md`, "Thread
//! safety"): it is made, used and destroyed under [`crate::dlssfg`]'s lock
//! of its presenting side.
//!
//! **AMD's swap chain** (`LARP_FSR_FG_PROXY=1`, launcher `FSR_FG_PROXY=1`):
//! the layer's swap chain is wrapped by AMD's frame generation swap chain
//! ([`wrap`]) when it is made. The context is then configured onto it, with
//! a generation callback and without `NO_SWAPCHAIN_CONTEXT_NOTIFY`; a frame
//! is given by the configuration and the preparation only, and the title's
//! own picture is presented at once: AMD's swap chain generates the frame
//! before it and shows both, paced by its own thread, as on Windows.

pub mod vulkan;

use std::ffi::c_void;
use std::cell::RefCell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_CLEAR_VALUE, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_RESOURCE_DESC, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
    D3D12_RESOURCE_STATES, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R16G16B16A16_FLOAT};
use windows::core::Interface;

use crate::ffx::{self, Header, OK, Resource};
use crate::host::transition;

/// `FfxApiCreateContextFramegenerationFlags`.
const MOTION_VECTORS_AT_OUTPUT: u32 = 1 << 1;
const MOTION_VECTORS_JITTERED: u32 = 1 << 2;
const DEPTH_INVERTED: u32 = 1 << 3;
const HIGH_DYNAMIC_RANGE: u32 = 1 << 5;

/// `FFX_FRAMEGENERATION_FLAG_NO_SWAPCHAIN_CONTEXT_NOTIFY`.
const NO_SWAP_CHAIN: u32 = 1 << 3;

/// `FFX_FRAMEGENERATION_VERSION`: the headers these descriptions are from
/// (4.0.2).
const HEADERS_VERSION: u32 = (4 << 22) | 2;

/// `FfxApiBackbufferTransferFunction`.
const TRANSFER_SRGB: u32 = 0;
const TRANSFER_SCRGB: u32 = 2;

/// `ffxCreateContextDescFrameGeneration`.
#[repr(C)]
struct CreateDesc {
    header: Header,
    flags: u32,
    display: [u32; 2],
    max_render: [u32; 2],
    format: u32,
}

/// `ffxCreateContextDescFrameGenerationVersion`.
#[repr(C)]
struct CreateVersion {
    header: Header,
    version: u32,
}

/// `ffxOverrideVersion`.
#[repr(C)]
struct OverrideVersion {
    header: Header,
    id: u64,
}

/// The version id `LARP_FSR_FG_VERSION` asks for (`3.1`, `4.0`, `3.1.6`: the first version
/// the runtime offers whose name holds it), if it names one the card has. `None`: the
/// runtime picks the newest, as without the switch.
fn pinned_version() -> Option<(u64, String)> {
    static PINNED: std::sync::OnceLock<Option<(u64, String)>> = std::sync::OnceLock::new();
    PINNED
        .get_or_init(|| {
            let asked = std::env::var("LARP_FSR_FG_VERSION").ok().map(|v| v.trim().to_owned()).unwrap_or_default();
            let asked = if asked.is_empty() || asked.eq_ignore_ascii_case("default") {
                // Under AMD's swap chain, which takes 3.1 unless asked ([`wrap`]), the frame
                // generation of the same line: 4.0 on an RX 9070 XT took the card down there.
                if !proxy_asked() {
                    return None;
                }
                "3.1".to_owned()
            } else {
                asked
            };
            let offered = ffx::versions(ffx::CREATE_FRAMEGENERATION);
            let found = offered.iter().find(|(_, name)| name.contains(asked.as_str())).cloned();
            match &found {
                Some((_, name)) => tracing::info!(asked, version = %name, "FSR frame generation: version pinned by LARP_FSR_FG_VERSION"),
                None => tracing::warn!(
                    asked,
                    offered = ?offered.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>(),
                    "FSR frame generation: LARP_FSR_FG_VERSION names no version the card offers; the newest is taken"
                ),
            }
            found
        })
        .clone()
}

/// The version whose passes ours for any moment are made from.
const MOMENT_VERSION: &str = "3.1.6";

/// Whether a context makes pictures of any moment: found by [`look_for_any_moment`], and off for the run once
/// one could not be made ([`Context::make`]).
static ANY_MOMENT: AtomicBool = AtomicBool::new(false);

pub(crate) fn any_moment() -> bool {
    ANY_MOMENT.load(Relaxed)
}

/// No more pictures of any moment in this run: FSR makes 2x where it is asked for a rate.
pub(crate) fn no_moments(why: &str) {
    if ANY_MOMENT.swap(false, Relaxed) {
        tracing::warn!("FSR frame generation to a frame rate is off for the rest of the run, 2x takes over: {why}");
    }
}

/// Whether AMD's runtime, which offers `versions` (the newest first), can make pictures of any moment on
/// this card in this run: the version it will run is the one ours are for, with our passes in this build and the
/// host device watched for its, and it is not AMD's swap chain that shows the pictures.
pub(crate) fn look_for_any_moment(versions: &[String]) {
    let runs = pinned_version().map(|(_, name)| name).or_else(|| versions.first().cloned()).unwrap_or_default();
    let why = if proxy_asked() {
        Some("AMD's swap chain shows the pictures (LARP_FSR_FG_PROXY)".to_owned())
    } else if runs != MOMENT_VERSION {
        Some(format!("it is for version {MOMENT_VERSION}, and {runs} runs"))
    } else if !crate::fgcar::swap::built() {
        Some("it is not in this build (patches/README.md)".to_owned())
    } else if !crate::host::host().is_some_and(|host| crate::fgcar::swap::installed(&host.device)) {
        Some("the device is not watched for AMD's passes".to_owned())
    } else {
        None
    };
    ANY_MOMENT.store(why.is_none(), Relaxed);
    match why {
        None => tracing::info!("FSR frame generation to a frame rate (auto 30, 40, 60): there"),
        Some(why) => tracing::info!("FSR frame generation to a frame rate (auto 30, 40, 60): not there, 2x only: {why}"),
    }
}

/// `ffxCreateBackendDX12AllocationCallbacksDesc`: who makes a context's textures. None named: AMD's own.
#[repr(C)]
struct Allocators {
    header: Header,
    resource: *const c_void,
    free_resource: *const c_void,
    heap: *const c_void,
    free_heap: *const c_void,
    constants: *const c_void,
}

const ALLOCATORS: u64 = 3;

thread_local! {
    /// The textures of the context being made on this thread, where it is one for any moment.
    static TEXTURES: RefCell<Vec<ID3D12Resource>> = const { RefCell::new(Vec::new()) };
}

/// Makes a texture of a context as AMD's own code does, and notes it in [`TEXTURES`].
unsafe extern "C" fn make_texture(
    _effect: u32,
    state: D3D12_RESOURCE_STATES,
    heap: *const D3D12_HEAP_PROPERTIES,
    desc: *const D3D12_RESOURCE_DESC,
    _theirs: *const c_void,
    clear: *const D3D12_CLEAR_VALUE,
    out: *mut *mut c_void,
) -> u32 {
    let Some(host) = crate::host::host() else { return ffx::ERROR };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: AMD's descriptions, live through the call, as it gives them to D3D12 itself; `out` is its to be written.
    unsafe {
        let clear = (!clear.is_null()).then_some(clear);
        match host.device.CreateCommittedResource(heap, D3D12_HEAP_FLAG_NONE, desc, state, clear, &mut made) {
            Ok(()) => {
                let Some(made) = made else { return ffx::ERROR };
                TEXTURES.with(|all| all.borrow_mut().push(made.clone()));
                *out = made.into_raw();
                OK
            }
            Err(_) => ffx::ERROR,
        }
    }
}

unsafe extern "C" fn free_texture(_effect: u32, texture: *mut c_void) -> u32 {
    if !texture.is_null() {
        // SAFETY: the reference [`make_texture`] gave.
        drop(unsafe { ID3D12Resource::from_raw(texture) });
    }
    OK
}

/// `ffxConfigureDescFrameGeneration`.
#[repr(C)]
struct Configure {
    header: Header,
    swap_chain: *mut c_void,
    present_callback: *const c_void,
    present_callback_context: *mut c_void,
    generation_callback: *const c_void,
    generation_callback_context: *mut c_void,
    enabled: bool,
    allow_async: bool,
    hudless: Resource,
    flags: u32,
    only_generated: bool,
    rect: [i32; 4],
    frame: u64,
}

/// `ffxConfigureDescFrameGenerationRegisterDistortionFieldResource`.
#[repr(C)]
struct RegisterDistortion {
    header: Header,
    resource: Resource,
}

const REGISTER_DISTORTION: u64 = 0x0002_0008;

/// `ffxDispatchDescFrameGenerationPrepareV2`.
#[repr(C)]
struct Prepare {
    header: Header,
    frame: u64,
    flags: u32,
    list: *mut c_void,
    render: [u32; 2],
    jitter: [f32; 2],
    vectors_scale: [f32; 2],
    frame_ms: f32,
    reset: bool,
    near: f32,
    far: f32,
    fov: f32,
    meters: f32,
    depth: Resource,
    vectors: Resource,
    position: [f32; 3],
    up: [f32; 3],
    right: [f32; 3],
    forward: [f32; 3],
}

/// `ffxDispatchDescFrameGeneration`.
#[repr(C)]
struct Generate {
    header: Header,
    list: *mut c_void,
    picture: Resource,
    outputs: [Resource; 4],
    count: u32,
    reset: bool,
    transfer: u32,
    luminance: [f32; 2],
    rect: [i32; 4],
    frame: u64,
}

/// `FfxApiEffectMemoryUsage` and `ffxQueryDescFrameGenerationGetGPUMemoryUsage`.
#[repr(C)]
#[derive(Default)]
struct MemoryUsage {
    total: u64,
    aliasable: u64,
}

#[repr(C)]
struct MemoryQuery {
    header: Header,
    usage: *mut MemoryUsage,
}

// The headers' layouts on x64.
const _: () = {
    assert!(std::mem::size_of::<Resource>() == 48);
    assert!(std::mem::size_of::<CreateDesc>() == 40);
    assert!(std::mem::size_of::<Configure>() == 144);
    assert!(std::mem::size_of::<RegisterDistortion>() == 64);
    assert!(std::mem::offset_of!(RegisterDistortion, resource) == 16);
    assert!(std::mem::size_of::<Prepare>() == 232);
    assert!(std::mem::size_of::<Generate>() == 312);
};

/// The context's creation flags for these inputs and pictures; a context
/// is made again when they change.
pub(crate) fn flags(depth_inverted: bool, vectors_jittered: bool, vectors_at_output: bool, picture: DXGI_FORMAT) -> u32 {
    let mut flags = 0;
    for (on, flag) in [
        (depth_inverted, DEPTH_INVERTED),
        (vectors_jittered, MOTION_VECTORS_JITTERED),
        (vectors_at_output, MOTION_VECTORS_AT_OUTPUT),
        (hdr(picture), HIGH_DYNAMIC_RANGE),
    ] {
        if on {
            flags |= flag;
        }
    }
    flags
}

/// The swap chain's colour space is left at DXGI's default, which for a
/// half-float picture is linear scRGB: the one picture format of ours that
/// is high dynamic range.
fn hdr(picture: DXGI_FORMAT) -> bool {
    picture == DXGI_FORMAT_R16G16B16A16_FLOAT
}

/// `ffxCreateContextDescFrameGenerationSwapChainWrapDX12`.
#[repr(C)]
struct WrapDx12 {
    header: Header,
    swap_chain: *mut *mut c_void,
    queue: *mut c_void,
}

/// `ffxCreateContextDescFrameGenerationSwapChainVersionDX12`.
#[repr(C)]
struct SwapChainVersion {
    header: Header,
    version: u32,
}

/// `ffxDispatchDescFrameGenerationSwapChainWaitForPresentsDX12`.
#[repr(C)]
struct WaitForPresents {
    header: Header,
}

/// `FFX_FRAMEGENERATION_SWAPCHAIN_DX12_VERSION` (4.0.0).
const SWAP_CHAIN_VERSION: u32 = 4 << 22;

/// AMD's swap chain was asked for (`LARP_FSR_FG_PROXY=1`).
pub(crate) fn proxy_asked() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    // (AMD's swap chain is not made beside OptiScaler's own frame generation: `crate::optiscaler`.)
    *ASKED.get_or_init(|| std::env::var("LARP_FSR_FG_PROXY").is_ok_and(|v| v.trim() == "1") && !crate::optiscaler::at_start())
}

/// The context of AMD's swap chain, once [`wrap`] made it (0: none). Kept
/// for the run: it owns the swap chain the layer presents to.
static SWAP_CONTEXT: AtomicUsize = AtomicUsize::new(0);

/// Whether the layer's swap chain is AMD's: FSR frame generation is then
/// given to it rather than generated and paced by the layer.
pub(crate) fn proxy() -> bool {
    SWAP_CONTEXT.load(Relaxed) != 0
}

/// Hands `swap_chain`, presenting on `queue`, to AMD's frame generation swap chain when it
/// was asked for and the runtime has one. AMD's runtime does not wrap: it releases the swap
/// chain it is given and makes a new one for the same window (FidelityFX SDK,
/// `ffxReplaceSwapchainForFrameinterpolationDX12`), which Windows allows only once no other
/// swap chain of the window lives. So the layer keeps no reference of its own: `Ok` is AMD's
/// swap chain; `Err(Some(_))` gives the layer's back untouched (not asked for, no runtime);
/// `Err(None)`: the runtime took it and failed, and the caller makes its own again.
pub(crate) fn wrap(
    swap_chain: windows::Win32::Graphics::Dxgi::IDXGISwapChain3,
    queue: &windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue,
) -> Result<windows::Win32::Graphics::Dxgi::IDXGISwapChain3, Option<windows::Win32::Graphics::Dxgi::IDXGISwapChain3>> {
    use windows::Win32::Graphics::Dxgi::{IDXGISwapChain3, IDXGISwapChain4};
    if !proxy_asked() || proxy() {
        return Err(Some(swap_chain));
    }
    // (The runtime takes the swap chain with it when its making fails half way.)
    if crate::fgcommit::short() {
        return Err(Some(swap_chain));
    }
    let Some(api) = ffx::api() else {
        tracing::warn!("FSR frame generation: AMD's swap chain was asked for, but there is no FidelityFX runtime");
        return Err(Some(swap_chain));
    };
    let Ok(four) = swap_chain.cast::<IDXGISwapChain4>() else { return Err(Some(swap_chain)) };
    drop(swap_chain);
    let offered = ffx::versions(ffx::CREATE_FGSWAPCHAIN_WRAP_DX12);
    let wanted = std::env::var("LARP_FSR_SWAPCHAIN_VERSION").ok().filter(|v| !v.trim().is_empty());
    let pick = match &wanted {
        Some(w) => offered.iter().find(|(_, name)| name.contains(w.trim())),
        // 3.1 unless asked: on an RX 9070 XT the 4.0 swap chain took the card down as its frame
        // generation context was made (a player's log, 4.5); 3.1.7 is the one tested.
        None => offered.iter().find(|(_, name)| name.starts_with('3')),
    };
    tracing::info!(
        offered = ?offered.iter().map(|(_, name)| name.as_str()).collect::<Vec<_>>(),
        picked = pick.map_or("the runtime's", |(_, name)| name.as_str()),
        "FSR frame generation: AMD's swap chain versions"
    );
    // The layer's only reference goes in; the runtime releases it, and on success leaves
    // its own swap chain there with one reference for us.
    let mut raw = four.into_raw();
    let mut version = SwapChainVersion {
        header: Header::new(ffx::CREATE_FGSWAPCHAIN_VERSION_DX12),
        version: SWAP_CHAIN_VERSION,
    };
    let mut override_version = OverrideVersion {
        header: Header { kind: ffx::OVERRIDE_VERSION, next: &mut version.header },
        id: pick.map_or(0, |(id, _)| *id),
    };
    let chained: *mut Header = if pick.is_some() { &mut override_version.header } else { &mut version.header };
    let mut desc = WrapDx12 {
        header: Header { kind: ffx::CREATE_FGSWAPCHAIN_WRAP_DX12, next: chained },
        swap_chain: &mut raw,
        queue: queue.as_raw(),
    };
    let mut handle: ffx::Context = std::ptr::null_mut();
    // SAFETY: descriptions that live until the call returns; a live swap chain and queue.
    let result = unsafe { (api.create)(&mut handle, &mut desc.header, std::ptr::null()) };
    if result != OK || handle.is_null() || raw.is_null() {
        // What `raw` holds now is not ours: the runtime released the layer's swap chain.
        tracing::warn!(result, "FSR frame generation: AMD's swap chain could not be made; the layer makes its own again");
        return Err(None);
    }
    // SAFETY: the one reference of ours, to the swap chain the call left there.
    let back = unsafe { IDXGISwapChain4::from_raw(raw) };
    SWAP_CONTEXT.store(handle as usize, Relaxed);
    let provider = ffx::provider(&mut handle).unwrap_or_else(|| "?".to_owned());
    tracing::info!(provider, "FSR frame generation: AMD's swap chain presents and paces the frames");
    back.cast::<IDXGISwapChain3>().map_err(|_| None)
}

/// AMD's swap chain calls this from its own thread to record a frame's
/// generation (`FfxApiFrameGenerationDispatchFunc`): passed on to the
/// context, whose handle is the user context.
unsafe extern "C" fn generation_callback(params: *mut Header, context: *mut c_void) -> u32 {
    let Some(api) = ffx::api() else { return ffx::ERROR };
    let mut handle: ffx::Context = context;
    // SAFETY: the runtime's description and a live context of ours (the
    // swap chain is told to stop calling before it is destroyed).
    unsafe { (api.dispatch)(&mut handle, params) }
}

/// The planes the layer draws over the title's picture (its interface),
/// for AMD's swap chain's present callback to draw over every picture it
/// shows: copies of the title's last ones, kept by `crate::dlssfg`.
#[derive(Clone)]
pub(crate) struct UiPlanes {
    pub planes: Vec<(ID3D12Resource, DXGI_FORMAT)>,
    pub size: [u32; 2],
    pub format: DXGI_FORMAT,
}

static INTERFACE: std::sync::Mutex<Option<UiPlanes>> = std::sync::Mutex::new(None);

/// The interface drawn over AMD's swap chain's pictures from now on (none:
/// the pictures as they are).
pub(crate) fn set_interface(interface: Option<UiPlanes>) {
    *INTERFACE.lock().unwrap_or_else(|e| e.into_inner()) = interface;
}

/// `ffxCallbackDescFrameGenerationPresent`.
#[repr(C)]
struct PresentParams {
    header: Header,
    device: *mut c_void,
    command_list: *mut c_void,
    current: Resource,
    current_ui: Resource,
    output: Resource,
    generated: bool,
    frame: u64,
}

const _: () = assert!(std::mem::size_of::<PresentParams>() == 192);

/// A D3D12 state for an `FfxApiResourceState`.
fn d3d12_state(state: u32) -> windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATES {
    use windows::Win32::Graphics::Direct3D12::*;
    let mut out = D3D12_RESOURCE_STATE_COMMON.0;
    for (bit, d3d) in [
        (1 << 1, D3D12_RESOURCE_STATE_UNORDERED_ACCESS),
        (1 << 2, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE),
        (1 << 3, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE),
        (1 << 4, D3D12_RESOURCE_STATE_COPY_SOURCE),
        (1 << 5, D3D12_RESOURCE_STATE_COPY_DEST),
        (1 << 6, D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT),
        (1 << 8, D3D12_RESOURCE_STATE_RENDER_TARGET),
    ] {
        if state & bit != 0 {
            out |= d3d.0;
        }
    }
    D3D12_RESOURCE_STATES(out)
}

/// Render target views of our own for the present callback, which runs on
/// AMD's swap chain's thread and must not share the host's: a ring.
struct Views {
    heap: windows::Win32::Graphics::Direct3D12::ID3D12DescriptorHeap,
    start: usize,
    step: usize,
    next: AtomicUsize,
}

const VIEW_RING: usize = 16;

fn views(host: &crate::host::Host) -> Option<&'static Views> {
    use windows::Win32::Graphics::Direct3D12::*;
    static VIEWS: OnceLock<Option<Views>> = OnceLock::new();
    VIEWS
        .get_or_init(|| {
            let desc = D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                NumDescriptors: VIEW_RING as u32,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
                NodeMask: 0,
            };
            // SAFETY: plain object creation on the host device.
            let heap: ID3D12DescriptorHeap = unsafe { host.device.CreateDescriptorHeap(&desc) }.ok()?;
            // SAFETY: as above.
            let start = unsafe { heap.GetCPUDescriptorHandleForHeapStart() }.ptr;
            let step = unsafe { host.device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV) } as usize;
            Some(Views { heap, start, step, next: AtomicUsize::new(0) })
        })
        .as_ref()
}

/// Every picture AMD's swap chain shows, real and generated alike (its present callback):
/// a line every 5 s with how many a second, the one count of the generated pictures there
/// is under it (the layer presents only the title's own).
fn count_shown() {
    static SINCE: std::sync::Mutex<Option<(std::time::Instant, u32)>> = std::sync::Mutex::new(None);
    let now = std::time::Instant::now();
    let mut held = SINCE.lock().unwrap_or_else(|e| e.into_inner());
    let (start, n) = held.get_or_insert((now, 0));
    *n += 1;
    let seconds = now.duration_since(*start).as_secs_f64();
    if seconds >= 5.0 {
        tracing::info!(
            "FSR frame generation: AMD's swap chain showed {:.1} pictures a second (real and generated)",
            f64::from(*n) / seconds
        );
        *held = Some((now, 0));
    }
}

/// AMD's swap chain calls this for every picture it shows, real or
/// generated (`FfxApiPresentCallbackFunc`), to put it into the buffer that
/// is presented: copied, with the interface drawn over it. Without it the
/// swap chain copies the picture as it is.
unsafe extern "C" fn present_callback(params: *mut PresentParams, _context: *mut c_void) -> u32 {
    use windows::Win32::Graphics::Direct3D12::*;
    count_shown();
    let Some(host) = crate::host::host() else { return ffx::ERROR };
    // SAFETY: the runtime's description, live through the call.
    let p = unsafe { &*params };
    // SAFETY: borrowed pointers the runtime gives for the call.
    let (Some(list), Some(current), Some(output)) = (unsafe {
        (
            ID3D12GraphicsCommandList::from_raw_borrowed(&p.command_list),
            ID3D12Resource::from_raw_borrowed(&p.current.resource),
            ID3D12Resource::from_raw_borrowed(&p.output.resource),
        )
    }) else {
        return ffx::ERROR;
    };
    let (current_state, output_state) = (d3d12_state(p.current.state), d3d12_state(p.output.state));
    let interface = INTERFACE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let out_size = [p.output.description.width, p.output.description.height];
    let interface = interface.filter(|i| !i.planes.is_empty() && i.size == out_size);
    let to = |resource: &ID3D12Resource, from: D3D12_RESOURCE_STATES, to: D3D12_RESOURCE_STATES| {
        if from != to {
            // SAFETY: an open list the runtime gave and its resources.
            unsafe { list.ResourceBarrier(&[crate::host::transition(resource, from, to)]) };
        }
    };
    to(current, current_state, D3D12_RESOURCE_STATE_COPY_SOURCE);
    to(output, output_state, D3D12_RESOURCE_STATE_COPY_DEST);
    // SAFETY: as above.
    unsafe { list.CopyResource(output, current) };
    let mut last = D3D12_RESOURCE_STATE_COPY_DEST;
    if let (Some(interface), Some(views)) = (interface, views(host)) {
        to(output, last, D3D12_RESOURCE_STATE_RENDER_TARGET);
        last = D3D12_RESOURCE_STATE_RENDER_TARGET;
        let slot = views.next.fetch_add(1, Relaxed) % VIEW_RING;
        let target = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: views.start + slot * views.step };
        // SAFETY: a slot of our own heap and the runtime's live buffer.
        unsafe { host.device.CreateRenderTargetView(output, None, target) };
        let _ = &views.heap;
        for (plane, viewed) in &interface.planes {
            crate::planes::record_to(host, list, target, interface.size, interface.format, plane, *viewed, true);
        }
    }
    to(output, last, output_state);
    to(current, D3D12_RESOURCE_STATE_COPY_SOURCE, current_state);
    OK
}

/// A frame generation context of the runtime's.
pub(crate) struct Context {
    handle: ffx::Context,
    /// The swap chain it was configured onto under AMD's swap chain (0: none).
    configured_onto: AtomicUsize,
    /// The number of the next frame given to it.
    next: AtomicU64,
    /// The version the runtime runs for it, as it names it.
    pub(crate) provider: String,
    /// The card memory it took, in bytes (0: not said).
    pub(crate) memory: u64,
    /// Its passes that are ours ([`crate::fgcar`]).
    pub(crate) patched: crate::fgcar::swap::Passes,
    /// With it the context makes pictures of any moment.
    moments: Option<Moments>,
}

/// What it takes to make another picture of a pair in the same context, at the cost of one texture instead of
/// all of a second context's.
struct Moments {
    /// AMD's copy of the frame before, at rest in unordered access. Each dispatch reads it, and ends by copying
    /// this frame into it for the next pair.
    before: ID3D12Resource,
    /// What it held as the pair began, at rest as a copy's destination; made at the first pair with two pictures.
    kept: OnceLock<ID3D12Resource>,
}

impl Moments {
    /// Of a context's `textures` the one of the frame before, by the name AMD gives it.
    fn of(textures: &[ID3D12Resource], size: [u32; 2]) -> Option<Moments> {
        let mut found = textures.iter().filter(|texture| {
            // SAFETY: a live resource.
            let desc = unsafe { texture.GetDesc() };
            (desc.Width, desc.Height, desc.MipLevels) == (u64::from(size[0]), size[1], 1)
                && crate::bufferbook::name_of(texture).starts_with("FI_PreviousInterpolationSou")
        });
        let before = found.next()?.clone();
        found.next().is_none().then(|| Moments { before, kept: OnceLock::new() })
    }

    /// Records on `list` a copy of what `before` holds, for [`Moments::put_back`].
    fn keep(&self, list: &ID3D12GraphicsCommandList) -> Result<(), String> {
        let (own, from, to) = (D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST);
        let kept = match self.kept.get() {
            Some(kept) => kept,
            None => {
                // SAFETY: a live resource.
                let desc = unsafe { self.before.GetDesc() };
                let made = crate::dlssfg::texture(&desc, to).ok_or("no texture to keep the frame before in")?;
                self.kept.get_or_init(|| made)
            }
        };
        // SAFETY: an open list; both textures alike and in their states of rest, which they are left in.
        unsafe {
            list.ResourceBarrier(&[transition(&self.before, own, from)]);
            list.CopyResource(kept, &self.before);
            list.ResourceBarrier(&[transition(&self.before, from, own)]);
        }
        Ok(())
    }

    /// Records on `list` the copy back.
    fn put_back(&self, list: &ID3D12GraphicsCommandList) {
        let Some(kept) = self.kept.get() else { return };
        let to = D3D12_RESOURCE_STATE_COPY_DEST;
        // SAFETY: as [`Moments::keep`].
        unsafe { list.ResourceBarrier(&[transition(kept, to, D3D12_RESOURCE_STATE_COPY_SOURCE)]) };
        self.take(list, kept);
        // SAFETY: as above.
        unsafe { list.ResourceBarrier(&[transition(kept, D3D12_RESOURCE_STATE_COPY_SOURCE, to)]) };
    }

    /// Records on `list` that `picture`, in a copy source's state, is the frame before from here on.
    fn take(&self, list: &ID3D12GraphicsCommandList, picture: &ID3D12Resource) {
        let (own, to) = (D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_DEST);
        // SAFETY: as [`Moments::keep`].
        unsafe {
            list.ResourceBarrier(&[transition(&self.before, own, to)]);
            list.CopyResource(&self.before, picture);
            list.ResourceBarrier(&[transition(&self.before, to, own)]);
        }
    }
}

/// A context by `create`: of the pinned version, or where that one is refused of the runtime's own pick, as without
/// the pin. One for any moment (`moment`) is made once: what a refused one left (passes swapped, a picture of the frame
/// before) would count for another version's.
fn made_or_newest(
    pin: Option<u64>,
    moment: bool,
    create: impl Fn(Option<u64>) -> Result<(u32, ffx::Context), String>,
) -> Result<(u32, ffx::Context), String> {
    let (result, handle) = create(pin)?;
    if pin.is_none() || moment || (result == OK && !handle.is_null()) {
        return Ok((result, handle));
    }
    tracing::warn!(result, "FSR frame generation: the pinned version was refused; made with the newest instead");
    create(None)
}

/// Why a context that runs `provider` makes no pictures of any moment, if it does not: with the passes `swapped`, and
/// whether its picture of the frame before was `found`.
fn not_for_moments(provider: &str, swapped: crate::fgcar::swap::Passes, found: bool) -> Option<&'static str> {
    if provider != MOMENT_VERSION {
        Some("it is for another version")
    } else if !swapped.any_moment() {
        Some("not every pass of AMD's was swapped")
    } else if !found {
        Some("its picture of the frame before was not found")
    } else {
        None
    }
}

/// `value` with `share` (0 to 1) in its last 12 bits, a two thousandth of it at the most.
fn told(value: f32, share: f32) -> f32 {
    f32::from_bits(value.to_bits() & !0xfff | (share * 4096.0).round().clamp(0.0, 4095.0) as u32)
}

// SAFETY: the runtime's handle, used under [`crate::dlssfg`]'s lock.
unsafe impl Send for Context {}
// SAFETY: as above.
unsafe impl Sync for Context {}

/// Err if the card was lost: AMD's code does not look, and would crash in its own
/// DLL on objects that are gone.
fn card_there() -> Result<(), String> {
    crate::descriptor::host::device_removed().map_or(Ok(()), |why| Err(format!("the card was lost ({why})")))
}

impl Drop for Context {
    fn drop(&mut self) {
        let Some(api) = ffx::api() else { return };
        if let Err(why) = card_there() {
            tracing::warn!("FSR frame generation: the context is left as it is: {why}");
            return;
        }
        // Under AMD's swap chain: generation off first, and its presents
        // waited for, so it calls this context no more.
        let onto = self.configured_onto.load(Relaxed);
        set_interface(None);
        if onto != 0 {
            let off = Configure {
                header: Header::new(ffx::CONFIGURE_FRAMEGENERATION),
                swap_chain: onto as *mut c_void,
                present_callback: std::ptr::null(),
                present_callback_context: std::ptr::null_mut(),
                generation_callback: std::ptr::null(),
                generation_callback_context: std::ptr::null_mut(),
                enabled: false,
                allow_async: false,
                hudless: Resource::NONE,
                flags: 0,
                only_generated: false,
                rect: [0; 4],
                frame: self.next.load(Relaxed),
            };
            // SAFETY: a context the runtime made; the description lives until the call returns.
            unsafe { (api.configure)(&mut self.handle, &off.header) };
            let mut swap: ffx::Context = SWAP_CONTEXT.load(Relaxed) as ffx::Context;
            if !swap.is_null() {
                let wait = WaitForPresents { header: Header::new(ffx::DISPATCH_FGSWAPCHAIN_WAIT_FOR_PRESENTS_DX12) };
                // SAFETY: the swap chain's context, kept for the run.
                unsafe { (api.dispatch)(&mut swap, &wait.header) };
            }
        }
        if ffx::faulted() {
            tracing::warn!("FSR frame generation: the context is left as it is: AMD's library faulted before");
            return;
        }
        // Every list of ours that named the context has run (as for NGX's
        // feature, `crate::dlssfg`). The SDK's shutdown configures the
        // context off first to flush its replacement swap chain's work,
        // which there is none of here.
        let _one = crate::fgaside::library();
        // SAFETY: a context the runtime made.
        let result = unsafe { (api.destroy)(&mut self.handle, std::ptr::null()) };
        if result != OK {
            tracing::warn!(result, "FSR frame generation: the context could not be destroyed");
        }
    }
}

/// What one generation is given.
pub(crate) struct Frame<'a> {
    /// The swap chain the pictures are shown on.
    pub swap_chain: *mut c_void,
    /// Our copies of the frame's depth and motion vectors, in the state of
    /// a shader's read outside the pixel stage.
    pub depth: &'a ID3D12Resource,
    pub vectors: &'a ID3D12Resource,
    /// The title's picture, in the same state; and the generated one's
    /// texture, in the state of unordered access. Each is left as it was.
    pub picture: &'a ID3D12Resource,
    /// One at least; at a rate as many as `phases` has.
    pub outputs: &'a [ID3D12Resource],
    /// The moments of the pictures in parts of the way from the frame before (0) to this one (1), of a context for
    /// any moment ([`Context::make_with`]): maybe none. Others make the one in the middle.
    pub phases: &'a [f32],
    /// How the camera went since the frame before, for the same contexts. What is `z` metres away, at `x` and `y`
    /// of the picture (-1 to 1, right and up), was `way[0] x + way[1] y + way[2] / z + s` times as far away then,
    /// with `s` the cosine of the camera's turn.
    pub way: [f32; 3],
    pub size: [u32; 2],
    pub format: DXGI_FORMAT,
    pub render: [u32; 2],
    /// As the title gives them to its upscaler: jitter in render pixels,
    /// the motion vectors' scale to pixels, the two plane distances in its
    /// order and the vertical field of view in radians.
    pub jitter: [f32; 2],
    pub vectors_scale: [f32; 2],
    pub planes: [f32; 2],
    pub fov: f32,
    pub frame_ms: f32,
    pub reset: bool,
    /// The camera in the world: its position and its unit axes.
    pub position: [f32; 3],
    pub up: [f32; 3],
    pub right: [f32; 3],
    pub forward: [f32; 3],
    /// The colour without the interface (`crate::hudless`), read by the
    /// configuration; none: the input stays empty.
    pub hudless: Option<&'a ID3D12Resource>,
    /// The car's marks ([`crate::fgcar`]), in the state of a shader's read
    /// outside the pixel stage.
    pub distortion: Option<&'a ID3D12Resource>,
}

impl Context {
    /// A context for pictures of `size` and `format`, from inputs of
    /// `render` at most, with creation `flags` ([`flags`]); `moment`: one that
    /// makes pictures of any moment. Where such a one cannot be made the
    /// run goes on without them ([`any_moment`]).
    pub(crate) fn make(size: [u32; 2], format: DXGI_FORMAT, render: [u32; 2], flags: u32, moment: bool) -> Result<Context, String> {
        let mut fixes = crate::fgcar::wanted();
        fixes.moment = moment;
        if proxy() {
            // AMD's swap chain runs the generation on a list of its own,
            // while the next frame's mark may be written: no car mask there.
            (fixes.car, fixes.low_fps) = (false, false);
        }
        let made = Context::make_with(size, format, render, flags, fixes);
        if moment && made.is_err() {
            ANY_MOMENT.store(false, Relaxed);
        }
        made
    }

    /// [`Context::make`] with the passes of the fixes in `fixes`.
    pub(crate) fn make_with(
        size: [u32; 2],
        format: DXGI_FORMAT,
        render: [u32; 2],
        flags: u32,
        fixes: crate::fgcar::swap::Wanted,
    ) -> Result<Context, String> {
        let _part = crate::firsttargets::timed(crate::firsttargets::Part::FrameGeneration);
        let api = ffx::api().ok_or("no FidelityFX runtime")?;
        card_there()?;
        // One creation, with the chain made anew for it: the version of the headers, the
        // pinned version if any (`LARP_FSR_FG_VERSION`), the backend.
        let create = |pin: Option<u64>| -> Result<(u32, ffx::Context), String> {
            let mut backend = ffx::backend().ok_or("no host device")?;
            let mut allocators = Allocators {
                header: Header::new(ALLOCATORS),
                resource: make_texture as *const c_void,
                free_resource: free_texture as *const c_void,
                heap: std::ptr::null(),
                free_heap: std::ptr::null(),
                constants: std::ptr::null(),
            };
            if fixes.moment {
                backend.header().next = &mut allocators.header;
            }
            let mut over = OverrideVersion { header: Header { kind: ffx::OVERRIDE_VERSION, next: backend.header() }, id: pin.unwrap_or(0) };
            let after: *mut Header = if pin.is_some() { &mut over.header } else { backend.header() };
            let mut version = CreateVersion { header: Header { kind: ffx::CREATE_FRAMEGENERATION_VERSION, next: after }, version: HEADERS_VERSION };
            let mut desc = CreateDesc {
                header: Header { kind: ffx::CREATE_FRAMEGENERATION, next: &mut version.header },
                flags,
                display: size,
                max_render: render,
                format: ffx::surface_format(format),
            };
            let mut handle: ffx::Context = std::ptr::null_mut();
            let result = {
                let _one = crate::fgaside::library();
                // SAFETY: a chain of descriptions that live until the call returns.
                unsafe { ffx::create_frame_generation(&mut handle, &mut desc.header) }
            };
            Ok((result, handle))
        };
        let pinned = pinned_version();
        TEXTURES.with(|all| all.borrow_mut().clear());
        let make = || made_or_newest(pinned.as_ref().map(|(id, _)| *id), fixes.moment, create);
        // The runtime makes its pipelines in this call.
        let host = crate::host::host().filter(|_| fixes.any());
        let (made, swapped) = match host {
            Some(host) => crate::fgcar::swap::creating(&host.device, flags & DEPTH_INVERTED != 0, fixes, make),
            None => (make(), Default::default()),
        };
        let textures = TEXTURES.with(|all| std::mem::take(&mut *all.borrow_mut()));
        let (result, mut handle) = made?;
        if result != OK || handle.is_null() {
            return Err(format!("the context could not be made (FidelityFX {result})"));
        }
        let provider = ffx::provider(&mut handle).unwrap_or_else(|| "?".to_owned());
        let mut usage = MemoryUsage::default();
        let mut query = MemoryQuery { header: Header::new(ffx::QUERY_FRAMEGENERATION_GPU_MEMORY_USAGE), usage: &mut usage };
        // SAFETY: a context the runtime made; it writes the usage.
        let memory = if unsafe { (api.query)(&mut handle, &mut query.header) } == OK { usage.total } else { 0 };
        let moments = fixes.moment.then(|| Moments::of(&textures, size)).flatten();
        let context =
            Context { handle, configured_onto: AtomicUsize::new(0), next: AtomicU64::new(0), provider, memory, patched: swapped, moments };
        if fixes.moment {
            // (Let go again: a pass of AMD's among ours reads as the middle what lies elsewhere.)
            if let Some(what) = not_for_moments(&context.provider, swapped, context.moments.is_some()) {
                return Err(format!("to a frame rate it is not there with version {}: {what}; 2x from here on", context.provider));
            }
            tracing::info!(version = %context.provider, car = swapped.car(), "FSR frame generation to a frame rate: active, AMD's passes swapped for ours");
        } else if host.is_some() {
            crate::fgcar::swap::say(&context.provider, fixes, swapped);
        }
        Ok(context)
    }

    /// Whether it makes pictures of any moment.
    pub(crate) fn any_moment(&self) -> bool {
        self.moments.is_some()
    }

    /// Records the generation of the frame before `f`'s picture on `list`, or of
    /// those of its moments;
    /// Err: the call that failed and its code.
    pub(crate) fn generate(&self, list: &ID3D12GraphicsCommandList, f: &Frame) -> Result<(), String> {
        let api = ffx::api().ok_or("no FidelityFX runtime")?;
        card_there()?;
        // Its first frame has none before it: every picture made is this one's.
        let reset = f.reset || self.any_moment() && self.next.load(Relaxed) == 0;
        if let Some(moments) = &self.moments
            && f.phases.is_empty()
            && !reset
        {
            // No picture of this pair: all the next one needs of it is this frame.
            let (read, from) = (D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_COPY_SOURCE);
            let source = f.hudless.unwrap_or(f.picture);
            // SAFETY: an open list and a live picture in the state [`Frame`] says.
            unsafe { list.ResourceBarrier(&[transition(source, read, from)]) };
            moments.take(list, source);
            // SAFETY: as above.
            unsafe { list.ResourceBarrier(&[transition(source, from, read)]) };
            return Ok(());
        }
        let frame = self.next.fetch_add(1, Relaxed);
        let rect = [0, 0, f.size[0] as i32, f.size[1] as i32];
        let mut handle = self.handle;
        // Under AMD's swap chain it generates and shows the frame itself:
        // the context goes onto it, with the callback that records the
        // generation, and only the configuration and preparation are ours.
        let onto = proxy();
        let own_flags = if onto { 0 } else { NO_SWAP_CHAIN };
        // (The runtime forgets the field at each configuration that names none.)
        let mut distortion = f.distortion.map(|field| RegisterDistortion {
            header: Header::new(REGISTER_DISTORTION),
            resource: ffx::resource(field, ffx::STATE_COMPUTE_READ),
        });
        let mut configure = Configure {
            header: Header::new(ffx::CONFIGURE_FRAMEGENERATION),
            swap_chain: f.swap_chain,
            // Under AMD's swap chain: the interface drawn over every
            // picture it shows, real or generated.
            present_callback: if onto { present_callback as *const c_void } else { std::ptr::null() },
            present_callback_context: std::ptr::null_mut(),
            generation_callback: if onto { generation_callback as *const c_void } else { std::ptr::null() },
            generation_callback_context: if onto { self.handle } else { std::ptr::null_mut() },
            enabled: true,
            allow_async: false,
            hudless: f.hudless.map_or(Resource::NONE, |t| ffx::resource(t, ffx::STATE_COMPUTE_READ)),
            flags: own_flags,
            only_generated: false,
            rect,
            frame,
        };
        if let Some(field) = &mut distortion {
            configure.header.next = &mut field.header;
        }
        if onto {
            self.configured_onto.store(f.swap_chain as usize, Relaxed);
        }
        // SAFETY: a context the runtime made and a chain of descriptions that
        // live until the call returns.
        let result = unsafe { (api.configure)(&mut handle, &configure.header) };
        if result != OK {
            return Err(format!("configuring returned FidelityFX {result}"));
        }
        let (mut frame_ms, mut planes) = (f.frame_ms, f.planes);
        if self.any_moment() {
            // (`patches/fsr3-any-moment.patch`, `LarpFarther`. AMD's code gives the frame's time to its passes, none
            // of which reads it, and the planes in the order they come in.)
            frame_ms = f.way[2];
            planes = [told(planes[0], 0.5 + 0.5 * f.way[0]), told(planes[1], 0.5 + 0.5 * f.way[1])];
        }
        let prepare = Prepare {
            header: Header::new(ffx::DISPATCH_FRAMEGENERATION_PREPARE_V2),
            frame,
            flags: own_flags,
            list: list.as_raw(),
            render: f.render,
            jitter: f.jitter,
            vectors_scale: f.vectors_scale.map(|v| if v == 0.0 { 1.0 } else { v }),
            frame_ms,
            reset,
            near: planes[0],
            far: planes[1],
            fov: f.fov,
            // As AMD's sample: the runtime's own unit.
            meters: 0.0,
            depth: ffx::resource(f.depth, ffx::STATE_COMPUTE_READ),
            vectors: ffx::resource(f.vectors, ffx::STATE_COMPUTE_READ),
            position: f.position,
            up: f.up,
            right: f.right,
            forward: f.forward,
        };
        // SAFETY: as above; an open list of ours and live textures.
        let result = unsafe { (api.dispatch)(&mut handle, &prepare.header) };
        if result != OK {
            return Err(format!("the preparation returned FidelityFX {result}"));
        }
        if onto {
            return Ok(());
        }
        let hdr = hdr(f.format);
        let mut generate = |output: &ID3D12Resource, luminance: [f32; 2]| {
            let mut outputs = [Resource::NONE; 4];
            outputs[0] = ffx::resource(output, ffx::STATE_UNORDERED_ACCESS);
            let generate = Generate {
                header: Header::new(ffx::DISPATCH_FRAMEGENERATION),
                list: list.as_raw(),
                picture: ffx::resource(f.picture, ffx::STATE_COMPUTE_READ),
                outputs,
                count: 1,
                reset,
                // scRGB's 1.0 is 80 nits: a range of 0 to 80 leaves its values
                // as they are in the runtime's linear colour.
                transfer: if hdr { TRANSFER_SCRGB } else { TRANSFER_SRGB },
                luminance,
                rect,
                frame,
            };
            // SAFETY: as above.
            match unsafe { (api.dispatch)(&mut handle, &generate.header) } {
                OK => Ok(()),
                result => Err(format!("the generation returned FidelityFX {result}")),
            }
        };
        let Some(moments) = &self.moments else {
            return generate(&f.outputs[0], if hdr { [0.0, 80.0] } else { [0.0, 0.0] });
        };
        // Started anew one picture is made in any case: AMD's code takes the frame in with it.
        let phases = if f.phases.is_empty() { &[0.5][..] } else { f.phases };
        let several = !reset && phases.len() > 1;
        if several {
            // A reset needs no history copy and would clear the failure counter every other frame.
            if let Err(why) = moments.keep(list) {
                ANY_MOMENT.store(false, Relaxed);
                return Err(format!("{why}; falling back to FSR 2x"));
            }
        }
        for (n, (output, &phase)) in f.outputs.iter().zip(phases).enumerate() {
            if several && n > 0 {
                moments.put_back(list);
            }
            // (Never 0: the least that can be told is a 4096th. The brightest luminance is read for HDR10 alone but
            // for scRGB, where it moves by less than a two thousandth.)
            generate(output, [0.0, told(80.0, phase.max(1.0 / 4096.0))])?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The passes read 12 bits of a constant as a share; the constant itself hardly moves.
    #[test]
    fn a_share_goes_in_the_last_bits_of_a_constant() {
        for value in [80.0, 0.05, 0.1, 1000.0, 10_000.0] {
            for share in [0.0, 1.0 / 4096.0, 0.25, 0.5, 0.731, 0.9998] {
                let packed = told(value, share);
                let read = (packed.to_bits() & 0xfff) as f32 / 4096.0;
                assert!((read - share).abs() <= 0.5 / 4096.0, "{share} in {value} reads as {read}");
                assert!((packed / value - 1.0).abs() < 1.0 / 2048.0, "{value} became {packed}");
            }
            // (Out of range: the nearest that can be told.)
            assert_eq!(told(value, 1.5).to_bits() & 0xfff, 0xfff);
            assert_eq!(told(value, -0.5).to_bits() & 0xfff, 0);
        }
    }

    /// A refused pin goes on with the newest at 2x, as ever; a context for any moment is never made of a second try, nor
    /// of another version, whatever was swapped and found by then.
    #[test]
    fn a_refused_version_is_never_one_for_any_moment() {
        let there = std::ptr::dangling_mut::<c_void>() as ffx::Context;
        let refuses = |tried: &RefCell<Vec<Option<u64>>>, pin: Option<u64>| {
            tried.borrow_mut().push(pin);
            Ok(if pin.is_some() { (ffx::ERROR, std::ptr::null_mut()) } else { (OK, there) })
        };
        for (moment, tries, result) in [(false, vec![Some(7), None], OK), (true, vec![Some(7)], ffx::ERROR)] {
            let tried = RefCell::new(Vec::new());
            assert_eq!(made_or_newest(Some(7), moment, |pin| refuses(&tried, pin)).unwrap().0, result);
            assert_eq!(*tried.borrow(), tries);
        }
        let tried = RefCell::new(Vec::new());
        assert_eq!(made_or_newest(None, true, |pin| refuses(&tried, pin)).unwrap(), (OK, there));
        let every = crate::fgcar::swap::Passes::every_moment();
        assert_eq!(not_for_moments(MOMENT_VERSION, every, true), None);
        for (provider, swapped, found) in [("4.0.0", every, true), ("?", every, true), (MOMENT_VERSION, Default::default(), true), (MOMENT_VERSION, every, false)] {
            assert!(not_for_moments(provider, swapped, found).is_some(), "{provider}");
        }
    }

    /// Only the version ours are made from is offered to a frame rate; without a device of ours none is.
    #[test]
    fn another_version_is_not_offered_to_a_frame_rate() {
        for versions in [&["4.0.0", "3.1.6"][..], &["3.1.5"], &[]] {
            look_for_any_moment(&versions.iter().map(|v| (*v).to_owned()).collect::<Vec<_>>());
            assert!(!any_moment(), "{versions:?}");
        }
    }
}
