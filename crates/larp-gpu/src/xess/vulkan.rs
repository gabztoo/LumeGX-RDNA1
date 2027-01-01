//! XeSS on the Vulkan layer: the same runtime by its functions for Vulkan (`xess_vk.h`), recording into the layer's command
//! buffers. It takes views, its inputs in the layout for sampling and its output in GENERAL, and needs mutable descriptor
//! types, 8-bit integers and integer dot products of the device, which the layer's has.

use std::ffi::{CStr, c_char, c_void};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use super::*;

/// `xess_vk_image_view_info`: the raw handles, `VkImageSubresourceRange` and `VkFormat`.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct View {
    pub view: u64,
    pub image: u64,
    /// Aspect, first mip, mips, first layer, layers.
    pub range: [u32; 5],
    pub format: i32,
    pub extent: [u32; 2],
}

/// The colour, the motion vectors, the depth and the output, as the runtime takes them.
pub type Views = [View; 4];

/// What XeSS needs of the Vulkan layer.
pub struct Layer {
    /// The instance, its card and the device.
    pub device: fn() -> Option<[usize; 3]>,
    /// Runs the call with the title list's command buffer and views of the title textures named, the colour `healed` of
    /// texels that are no numbers; or says why nothing was recorded.
    pub record: fn(title_list: usize, textures: &[usize; 4], healed: bool, call: &mut dyn FnMut(*mut c_void, &Views)) -> Result<(), &'static str>,
    /// Runs the closure once the card is done with what was recorded so far.
    pub later: fn(Box<dyn FnOnce() + Send>),
    /// Runs the closure while the layer hands nothing to the card's first queue.
    pub alone: fn(&mut dyn FnMut()),
}

static LAYER: OnceLock<Layer> = OnceLock::new();

/// The run is on the Vulkan layer, and XeSS is to answer there. Before [`super::prepare`], behind [`crate::ffx::on_vulkan`].
pub fn on(layer: Layer) {
    let _ = LAYER.set(layer);
}

pub(crate) fn layer() -> Option<&'static Layer> {
    LAYER.get()
}

pub(super) fn alone(mut f: impl FnMut() -> i32) -> i32 {
    let Some(layer) = layer() else { return f() };
    let mut result = DEVICE_ERROR;
    (layer.alone)(&mut || result = f());
    result
}

const DEVICE_ERROR: i32 = -6;

/// `xess_vk_execute_params_t`.
#[repr(C)]
struct Execution {
    color: View,
    velocity: View,
    depth: View,
    exposure_scale: View,
    responsive_mask: View,
    output: View,
    jitter: [f32; 2],
    exposure: f32,
    reset_history: u32,
    input: [u32; 2],
    /// Of the colour, the motion vectors, the depth, the mask, one in reserve, and the output.
    bases: [[u32; 2]; 6],
}

const _: () = {
    assert!(std::mem::size_of::<View>() == 48);
    assert!(std::mem::offset_of!(Execution, jitter) == 288);
    assert!(std::mem::offset_of!(Execution, bases) == 312);
    assert!(std::mem::size_of::<Execution>() == 360);
};

type Extensions = unsafe extern "C" fn(instance: usize, card: usize, count: *mut u32, names: *mut *const *const c_char) -> i32;

/// The one extension of the device that XeSS 2 and 3 ask for; the layer's device has it on every card it runs on.
const ASKED: &CStr = c"VK_EXT_mutable_descriptor_type";

