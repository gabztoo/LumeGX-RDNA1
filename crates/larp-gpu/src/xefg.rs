//! Intel XeSS frame generation (`LARP_XESS_FG=<2..4>`, the multiplier: 2x to 4x, within what the card offers) from
//! Intel's `libxess_fg.dll` and `libxell.dll` in `LARP_XESS_PATH`. Unlike [`crate::dlssfg`], whose own pacer shows
//! the frames it generates, XeSS FG is a swap chain: Intel's proxy is made in place of ours ([`swap_chain`]) and
//! generates and paces the frames itself at each present. It needs Intel's latency library (XeLL) beside it, whose
//! markers carry each frame's present id.
//!
//! Each frame's inputs are the ones the upscaler's dispatch gives frame generation ([`crate::dlssfg::dispatched`]:
//! our copies of its depth and motion vectors, its jitter and motion-vector scale, the camera), tagged on the list
//! that copies the frame into the back buffer ([`tag`]), with the picture before the title's interface planes as the
//! HUD-less picture: the interface is kept out of the generated frames. Works with any upscaler of the layer's (FSR,
//! XeSS, DLSS), not with the title's own (no dispatch of ours gives the inputs).
//!
//! Ported from MrEikka/jaxe (GPL-3.0, as larp), `crates/jaxe-gpu/src/xefg.rs`. While its swap chain presents,
//! FSR/DLSS frame generation ([`crate::dlssfg`]) and AMD's swap chain ([`crate::fsrfg`]) stay off: one generator.

use std::ffi::{CStr, c_char, c_void};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_STATES, ID3D12CommandQueue, ID3D12Device, ID3D12GraphicsCommandList, ID3D12Resource};
use windows::Win32::Graphics::Dxgi::{DXGI_SWAP_CHAIN_DESC1, IDXGIFactory2, IDXGISwapChain3, IDXGISwapChain4};
use windows::core::{GUID, Interface};

use crate::dlssfg::XefgInputs;

type Handle = *mut c_void;
type LogFn = unsafe extern "C" fn(*const c_char, u32, *mut c_void);

const SUCCESS: i32 = 0;
// xefg_swapchain.h, xefg_swapchain_d3d12.h, xell.h (XeSS SDK 3.0).
const INIT_INVERTED_DEPTH: u32 = 1 << 0;
const INIT_HIGH_RES_MV: u32 = 1 << 2;
const INIT_JITTERED_MV: u32 = 1 << 4;
const RES_HUDLESS_COLOR: u32 = 0;
const RES_DEPTH: u32 = 1;
const RES_MOTION_VECTOR: u32 = 2;
const RV_ONLY_NOW: u32 = 1;
const UI_MODE_BACKBUFFER_HUDLESS: u32 = 4;
const LOG_WARNING: u32 = 2;
const XELL_SIMULATION_START: u32 = 0;
const XELL_SIMULATION_END: u32 = 1;
const XELL_RENDERSUBMIT_START: u32 = 2;
const XELL_RENDERSUBMIT_END: u32 = 3;
const XELL_PRESENT_START: u32 = 4;
const XELL_PRESENT_END: u32 = 5;

#[repr(C)]
struct InitParams {
    application_swap_chain: *mut c_void,
    init_flags: u32,
    max_interpolated_frames: u32,
    creation_node_mask: u32,
    visible_node_mask: u32,
    temp_buffer_heap: *mut c_void,
    buffer_heap_offset: u64,
    temp_texture_heap: *mut c_void,
    texture_heap_offset: u64,
    pipeline_library: *mut c_void,
    ui_mode: u32,
}

#[repr(C)]
struct ResourceData {
    kind: u32,
    validity: u32,
    base: [u32; 2],
    size: [u32; 2],
    resource: *mut c_void,
    incoming_state: i32,
}

#[repr(C)]
struct FrameConstants {
    view: [f32; 16],
    projection: [f32; 16],
    jitter: [f32; 2],
    motion_scale: [f32; 2],
    reset_history: u32,
    frame_render_time: f32,
}

#[repr(C)]
#[derive(Default)]
struct PresentStatus {
    frames_presented: u32,
    frame_gen_result: i32,
    is_frame_gen_enabled: u32,
}

#[repr(C)]
#[derive(Default)]
struct Properties {
    required_descriptor_count: u32,
    temp_buffer_heap_size: u64,
    temp_texture_heap_size: u64,
    constant_buffer_size: u64,
    max_supported_interpolations: u32,
}

