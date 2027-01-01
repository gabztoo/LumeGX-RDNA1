//! AMD's FSR frame generation on the Vulkan layer: version 3.1.4, out of the library that has AMD's upscaler of that
//! version too (`amd_fidelityfx_vk.dll`), whichever upscaler runs. Driven by hand as with D3D12 (the module above): the
//! configuration, the preparation and the generation go one behind the other into the command buffer of the layer's
//! present, and the layer shows the pictures itself. No swap chain of AMD's and no queue for it.
//!
//! This version takes the preparation in its first form, and asks for the camera in a block of its own behind it
//! (`ffx_framegeneration.h` of SDK 1.1.4).

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::{Configure, CreateDesc, DEPTH_INVERTED, Generate, MOTION_VECTORS_AT_OUTPUT, MOTION_VECTORS_JITTERED, MemoryQuery, MemoryUsage, NO_SWAP_CHAIN, TRANSFER_SRGB};
use crate::ffx::{self, Header, OK, Resource};

/// The library, in the folder [`prepare`] is given.
pub const LIBRARY: &str = "amd_fidelityfx_vk.dll";

/// What the title told its upscaler of a frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Told {
    pub render: [u32; 2],
    pub vectors_scale: [f32; 2],
    pub jitter: [f32; 2],
    pub planes: [f32; 2],
    pub fov: f32,
    pub frame_ms: f32,
    pub reset: bool,
    pub depth_inverted: bool,
    pub vectors_jittered: bool,
    pub vectors_at_output: bool,
    /// Right, up, forward and position of the title's camera; none: what was read is not the camera of this dispatch.
    pub axes: Option<[[f32; 3]; 4]>,
}

impl Told {
    fn flags(&self) -> u32 {
        [(self.depth_inverted, DEPTH_INVERTED), (self.vectors_jittered, MOTION_VECTORS_JITTERED), (self.vectors_at_output, MOTION_VECTORS_AT_OUTPUT)]
            .into_iter()
            .filter(|f| f.0)
            .fold(0, |all, f| all | f.1)
    }
}

/// `ffxDispatchDescFrameGenerationPrepare`.
#[repr(C)]
struct Prepare {
    header: Header,
    frame: u64,
    flags: u32,
    commands: *mut c_void,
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
}

/// `ffxDispatchDescFrameGenerationPrepareCameraInfo`.
#[repr(C)]
struct CameraInfo {
    header: Header,
    position: [f32; 3],
    up: [f32; 3],
    right: [f32; 3],
    forward: [f32; 3],
}

const _: () = {
    assert!(size_of::<Prepare>() == 184);
    assert!(std::mem::offset_of!(Prepare, depth) == 88);
    assert!(size_of::<CameraInfo>() == 64);
};

/// The library's calls: create, destroy, configure, query, dispatch.
struct Library {
    calls: [usize; 5],
    module: usize,
}

static LOADED: OnceLock<Result<Library, String>> = OnceLock::new();

/// Loads the library from `folder`. Ok: the line to print; Err: why there is none. Once [`ffx::on_vulkan`] was called.
pub fn prepare(folder: &str) -> Result<String, String> {
    let path = format!(r"{}\{LIBRARY}", folder.trim_end_matches(['\\', '/']));
    match LOADED.get_or_init(|| load(&path)) {
        Ok(_) => Ok(format!("AMD FSR frame generation for Vulkan, {path}")),
        Err(why) => Err(why.clone()),
    }
}

fn load(path: &str) -> Result<Library, String> {
    use windows_sys::Win32::System::LibraryLoader::{LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
    if ffx::vulkan().is_none() {
        return Err("the run is not on the Vulkan layer".to_owned());
    }
    let wide = ffx::wide(path);
    // SAFETY: a terminated path.
    let module = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) } as usize;
    if module == 0 {
        return Err(format!("no FidelityFX library that loads at {path}"));
    }
    let [create, destroy, configure, query, dispatch] = [c"ffxCreateContext", c"ffxDestroyContext", c"ffxConfigure", c"ffxQuery", c"ffxDispatch"];
    Ok(Library {
        calls: [ffx::export(module, create)?, ffx::export(module, destroy)?, ffx::export(module, configure)?, ffx::export(module, query)?, ffx::export(module, dispatch)?],
        module,
    })
}

fn library() -> Result<&'static Library, String> {
    LOADED.get().ok_or("AMD's library was not loaded")?.as_ref().map_err(Clone::clone)
}

/// Pictures made between two frames so far; the version that made the last one, and when.
static MADE: AtomicU64 = AtomicU64::new(0);
static RUNNING: Mutex<Option<(String, Instant)>> = Mutex::new(None);