/// Loads the runtime for the layer's device. Ok: the line to print.
pub(super) fn load() -> Result<String, String> {
    use windows_sys::Win32::System::LibraryLoader::{LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
    let layer = layer().ok_or("XeSS is not switched on for the Vulkan layer (LGX_XESS)")?;
    let [instance, card, _] = (layer.device)().ok_or("no Vulkan device yet")?;
    let path = library_path()?;
    let w = wide(&path);
    // SAFETY: a terminated path.
    let module = unsafe { LoadLibraryExW(w.as_ptr(), std::ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) } as usize;
    if module == 0 {
        return Err(format!("{LIBRARY} at {path} did not load"));
    }
    // SAFETY: the library's exports, of these signatures (`xess.h`, `xess_vk.h`).
    let (api, version, extensions) = unsafe {
        (
            Api {
                create: export(module, c"xessVKCreateContext")?,
                build: std::mem::transmute::<usize, BuildPipelines>(export(module, c"xessVKBuildPipelines")?),
                init: std::mem::transmute::<usize, Init>(export(module, c"xessVKInit")?),
                execute: std::mem::transmute::<usize, super::Execute>(export(module, c"xessVKExecute")?),
                destroy: std::mem::transmute::<usize, DestroyContext>(export(module, c"xessDestroyContext")?),
                velocity_scale: std::mem::transmute::<usize, SetPair>(export(module, c"xessSetVelocityScale")?),
                exposure_multiplier: std::mem::transmute::<usize, SetOne>(export(module, c"xessSetExposureMultiplier")?),
                logging: std::mem::transmute::<usize, SetLogging>(export(module, c"xessSetLoggingCallback")?),
            },
            std::mem::transmute::<usize, GetVersion>(export(module, c"xessGetVersion")?),
            std::mem::transmute::<usize, Extensions>(export(module, c"xessVKGetRequiredDeviceExtensions")?),
        )
    };
    let mut v = Version::default();
    // SAFETY: the export; it writes the version.
    let version = if unsafe { version(&mut v) } == SUCCESS { format!("{}.{}.{}", v.major, v.minor, v.patch) } else { "?".to_owned() };
    let (mut count, mut names) = (0, std::ptr::null());
    // SAFETY: the layer's live instance and card, and two places to write to.
    let result = unsafe { extensions(instance, card, &mut count, &mut names) };
    if result < SUCCESS {
        return Err(format!("XeSS {version} at {path} does not take this card ({})", result_name(result)));
    }
    // SAFETY: as many terminated names as the library says, its own.
    let asked = (0..if names.is_null() { 0 } else { count as usize }).map(|i| unsafe { CStr::from_ptr(*names.add(i)) });
    if let Some(other) = asked.into_iter().find(|&name| name != ASKED) {
        return Err(format!("XeSS {version} at {path} asks for {}, which the layer's device is made without", other.to_string_lossy()));
    }
    // A context made and dropped: the runtime says here whether the card takes XeSS.
    let probe = std::mem::ManuallyDrop::new(new_runtime(&api).map_err(|why| format!("XeSS {version} at {path}: {why}"))?);
    // SAFETY: the context just made, which nothing else has.
    unsafe { (api.destroy)(probe.handle) };
    let _ = API.set(api);
    let _ = VERSION.set(version.clone());
    Ok(format!("XeSS {version} for Vulkan at {path}"))
}

/// As [`super::dispatch`], into the title list's command buffer. Ok: recorded.
pub(crate) fn dispatch(ctx: &Context, layer: &Layer, title_list: usize, d: &Dispatch) -> Result<(), ()> {
    let (Some(api), Some(runtime)) = (API.get(), ctx.runtime.as_ref()) else {
        SKIPPED.fetch_add(1, Relaxed);
        return Err(());
    };
    if !fits(ctx, d) {
        return Err(());
    }
    let mut s = runtime.state.lock().unwrap_or_else(|e| e.into_inner());
    // (The title asks for exposure found by itself, and hands no texture of it.)
    initialised(api, runtime, &mut s, ctx, false)?;
    scaled(api, runtime, &mut s, d)?;
    let jitter = if negate_jitter() { [-d.jitter[0], -d.jitter[1]] } else { d.jitter };
    let reset_history = u32::from(d.reset || !s.evaluated);
    let named = [d.color, d.vectors, d.depth, d.output].map(|t| t as usize);
    let mut result = None;
    let recorded = (layer.record)(title_list, &named, sanitize_enabled(), &mut |commands, &[color, velocity, depth, output]| {
        if [color, velocity, depth].iter().any(|v| v.extent[0] < d.render[0] || v.extent[1] < d.render[1]) || output.extent != ctx.output {
            return;
        }
        let params = Execution {
            color,
            velocity,
            depth,
            exposure_scale: View::default(),
            responsive_mask: View::default(),
            output,
            jitter,
            exposure: 1.0,
            reset_history,
            input: d.render,
            bases: [[0; 2]; 6],
        };
        // SAFETY: an initialised context, a recording command buffer outside a pass, and views that live until the card is
        // done with it, in the layouts the runtime asks.
        result = Some(unsafe { guarded("executing", api.execute as usize, [runtime.handle as _, commands, (&raw const params).cast(), std::ptr::null()]) });
    });
    match (recorded, result) {
        (Ok(()), Some(SUCCESS..)) => {
            s.evaluated = true;
            EVALUATED.fetch_add(1, Relaxed);
            Ok(())
        }
        (Ok(()), Some(failed)) => {
            once_failed("executing", failed);
            Err(())
        }
        (why, _) => {
            SKIPPED.fetch_add(1, Relaxed);
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::warn!(why = why.err().unwrap_or("its pictures have other sizes than it was told"), "XeSS: a dispatch recorded nothing, and the output keeps what it had (said once; counted)");
            }
            Err(())
        }
    }
}