#[repr(C)]
#[derive(Default)]
struct Version {
    major: u16,
    minor: u16,
    patch: u16,
    reserved: u16,
}

#[repr(C)]
struct SleepParams {
    minimum_interval_us: u32,
    bits: u32,
}

const _: () = {
    assert!(size_of::<InitParams>() == 72);
    assert!(size_of::<ResourceData>() == 40);
    assert!(size_of::<FrameConstants>() == 152);
    assert!(size_of::<Properties>() == 40);
};

struct Api {
    create: unsafe extern "C" fn(*mut c_void, *mut Handle) -> i32,
    set_logging: unsafe extern "C" fn(Handle, u32, LogFn, *mut c_void) -> i32,
    set_latency: unsafe extern "C" fn(Handle, Handle) -> i32,
    init_from_desc: unsafe extern "C" fn(Handle, HWND, *const DXGI_SWAP_CHAIN_DESC1, *const c_void, *mut c_void, *mut c_void, *const InitParams) -> i32,
    swap_chain_ptr: unsafe extern "C" fn(Handle, *const GUID, *mut *mut c_void) -> i32,
    properties: unsafe extern "C" fn(Handle, *mut Properties) -> i32,
    set_interpolated: unsafe extern "C" fn(Handle, u32) -> i32,
    set_enabled: unsafe extern "C" fn(Handle, u32) -> i32,
    tag_resource: unsafe extern "C" fn(Handle, *mut c_void, u32, *const ResourceData) -> i32,
    tag_constants: unsafe extern "C" fn(Handle, u32, *const FrameConstants) -> i32,
    set_present_id: unsafe extern "C" fn(Handle, u32) -> i32,
    last_status: unsafe extern "C" fn(Handle, *mut PresentStatus) -> i32,
    xell_create: unsafe extern "C" fn(*mut c_void, *mut Handle) -> i32,
    xell_sleep_mode: unsafe extern "C" fn(Handle, *const SleepParams) -> i32,
    xell_sleep: unsafe extern "C" fn(Handle, u32) -> i32,
    xell_marker: unsafe extern "C" fn(Handle, u32, u32) -> i32,
    /// Both let go what a making that failed half way left.
    destroy: Option<unsafe extern "C" fn(Handle) -> i32>,
    xell_destroy: Option<unsafe extern "C" fn(Handle) -> i32>,
}

static API: OnceLock<Result<Api, String>> = OnceLock::new();
static VERSION: OnceLock<String> = OnceLock::new();

/// The multiplier asked for (`LARP_XESS_FG`: 2 to 4; anything else: off).
fn asked() -> u32 {
    static ASKED: OnceLock<u32> = OnceLock::new();
    // (Not beside OptiScaler's own frame generation: `crate::optiscaler`.)
    *ASKED.get_or_init(|| if crate::optiscaler::at_start() { 0 } else { in_environment() })
}

fn in_environment() -> u32 {
    std::env::var("LARP_XESS_FG").ok().and_then(|v| v.trim().trim_end_matches(['x', 'X']).parse().ok()).filter(|n| (2..=4).contains(n)).unwrap_or(0)
}

/// It was asked for, and stays out as OptiScaler generates: the pictures it was to show to each frame.
pub(crate) fn left_out() -> Option<u32> {
    Some(in_environment()).filter(|&shown| shown > 0 && !on())
}

/// XeSS frame generation is asked for in this run (the upscaler dispatch then gathers its inputs).
pub(crate) fn on() -> bool {
    asked() > 0
}

/// The pictures shown to each of the title's frames, as asked for, where Intel's swap chain presents.
pub(crate) fn asked_for() -> Option<u32> {
    presents().then(asked)
}

/// Frames Intel's swap chain has shown besides those the layer presented.
pub(crate) fn generated() -> u64 {
    GENERATED.load(Relaxed)
}

/// Intel's swap chain presents in this run (made at the swap chain's creation).
pub(crate) fn presents() -> bool {
    held().is_some()
}

/// The frames shown to each of the title's while XeSS FG generates now (0: not generating).
static SHOWN_EACH: AtomicU32 = AtomicU32::new(0);
static GENERATED: AtomicU64 = AtomicU64::new(0);

/// For the overlay: XeSS FG's version and the multiplier while it generates.
pub(crate) fn status() -> Option<(String, u32)> {
    let each = SHOWN_EACH.load(Relaxed);
    (each > 1).then(|| (VERSION.get().cloned().unwrap_or_default(), each))
}