pub(crate) fn made() -> u64 {
    MADE.load(Relaxed)
}

/// The version that makes pictures now; none for a second without one.
pub(crate) fn running() -> Option<String> {
    let running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    running.as_ref().filter(|(_, last)| last.elapsed() < Duration::from_secs(1)).map(|(version, _)| version.clone())
}

/// A context for pictures of one size and format. Used by one thread at a time; let go once the card is done with what it
/// recorded.
pub struct Generator {
    handle: ffx::Context,
    /// The number of the next frame: each is one more than the last, or the generation starts anew.
    next: u64,
    display: [u32; 2],
    format: u32,
    max_render: [u32; 2],
    flags: u32,
    pub version: String,
    /// Card memory it holds, in bytes; 0: it did not say.
    pub memory: u64,
}

// SAFETY: the runtime's handle, which any one thread may use at a time.
unsafe impl Send for Generator {}

impl Generator {
    /// `picture`: the title's picture, as the generation will be given it.
    pub fn make(picture: &Resource, told: &Told) -> Result<Generator, String> {
        let library = library()?;
        let mut backend = ffx::backend().ok_or("no Vulkan device")?;
        let (display, format, flags) = ([picture.description.width, picture.description.height], picture.description.format, told.flags());
        // (A render size that changes while the title runs stays within the picture's.)
        let max_render = [0, 1].map(|i| told.render[i].max(1).min(display[i]));
        let mut desc = CreateDesc { header: Header { kind: ffx::CREATE_FRAMEGENERATION, next: backend.header() }, flags, display, max_render, format };
        let mut handle: ffx::Context = std::ptr::null_mut();
        // SAFETY: the library's export; a chain of descriptions that live until the call returns.
        let result = unsafe { ffx::create_in(std::mem::transmute::<usize, ffx::Call>(library.calls[0]), library.module, (&raw mut handle).cast(), (&raw mut desc).cast()) };
        if result != OK || handle.is_null() {
            return Err(format!("the context could not be made (FidelityFX {result})"));
        }
        let mut made = Generator { handle, next: 0, display, format, max_render, flags, version: "?".to_owned(), memory: 0 };
        let mut version = ffx::ProviderVersion { header: Header::new(ffx::QUERY_GET_PROVIDER_VERSION), id: 0, name: std::ptr::null() };
        if made.call(3, "ffxQuery", (&raw mut version).cast()) == OK && !version.name.is_null() {
            // SAFETY: a terminated string the library keeps.
            made.version = unsafe { std::ffi::CStr::from_ptr(version.name.cast()) }.to_string_lossy().into_owned();
        }
        let mut usage = MemoryUsage::default();
        let mut query = MemoryQuery { header: Header::new(ffx::QUERY_FRAMEGENERATION_GPU_MEMORY_USAGE), usage: &mut usage };
        if made.call(3, "ffxQuery", (&raw mut query).cast()) == OK {
            made.memory = usage.total;
        }
        Ok(made)
    }

    /// The library's call `i` on this context.
    fn call(&mut self, i: usize, name: &str, description: *mut c_void) -> u32 {
        let Ok(library) = library() else { return ffx::ERROR };
        // SAFETY: the library's export on a context it made; the callers' descriptions live through the call.
        unsafe { ffx::caught(name, std::mem::transmute::<usize, ffx::Call>(library.calls[i]), (&raw mut self.handle).cast(), description, std::ptr::null()) }
    }

    /// Whether it is for this picture and these inputs.
    pub fn takes(&self, picture: &Resource, told: &Told) -> bool {
        self.display == [picture.description.width, picture.description.height]
            && self.format == picture.description.format
            && self.flags == told.flags()
            && (0..2).all(|i| told.render[i] <= self.max_render[i])
    }