fn load() -> Result<Api, String> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
    let dir = std::env::var("LARP_XESS_PATH").ok().filter(|p| !p.trim().is_empty()).ok_or("LARP_XESS_PATH unset")?;
    let open = |name: &str| -> Result<_, String> {
        let path = format!(r"{}\{name}", dir.trim_end_matches(['\\', '/']));
        let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
        // SAFETY: a terminated path.
        let module = unsafe { LoadLibraryExW(wide.as_ptr(), null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
        if module.is_null() { Err(format!("no {path}")) } else { Ok(module) }
    };
    let xell = open("libxell.dll")?;
    let fg = open("libxess_fg.dll")?;
    let find = |m, name: &CStr| -> Result<usize, String> {
        // SAFETY: a loaded module and a terminated name.
        unsafe { GetProcAddress(m, name.as_ptr().cast()) }.map(|f| f as usize).ok_or_else(|| format!("no {}", name.to_string_lossy()))
    };
    macro_rules! f {
        ($m:expr, $n:literal) => {
            // SAFETY: the SDK's export of the field's signature.
            unsafe { std::mem::transmute::<usize, _>(find($m, $n)?) }
        };
    }
    let mut v = Version::default();
    let get_version: unsafe extern "C" fn(*mut Version) -> i32 = f!(fg, c"xefgSwapChainGetVersion");
    // SAFETY: room for the answer.
    if unsafe { get_version(&mut v) } == SUCCESS {
        let _ = VERSION.set(format!("{}.{}.{}", v.major, v.minor, v.patch));
    }
    Ok(Api {
        create: f!(fg, c"xefgSwapChainD3D12CreateContext"),
        set_logging: f!(fg, c"xefgSwapChainSetLoggingCallback"),
        set_latency: f!(fg, c"xefgSwapChainSetLatencyReduction"),
        init_from_desc: f!(fg, c"xefgSwapChainD3D12InitFromSwapChainDesc"),
        swap_chain_ptr: f!(fg, c"xefgSwapChainD3D12GetSwapChainPtr"),
        properties: f!(fg, c"xefgSwapChainGetProperties"),
        set_interpolated: f!(fg, c"xefgSwapChainSetNumInterpolatedFrames"),
        set_enabled: f!(fg, c"xefgSwapChainSetEnabled"),
        tag_resource: f!(fg, c"xefgSwapChainD3D12TagFrameResource"),
        tag_constants: f!(fg, c"xefgSwapChainTagFrameConstants"),
        set_present_id: f!(fg, c"xefgSwapChainSetPresentId"),
        last_status: f!(fg, c"xefgSwapChainGetLastPresentStatus"),
        xell_create: f!(xell, c"xellD3D12CreateContext"),
        xell_sleep_mode: f!(xell, c"xellSetSleepMode"),
        xell_sleep: f!(xell, c"xellSleep"),
        xell_marker: f!(xell, c"xellAddMarkerData"),
        // SAFETY: the SDK's exports of these signatures.
        destroy: find(fg, c"xefgSwapChainDestroy").ok().map(|f| unsafe { std::mem::transmute::<usize, _>(f) }),
        // SAFETY: as above.
        xell_destroy: find(xell, c"xellDestroyContext").ok().map(|f| unsafe { std::mem::transmute::<usize, _>(f) }),
    })
}

fn api() -> Option<&'static Api> {
    match API.get_or_init(load) {
        Ok(api) => Some(api),
        Err(why) => {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::warn!(asked = asked(), why, "XeSS frame generation: not loaded; frames are presented as they are");
            }
            None
        }
    }
}

unsafe extern "C" fn log(message: *const c_char, level: u32, _: *mut c_void) {
    if message.is_null() {
        return;
    }
    // SAFETY: the SDK passes a terminated message for the call.
    let text = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    if level >= 3 {
        tracing::warn!(%text, "XeSS frame generation");
    } else {
        tracing::info!(%text, "XeSS frame generation");
    }
}

/// The running context: XeSS FG's and XeLL's, the present id both carry, the flags it was made with.
struct Running {
    fg: Handle,
    xell: Handle,
    id: u32,
    flags: u32,
    enabled: bool,
    tagged: bool,
    /// The frame id last given to `xellSleep`.
    slept: Option<u32>,
    meter: Meter,
}

/// What a log line every 5 s says of the presents through Intel's swap chain: the times between them, the pictures
/// shown, XeLL's waits, and the frames generation paused for (no inputs, or switched off and on again).
struct Meter {
    start: std::time::Instant,
    last: Option<std::time::Instant>,
    presents: u32,
    shown: u64,
    longest_ms: f32,
    over_50: u32,
    over_100: u32,
    untagged: u32,
    pauses: u32,
    sleep_ms: f64,
    sleep_longest_ms: f32,
}

impl Meter {
    fn new() -> Meter {
        Meter {
            start: std::time::Instant::now(),
            last: None,
            presents: 0,
            shown: 0,
            longest_ms: 0.0,
            over_50: 0,
            over_100: 0,
            untagged: 0,
            pauses: 0,
            sleep_ms: 0.0,
            sleep_longest_ms: 0.0,
        }
    }

    fn presented(&mut self, shown: u32) {
        let now = std::time::Instant::now();
        if let Some(last) = self.last {
            let ms = now.duration_since(last).as_secs_f32() * 1000.0;
            self.longest_ms = self.longest_ms.max(ms);
            self.over_50 += u32::from(ms > 50.0);
            self.over_100 += u32::from(ms > 100.0);
        }
        self.last = Some(now);
        self.presents += 1;
        self.shown += u64::from(shown.max(1));
        let secs = now.duration_since(self.start).as_secs_f64();
        if secs >= 5.0 {
            tracing::info!(
                "XeSS frame generation: {:.1} presents a second, {:.1} pictures shown; between presents longest {:.1} ms, {} over 50 ms, {} over 100 ms; {} without inputs, {} paused; XeLL waited {:.1} ms a present, longest {:.1}",
                f64::from(self.presents) / secs,
                self.shown as f64 / secs,
                self.longest_ms,
                self.over_50,
                self.over_100,
                self.untagged,
                self.pauses,
                self.sleep_ms / f64::from(self.presents.max(1)),
                self.sleep_longest_ms,
            );
            let last = self.last;
            *self = Meter::new();
            self.last = last;
        }
    }
}

// SAFETY: used under the presenter's lock, one thread at a time.
unsafe impl Send for Running {}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

fn held() -> std::sync::MutexGuard<'static, Option<Running>> {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner())
}

/// What is made so far of Intel's swap chain. Let go before it is whole, all of it goes: its
/// swap chain may have the window, and another one is refused there as long as it does.
struct Half<'a> {
    api: &'a Api,
    xell: Handle,
    fg: Handle,
    chain: *mut c_void,
}

impl Drop for Half<'_> {
    fn drop(&mut self) {
        if !self.chain.is_null() {
            // SAFETY: the one reference the SDK gave out.
            drop(unsafe { windows::core::IUnknown::from_raw(self.chain) });
        }
        for (handle, destroy, what) in
            [(self.fg, self.api.destroy, "xefgSwapChainDestroy"), (self.xell, self.api.xell_destroy, "xellDestroyContext")]
        {
            if let Some(destroy) = destroy.filter(|_| !handle.is_null()) {
                // SAFETY: a context made and used by nobody.
                said(what, unsafe { destroy(handle) });
            }
        }
    }
}

/// Intel's proxy swap chain for `hwnd` in place of a plain one, when XeSS FG is asked for; `None` (asked for or
/// not) leaves the plain one to the caller. Depth inverted, motion vectors at render size without jitter: the
/// title's (1.0.2.1); a frame of another kind is presented without generation.
pub(crate) fn swap_chain(
    factory: &IDXGIFactory2,
    device: &ID3D12Device,
    queue: &ID3D12CommandQueue,
    hwnd: HWND,
    desc: &DXGI_SWAP_CHAIN_DESC1,
) -> Option<IDXGISwapChain3> {
    if !on() {
        return None;
    }
    // (Its library is loaded and its programs compiled here: the title's watchdog waits for it.)
    let _call = crate::stall::title_call(crate::stall::Making::FrameGeneration);
    make(api()?, factory.as_raw(), device.as_raw(), queue.as_raw(), hwnd, desc)
}