    /// Records into `commands` the picture halfway from the last frame's to `picture`, into `output`; with `reset` there was
    /// none before, and `output` is this frame's. An error: what was recorded makes no picture.
    ///
    /// # Safety
    /// `commands` is a recording command buffer outside a pass; the textures are live until the card is done with it, in
    /// the layouts their states say, and everything before is visible to compute programs.
    pub unsafe fn generate(&mut self, commands: *mut c_void, told: &Told, [depth, vectors, picture, output]: [Resource; 4], reset: bool) -> Result<(), String> {
        let [right, up, forward, position] = told.axes.ok_or("the frame came without its camera")?;
        let frame = self.next;
        self.next += 1;
        let reset = reset || frame == 0;
        let rect = [0, 0, self.display[0] as i32, self.display[1] as i32];
        let mut configure = Configure {
            header: Header::new(ffx::CONFIGURE_FRAMEGENERATION),
            swap_chain: std::ptr::null_mut(),
            present_callback: std::ptr::null(),
            present_callback_context: std::ptr::null_mut(),
            generation_callback: std::ptr::null(),
            generation_callback_context: std::ptr::null_mut(),
            enabled: true,
            allow_async: false,
            hudless: Resource::NONE,
            flags: NO_SWAP_CHAIN,
            only_generated: false,
            rect,
            frame,
        };
        let mut camera = CameraInfo { header: Header::new(ffx::DISPATCH_FRAMEGENERATION_PREPARE_CAMERAINFO), position, up, right, forward };
        let mut prepare = Prepare {
            header: Header { kind: ffx::DISPATCH_FRAMEGENERATION_PREPARE, next: &mut camera.header },
            frame,
            flags: NO_SWAP_CHAIN,
            commands,
            render: told.render,
            jitter: told.jitter,
            vectors_scale: told.vectors_scale.map(|v| if v == 0.0 { 1.0 } else { v }),
            frame_ms: told.frame_ms,
            reset,
            near: told.planes[0],
            far: told.planes[1],
            fov: told.fov,
            meters: 0.0,
            depth,
            vectors,
        };
        let mut generate = Generate {
            header: Header::new(ffx::DISPATCH_FRAMEGENERATION),
            list: commands,
            picture,
            outputs: [output, Resource::NONE, Resource::NONE, Resource::NONE],
            count: 1,
            reset,
            transfer: TRANSFER_SRGB,
            luminance: [0.0; 2],
            rect,
            frame,
        };
        let steps: [(usize, &str, *mut c_void); 3] =
            [(2, "ffxConfigure", (&raw mut configure).cast()), (4, "ffxDispatch", (&raw mut prepare).cast()), (4, "ffxDispatch", (&raw mut generate).cast())];
        for ((call, name, description), what) in steps.into_iter().zip(["configuring", "the preparation", "the generation"]) {
            let result = self.call(call, name, description);
            if result != OK {
                return Err(format!("{what} returned FidelityFX {result}"));
            }
        }
        if !reset {
            MADE.fetch_add(1, Relaxed);
            *RUNNING.lock().unwrap_or_else(|e| e.into_inner()) = Some((self.version.clone(), Instant::now()));
        }
        Ok(())
    }
}

impl Drop for Generator {
    fn drop(&mut self) {
        if ffx::faulted() {
            return;
        }
        let Ok(library) = library() else { return };
        // SAFETY: a context the library made, which the card is done with (the owner's word).
        let result = unsafe { ffx::caught("ffxDestroyContext", std::mem::transmute::<usize, ffx::Call>(library.calls[1]), (&raw mut self.handle).cast(), std::ptr::null_mut(), std::ptr::null()) };
        if result != OK {
            tracing::warn!(result, "FSR frame generation: the context could not be destroyed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told() -> Told {
        Told {
            render: [1536, 864],
            vectors_scale: [1536.0, 864.0],
            jitter: [0.0; 2],
            planes: [10_000.0, 0.1],
            fov: 0.8,
            frame_ms: 25.0,
            reset: false,
            depth_inverted: true,
            vectors_jittered: false,
            vectors_at_output: false,
            axes: None,
        }
    }

    fn picture(width: u32) -> Resource {
        let mut r = Resource::NONE;
        (r.description.width, r.description.height, r.description.format) = (width, 1440, 10);
        r
    }

    #[test]
    fn a_context_is_for_one_picture_and_render_sizes_up_to_its_own() {
        let g = std::mem::ManuallyDrop::new(Generator {
            handle: std::ptr::null_mut(),
            next: 0,
            display: [2560, 1440],
            format: 10,
            max_render: [1536, 864],
            flags: told().flags(),
            version: String::new(),
            memory: 0,
        });
        assert!(g.takes(&picture(2560), &told()));
        assert!(g.takes(&picture(2560), &Told { render: [1280, 720], ..told() }), "a smaller render size");
        assert!(!g.takes(&picture(2560), &Told { render: [1706, 960], ..told() }), "a greater one");
        assert!(!g.takes(&picture(1920), &told()), "another picture");
        assert!(!g.takes(&picture(2560), &Told { depth_inverted: false, ..told() }), "another depth");
    }

    #[test]
    fn the_title_s_words_become_amds_flags() {
        assert_eq!(told().flags(), 1 << 3);
        assert_eq!(Told { depth_inverted: false, vectors_jittered: true, vectors_at_output: true, ..told() }.flags(), 1 << 1 | 1 << 2);
    }
}