/// [`swap_chain`] by `api`; the objects as the SDK takes them.
fn make(
    api: &Api,
    factory: *mut c_void,
    device: *mut c_void,
    queue: *mut c_void,
    hwnd: HWND,
    desc: &DXGI_SWAP_CHAIN_DESC1,
) -> Option<IDXGISwapChain3> {
    let mut half = Half { api, xell: null_mut(), fg: null_mut(), chain: null_mut() };
    // SAFETY: the host device and room for the handle.
    if unsafe { (api.xell_create)(device, &mut half.xell) } != SUCCESS || half.xell.is_null() {
        tracing::warn!(asked = asked(), "XeSS frame generation: XeLL could not be made; presenting without it");
        return None;
    }
    // SAFETY: a made XeLL context. Latency reduction on (`bLowLatencyMode`, bit 0): Intel's swap chain generates
    // nothing while it is off ("Frame generation will be disabled if XeLL is not initialized and enabled",
    // xess_fg_developer_guide); each frame id is first given to `xellSleep` ([`sleep`]).
    let xell = half.xell;
    let code = unsafe { (api.xell_sleep_mode)(xell, &SleepParams { minimum_interval_us: 0, bits: 1 }) };
    said("xellSetSleepMode", code);
    // SAFETY: as above.
    let code = unsafe { (api.create)(device, &mut half.fg) };
    let fg = half.fg;
    if code < SUCCESS || fg.is_null() {
        tracing::warn!(asked = asked(), code, "XeSS frame generation: not supported on this device; presenting without it");
        return None;
    }
    let flags = INIT_INVERTED_DEPTH;
    let params = InitParams {
        application_swap_chain: null_mut(),
        init_flags: flags,
        // The most the card offers (a fixed number past it is refused: "invalid argument" off Intel cards, which
        // offer one); the multiplier asked is set below within it.
        max_interpolated_frames: u32::MAX,
        creation_node_mask: 0,
        visible_node_mask: 0,
        temp_buffer_heap: null_mut(),
        buffer_heap_offset: 0,
        temp_texture_heap: null_mut(),
        texture_heap_offset: 0,
        pipeline_library: null_mut(),
        ui_mode: UI_MODE_BACKBUFFER_HUDLESS,
    };
    // SAFETY: live handles; the description, factory and queue outlive the call.
    let code = unsafe {
        said("xefgSwapChainSetLoggingCallback", (api.set_logging)(fg, LOG_WARNING, log, null_mut()));
        said("xefgSwapChainSetLatencyReduction", (api.set_latency)(fg, xell));
        let code = (api.init_from_desc)(fg, hwnd, desc, null(), queue, factory, &params);
        if code == SUCCESS { (api.swap_chain_ptr)(fg, &IDXGISwapChain4::IID, &mut half.chain) } else { code }
    };
    if code < SUCCESS || half.chain.is_null() {
        tracing::warn!(asked = asked(), code, "XeSS frame generation: its swap chain could not be made; presenting without it");
        return None;
    }
    // SAFETY: the SDK hands out an IDXGISwapChain4, whose reference stays with `half` until it is whole.
    let shows = unsafe { IDXGISwapChain4::from_raw_borrowed(&half.chain) }.and_then(|chain| chain.cast().ok());
    let Some(shows) = shows else {
        tracing::warn!(asked = asked(), "XeSS frame generation: its swap chain is of an older kind; presenting without it");
        return None;
    };
    let mut props = Properties::default();
    // SAFETY: a made context and room for the answer.
    let code = unsafe { (api.properties)(fg, &mut props) };
    said("xefgSwapChainGetProperties", code);
    let interpolated = (asked() - 1).min(props.max_supported_interpolations.max(1));
    // SAFETY: as above.
    let code = unsafe { (api.set_interpolated)(fg, interpolated) };
    said("xefgSwapChainSetNumInterpolatedFrames", code);
    tracing::info!(
        version = VERSION.get().map_or("?", String::as_str),
        asked = asked(),
        most = props.max_supported_interpolations + 1,
        multiplier = interpolated + 1,
        "XeSS frame generation: its swap chain presents"
    );
    *held() = Some(Running { fg, xell, id: 1, flags, enabled: false, tagged: false, slept: None, meter: Meter::new() });
    SHOWN_EACH.store(0, Relaxed);
    // SAFETY: that one reference; ours is `shows`.
    drop(unsafe { windows::core::IUnknown::from_raw(half.chain) });
    std::mem::forget(half);
    Some(shows)
}

fn flat(m: [[f32; 4]; 4]) -> [f32; 16] {
    let mut out = [0.0; 16];
    for (i, row) in m.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(row);
    }
    out
}

const IDENTITY: [f32; 16] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

/// Tags the frame about to be presented, on `list` (the one that copies it into the back buffer): its depth and
/// motion vectors, `hudless` (the picture before the interface planes, in `hudless_state`, `size`) and constants.
/// Without inputs (no dispatch of the layer's upscaler this frame) generation pauses. What comes back is read by
/// `list` and kept by the caller until it has run: with new copies made, or none wanted any more, nothing else holds it.
#[must_use]
pub(crate) fn tag(
    list: &ID3D12GraphicsCommandList,
    hudless: &ID3D12Resource,
    hudless_state: D3D12_RESOURCE_STATES,
    size: [u32; 2],
) -> Option<XefgInputs> {
    let mut running = held();
    let r = running.as_mut()?;
    let api = api()?;
    let id = r.id;
    sleep(api, r);
    // SAFETY: a live XeLL context; markers of the frame's id.
    unsafe {
        for marker in [XELL_SIMULATION_START, XELL_SIMULATION_END, XELL_RENDERSUBMIT_START] {
            (api.xell_marker)(r.xell, id, marker);
        }
    }
    r.tagged = false;
    let Some(input) = crate::dlssfg::take_for_xefg() else {
        r.meter.untagged += 1;
        set_enabled(api, r, false);
        return None;
    };
    tag_with(api, r, list, input, hudless, hudless_state, size)
}

/// [`tag`] with the frame's `input`; `None` where `list` reads none of it.
fn tag_with(
    api: &Api,
    r: &mut Running,
    list: &ID3D12GraphicsCommandList,
    input: XefgInputs,
    hudless: &ID3D12Resource,
    hudless_state: D3D12_RESOURCE_STATES,
    size: [u32; 2],
) -> Option<XefgInputs> {
    let id = r.id;
    let want = (if input.depth_inverted { INIT_INVERTED_DEPTH } else { 0 })
        | (if input.vectors_jittered { INIT_JITTERED_MV } else { 0 })
        | (if input.vectors_at_output { INIT_HIGH_RES_MV } else { 0 });
    if want != r.flags {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(made = r.flags, frame = want, "XeSS frame generation: the frame's motion vectors or depth are of another kind; presented as they are (said once)");
        }
        set_enabled(api, r, false);
        return None;
    }
    let tag = |kind: u32, res: &ID3D12Resource, size: [u32; 2], state: D3D12_RESOURCE_STATES| ResourceData {
        kind,
        validity: RV_ONLY_NOW,
        base: [0, 0],
        size,
        resource: res.as_raw(),
        incoming_state: state.0,
    };
    let rest = crate::dlssfg::XEFG_INPUT_STATE;
    let (view, projection) = input.camera.map_or((IDENTITY, IDENTITY), |(v, p)| (flat(v), flat(p)));
    let constants = FrameConstants {
        view,
        projection,
        jitter: input.jitter,
        motion_scale: input.vectors_scale,
        reset_history: u32::from(input.reset || !r.enabled),
        frame_render_time: 0.0,
    };
    let raw = list.as_raw();
    // SAFETY: a live context and an open list; the resources live until the list has run (the frame's copies by
    // what this function gives back).
    let code = unsafe {
        let mut code = (api.tag_resource)(r.fg, raw, id, &tag(RES_DEPTH, &input.depth, input.render, rest));
        if code >= SUCCESS {
            code = (api.tag_resource)(r.fg, raw, id, &tag(RES_MOTION_VECTOR, &input.vectors, input.vectors_size, rest));
        }
        if code >= SUCCESS {
            code = (api.tag_resource)(r.fg, raw, id, &tag(RES_HUDLESS_COLOR, hudless, size, hudless_state));
        }
        if code >= SUCCESS {
            code = (api.tag_constants)(r.fg, id, &constants);
        }
        code
    };
    if code < SUCCESS {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(code, "XeSS frame generation: a frame could not be tagged; presented as it is (said once)");
        }
        set_enabled(api, r, false);
        // (The list may read one of them all the same.)
        return Some(input);
    }
    r.tagged = true;
    set_enabled(api, r, true);
    Some(input)
}

/// Says a call that did not plainly succeed: an error (below 0) or a warning (above).
fn said(call: &str, code: i32) {
    if code != SUCCESS {
        tracing::warn!(call, code, "XeSS frame generation: a call returned {}", if code < SUCCESS { "an error" } else { "a warning" });
    }
}

/// XeLL's wait before the frame of `r.id`, once per id: the first XeLL call with a new id while latency reduction is on.
fn sleep(api: &Api, r: &mut Running) {
    if r.slept != Some(r.id) {
        let started = std::time::Instant::now();
        // SAFETY: a live XeLL context.
        unsafe { (api.xell_sleep)(r.xell, r.id) };
        let ms = started.elapsed().as_secs_f32() * 1000.0;
        r.meter.sleep_ms += f64::from(ms);
        r.meter.sleep_longest_ms = r.meter.sleep_longest_ms.max(ms);
        r.slept = Some(r.id);
    }
}

fn set_enabled(api: &Api, r: &mut Running, on: bool) {
    if r.enabled != on {
        // SAFETY: a live context.
        let code = unsafe { (api.set_enabled)(r.fg, u32::from(on)) };
        said("xefgSwapChainSetEnabled", code);
        // Refused: the state stands as it was, and is asked again with the next frame.
        if code < SUCCESS {
            return;
        }
        r.enabled = on;
        if !on {
            r.meter.pauses += 1;
            SHOWN_EACH.store(0, Relaxed);
        }
    }
}

/// Right before the present call: the frame's id handed to the swap chain.
pub(crate) fn before_present() {
    let running = held();
    // Not running: nothing to load (the loader's "not loaded" line is for a run that asked).
    let Some(r) = running.as_ref() else { return };
    let Some(api) = api() else { return };
    // SAFETY: live contexts.
    unsafe {
        (api.xell_marker)(r.xell, r.id, XELL_RENDERSUBMIT_END);
        let code = (api.set_present_id)(r.fg, r.id);
        if code < SUCCESS {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                said("xefgSwapChainSetPresentId", code);
            }
        }
        (api.xell_marker)(r.xell, r.id, XELL_PRESENT_START);
    }
}

/// Right after the present call: what the present showed.
pub(crate) fn after_present() {
    let mut running = held();
    let Some(r) = running.as_mut() else { return };
    let Some(api) = api() else { return };
    let mut status = PresentStatus::default();
    // SAFETY: live contexts and room for the answer.
    let code = unsafe {
        (api.xell_marker)(r.xell, r.id, XELL_PRESENT_END);
        (api.last_status)(r.fg, &mut status)
    };
    // The id 0 is skipped when the count wraps.
    r.id = r.id.wrapping_add(1).max(1);
    r.meter.presented(status.frames_presented);
    // The next frame starts here on the presenting thread: XeLL's wait for it.
    sleep(api, r);
    if r.enabled && status.frame_gen_result < 0 {
        tracing::warn!(result = status.frame_gen_result, "XeSS frame generation: generating failed; paused for this frame");
        set_enabled(api, r, false);
        return;
    }
    if status.frames_presented > 1 {
        if GENERATED.fetch_add(u64::from(status.frames_presented - 1), Relaxed) == 0 {
            tracing::info!(shown = status.frames_presented, "XeSS frame generation: generating");
        }
        SHOWN_EACH.store(status.frames_presented, Relaxed);
    } else if code < SUCCESS || r.enabled {
        // The panel names a multiplier only while the last present showed one.
        SHOWN_EACH.store(0, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Handles made and let go by the calls below, in order.
    static DONE: Mutex<Vec<(&str, usize)>> = Mutex::new(Vec::new());
    /// The call that fails.
    static FAILS: AtomicU32 = AtomicU32::new(0);

    fn does(what: &'static str, handle: Handle) -> i32 {
        DONE.lock().unwrap().push((what, handle as usize));
        SUCCESS
    }

    fn api() -> Api {
        unsafe extern "C" fn create(_: *mut c_void, out: *mut Handle) -> i32 {
            if FAILS.load(Relaxed) == 1 {
                return -1;
            }
            // SAFETY: the caller's place for the handle.
            unsafe { *out = 0xF6 as Handle };
            SUCCESS
        }
        unsafe extern "C" fn xell_create(_: *mut c_void, out: *mut Handle) -> i32 {
            // SAFETY: as above.
            unsafe { *out = 0xE1 as Handle };
            SUCCESS
        }
        unsafe extern "C" fn init(_: Handle, _: HWND, _: *const DXGI_SWAP_CHAIN_DESC1, _: *const c_void, _: *mut c_void, _: *mut c_void, _: *const InitParams) -> i32 {
            if FAILS.load(Relaxed) == 2 { -2 } else { SUCCESS }
        }
        unsafe extern "C" fn chain(_: Handle, _: *const GUID, _: *mut *mut c_void) -> i32 {
            // (3: a success with none given.)
            if FAILS.load(Relaxed) == 3 { SUCCESS } else { -3 }
        }
        unsafe extern "C" fn logging(_: Handle, _: u32, _: LogFn, _: *mut c_void) -> i32 {
            SUCCESS
        }
        unsafe extern "C" fn two(_: Handle, _: Handle) -> i32 {
            SUCCESS
        }
        unsafe extern "C" fn number(_: Handle, _: u32) -> i32 {
            SUCCESS
        }
        unsafe extern "C" fn properties(_: Handle, _: *mut Properties) -> i32 {
            SUCCESS
        }
        unsafe extern "C" fn resource(_: Handle, _: *mut c_void, _: u32, _: *const ResourceData) -> i32 {
            SUCCESS
        }
        unsafe extern "C" fn constants(_: Handle, _: u32, _: *const FrameConstants) -> i32 {
            SUCCESS
        }
        unsafe extern "C" fn status(_: Handle, _: *mut PresentStatus) -> i32 {
            SUCCESS
        }
        unsafe extern "C" fn mode(_: Handle, _: *const SleepParams) -> i32 {
            SUCCESS
        }
        unsafe extern "C" fn marker(_: Handle, _: u32, _: u32) -> i32 {
            SUCCESS
        }
        unsafe extern "C" fn destroy(fg: Handle) -> i32 {
            does("fg", fg)
        }
        unsafe extern "C" fn xell_destroy(xell: Handle) -> i32 {
            does("xell", xell)
        }
        Api {
            create,
            set_logging: logging,
            set_latency: two,
            init_from_desc: init,
            swap_chain_ptr: chain,
            properties,
            set_interpolated: number,
            set_enabled: number,
            tag_resource: resource,
            tag_constants: constants,
            set_present_id: number,
            last_status: status,
            xell_create,
            xell_sleep_mode: mode,
            xell_sleep: number,
            xell_marker: marker,
            destroy: Some(destroy),
            xell_destroy: Some(xell_destroy),
        }
    }

    /// Whatever call fails, nothing of Intel's is left that could hold the window.
    #[test]
    fn a_swap_chain_made_half_way_is_let_go() {
        let api = api();
        let null = null_mut();
        for (fails, gone) in [
            (1, vec![("xell", 0xE1)]),
            (2, vec![("fg", 0xF6), ("xell", 0xE1)]),
            (3, vec![("fg", 0xF6), ("xell", 0xE1)]),
            (4, vec![("fg", 0xF6), ("xell", 0xE1)]),
        ] {
            FAILS.store(fails, Relaxed);
            assert!(make(&api, null, null, null, HWND(null), &DXGI_SWAP_CHAIN_DESC1::default()).is_none());
            assert_eq!(std::mem::take(&mut *DONE.lock().unwrap()), gone, "call {fails}");
            assert!(!presents());
        }
    }

    /// The frame's copies come back to the present, which holds them until its list has run, wherever the list may
    /// read them: also where a later call failed. On the system's software device.
    #[test]
    fn what_the_list_reads_comes_back() {
        let _one = crate::softdevice::one();
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
        // SAFETY: plain creations.
        let (device, list) = unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
            let adapter: IDXGIAdapter = factory.EnumWarpAdapter().expect("the software adapter");
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).expect("a device");
            let device = device.expect("a device");
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).expect("a list");
            (device, list)
        };
        let texture = || {
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: 64,
                Height: 64,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: a plain creation.
            unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut made) }
                .expect("a texture");
            made.unwrap()
        };
        unsafe extern "C" fn refused(_: Handle, _: u32, _: *const FrameConstants) -> i32 {
            -1
        }
        let frame = |api: &Api, inverted: bool| {
            let (depth, vectors) = (texture(), texture());
            let raw = [depth.as_raw(), vectors.as_raw()];
            let input = XefgInputs {
                depth,
                vectors,
                render: [64, 64],
                vectors_size: [64, 64],
                vectors_scale: [1.0; 2],
                jitter: [0.0; 2],
                reset: false,
                depth_inverted: inverted,
                vectors_jittered: false,
                vectors_at_output: false,
                camera: None,
            };
            let mut r = Running {
                fg: null_mut(),
                xell: null_mut(),
                id: 1,
                flags: INIT_INVERTED_DEPTH,
                enabled: false,
                tagged: false,
                slept: None,
                meter: Meter::new(),
            };
            let back = tag_with(api, &mut r, &list, input, &texture(), D3D12_RESOURCE_STATE_COPY_SOURCE, [64, 64]);
            (back.map(|i| [i.depth.as_raw(), i.vectors.as_raw()] == raw), r.tagged)
        };
        let whole = api();
        let mut fails = api();
        fails.tag_constants = refused;
        assert_eq!(frame(&whole, true), (Some(true), true));
        assert_eq!(frame(&fails, true), (Some(true), false));
        // Of another kind than the swap chain was made for: nothing is tagged.
        assert_eq!(frame(&whole, false), (None, false));
    }
}
