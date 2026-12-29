//! HelixSR's shaders made ahead, on a thread of ours.
//!
//! HelixSR compiles its shaders inside the first evaluation of a feature, for that feature's
//! sizes: 4 to 10 s and up to 27 s in players' logs, on the title's record thread, and the
//! title's watchdog ends the game after 30. Here a feature of the same sizes is made and
//! evaluated once, with textures of our own, on a list that is never sent to the card. The
//! driver keeps what it compiled (its shader cache), so the title's own feature finds it there,
//! as every later start of the game does.
//!
//! Begun in two places only: as the title makes its context for DLSS ([`context_made`]; its
//! first evaluation comes when a world is there, 40 s and more later), and when DLSS is picked in play
//! while another upscaler answers ([`picked`]), which goes on answering until this is done
//! ([`owed`]). Where the title comes first with DLSS answering already (another quality or size of
//! it) its frames go on with a picture of ours meanwhile ([`super::standin`], [`awaited`]). NVIDIA's own core compiles nothing of the kind and is left alone. Where HelixSR
//! is not what is asked for, nothing here runs or is allocated. `LARP_HELIXSR_AHEAD=0`: nothing
//! is made ahead, and the title's first frame with it compiles them.
//!
//! NGX's lock is held for the whole time. In play nothing else wants it then: the title's
//! dispatches go to the other upscaler, or are answered without the library until the shaders
//! are there: two calls into it at once are not known to be safe.
//!
//! In play it costs the card a feature and its textures beside all that is there. In another
//! project features that stood side by side after quick changes put a card of 8 GB 3 GB past its
//! budget, and the game stayed at 2 frames a second. So none is made before the features there were
//! are gone ([`alone`]), and this one goes before NGX's lock does: the title's own finds none
//! beside it. While another upscaler answers, nothing is made ahead on a card without the room for
//! both ([`fits`]): the change is taken first then ([`NO_ROOM`]), and as the title's own feature
//! waits for this one, the card has one of them at a time, as it would without all this.

use std::time::Duration;

use super::*;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// The sizes an evaluation was recorded for: render, output.
type Sizes = ([u32; 2], [u32; 2]);

/// The create flags the title gives its context, in every log.
const TITLE_FLAGS: u32 = FFX_HDR | FFX_DEPTH_INVERTED | FFX_AUTO_EXPOSURE;

/// Those evaluated in this run, here or by the title.
static SEEN: Mutex<Vec<Sizes>> = Mutex::new(Vec::new());

/// Those the card had no room for beside another upscaler: not waited for before the change.
static NO_ROOM: Mutex<Vec<Sizes>> = Mutex::new(Vec::new());

/// One is being made.
static UNDER_WAY: AtomicBool = AtomicBool::new(false);

/// How long the features there are may take to go, once nothing uses them.
const GONE_IN: Duration = Duration::from_secs(3);

/// The bytes of the card one made ahead takes at the most: a feature came to between 80 and 170 MB
/// at 1920x1080 and to 300 at larger outputs, here 90 bytes a pixel of the output (180, 320 and 710
/// MB at 1080p, 1440p and 4K), and its textures ([`evaluate_unsent`]).
fn takes(render: [u32; 2], output: [u32; 2]) -> u64 {
    let pixels = |size: [u32; 2]| u64::from(size[0]) * u64::from(size[1]);
    pixels(output) * (90 + 8) + pixels(render) * (8 + 4 + 4)
}

/// Whether a card with these `figures` (none: not known) has room for `bytes` more under the target.
/// With `lines` (`LARP_POOL_LINES`) loads stand close to the target, so what is taken for some seconds
/// may go down to `cardmem::BACK_ROOM` under the budget: about as much as fits today where they stop.
fn fits(figures: Option<crate::cardmem::Figures>, bytes: u64, lines: bool) -> bool {
    figures.is_none_or(|f| {
        let to = if lines { f.target().max(f.budget.saturating_sub(crate::cardmem::BACK_ROOM)) } else { f.target() };
        f.used.saturating_add(bytes) <= to
    })
}

/// Waits until no feature is `alive`, for [`GONE_IN`] at the most (`pause` is one look's wait):
/// `Some(true)` once there is none, `Some(false)` if some stay, `None` where the title came `first`.
fn alone(alive: impl Fn() -> u64, first: impl Fn() -> bool, pause: impl Fn(Duration)) -> Option<bool> {
    const LOOK: Duration = Duration::from_millis(20);
    for _ in 0..GONE_IN.as_millis() / LOOK.as_millis() {
        if first() {
            return None;
        }
        if alive() == 0 {
            return Some(true);
        }
        pause(LOOK);
    }
    Some(false)
}

/// The title's output size, as it last asked for a render size.
static OUTPUT: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

fn seen_list() -> std::sync::MutexGuard<'static, Vec<Sizes>> {
    SEEN.lock().unwrap_or_else(|e| e.into_inner())
}

fn no_room_list() -> std::sync::MutexGuard<'static, Vec<Sizes>> {
    NO_ROOM.lock().unwrap_or_else(|e| e.into_inner())
}

/// These sizes need nothing made ahead any more.
pub(super) fn seen(render: [u32; 2], output: [u32; 2]) {
    let mut list = seen_list();
    if !list.contains(&(render, output)) {
        list.push((render, output));
    }
}

/// The title asked for the render size of an output of `width` x `height`.
pub(super) fn output_is(width: i32, height: i32) {
    OUTPUT[0].store(width.max(0) as u32, Relaxed);
    OUTPUT[1].store(height.max(0) as u32, Relaxed);
}

/// The output size it last named; `None` before it did.
pub(super) fn output() -> Option<[u32; 2]> {
    let output = OUTPUT.each_ref().map(|side| side.load(Relaxed));
    (!output.contains(&0)).then_some(output)
}

/// The sizes a context for what is `asked` will have; `None` before the title named its output.
fn sizes_of(asked: u64, output: [u32; 2]) -> Option<Sizes> {
    if output.contains(&0) {
        return None;
    }
    let (w, h) = render_size_at(f32::from_bits(asked as u32), output[0] as i32, output[1] as i32);
    Some(([w as u32, h as u32], output))
}

fn asked_sizes(asked: u64) -> Option<Sizes> {
    sizes_of(asked, OUTPUT.each_ref().map(|side| side.load(Relaxed)))
}

fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool(&ON, "LARP_HELIXSR_AHEAD", "HelixSR's shaders made ahead")
}

/// `asked` is HelixSR and its shaders are still to be made (`false` where they cannot be: the
/// change is then taken at once, and they are compiled in the title's frame).
pub(super) fn owed(asked: u64) -> bool {
    helix_core() && on() && upscaler_of(asked) == DLSS && live() && asked_sizes(asked).is_some_and(still_owed)
}

/// Nobody evaluated these `sizes` yet, and the card may have room for them beside another upscaler.
fn still_owed(sizes: Sizes) -> bool {
    !seen_list().contains(&sizes) && !no_room_list().contains(&sizes)
}

/// At a frame's begin: `asked` waits for its shaders ([`owed`]), and the player has stopped
/// choosing. Begins them; the next frames ask again.
pub(super) fn picked(asked: u64) {
    if let Some((render, output)) = asked_sizes(asked) {
        begin(TITLE_FLAGS, render, output, true);
    }
}

/// The title's dispatch asks for these sizes, for which it has no feature: whether their shaders
/// are still being made, so that it is to go on without them. They are begun here where nobody
/// did (a change that came while others were being made). `false` once they are there, and where
/// they cannot be made ahead.
pub(super) fn awaited(flags: u32, render: [u32; 2], output: [u32; 2]) -> bool {
    if !helix_core() || !on() || seen_list().contains(&(render, output)) {
        return false;
    }
    begin(flags, render, output, false);
    !seen_list().contains(&(render, output))
}

/// The title made its context for DLSS.
pub(super) fn context_made(flags: u32, render: [u32; 2], output: [u32; 2]) {
    if helix_core() && on() && !seen_list().contains(&(render, output)) {
        begin(flags, render, output, false);
    }
}

/// `beside`: another upscaler answers meanwhile, and stays on the card.
fn begin(flags: u32, render: [u32; 2], output: [u32; 2], beside: bool) {
    let (Some(ngx), Some(host)) = (NGX.get(), crate::host::host()) else {
        return seen(render, output);
    };
    if UNDER_WAY.swap(true, Relaxed) {
        return;
    }
    /// However the thread ends, nothing waits for these sizes again; without room for them
    /// (the second), nothing before the change to them.
    struct Ends(Sizes, bool);
    impl Drop for Ends {
        fn drop(&mut self) {
            if self.1 {
                no_room_list().push(self.0);
            } else {
                seen(self.0.0, self.0.1);
            }
            UNDER_WAY.store(false, Relaxed);
        }
    }
    let ends = Ends((render, output), false);
    // (A thread refused drops the closure, and `ends` with it.)
    let _ = std::thread::Builder::new().name("larp-helixsr-ahead".into()).spawn(move || {
        let mut ends = ends;
        let started = std::time::Instant::now();
        let title_first = || seen_list().contains(&(render, output));
        let made = match alone(features_alive, title_first, std::thread::sleep) {
            None => Ok(false),
            Some(false) => Err("another feature is still there".to_owned()),
            // (Looked at now, with the earlier ones gone.)
            Some(true) if beside && !fits(crate::cardmem::figures(), takes(render, output), crate::pager::lines()) => {
                ends.1 = true;
                Err(format!("the card has no {} MB free for it", takes(render, output) >> 20))
            }
            Some(true) => evaluate_unsent(ngx, &host.device, flags, render, output),
        };
        let ms = started.elapsed().as_millis() as u64;
        let (render, output) = (format!("{}x{}", render[0], render[1]), format!("{}x{}", output[0], output[1]));
        match made {
            Ok(true) => tracing::info!(render, output, ms, "HelixSR: shaders made ahead, away from the title's threads"),
            Ok(false) => tracing::debug!(render, output, "HelixSR: the title came first; nothing made ahead"),
            Err(why) => tracing::warn!(render, output, ms, "HelixSR: shaders not made ahead: {why}"),
        }
    });
}

/// A texture of ours nothing is ever drawn into.
fn blank(device: &ID3D12Device, size: [u32; 2], format: DXGI_FORMAT, written: bool) -> Result<ID3D12Resource, String> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size[0]),
        Height: size[1],
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: if written { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
        ..Default::default()
    };
    let state = if written { D3D12_RESOURCE_STATE_UNORDERED_ACCESS } else { D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE };
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation; what is in it is never read (no list with it is run).
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_CREATE_NOT_ZEROED, &desc, state, None, &mut made) }
        .map_err(|e| format!("no texture for it ({:#x})", e.code().0))?;
    made.ok_or_else(|| "no texture for it".to_owned())
}

/// Makes a feature and evaluates it once on a list of its own that is never sent, then lets all
/// of it go. `false`: these sizes were evaluated by the title meanwhile.
fn evaluate_unsent(ngx: &Ngx, device: &ID3D12Device, flags: u32, render: [u32; 2], output: [u32; 2]) -> Result<bool, String> {
    let textures = [
        (c"Color", blank(device, render, DXGI_FORMAT_R16G16B16A16_FLOAT, false)?),
        (c"Depth", blank(device, render, DXGI_FORMAT_R32_FLOAT, false)?),
        (c"MotionVectors", blank(device, render, DXGI_FORMAT_R16G16_FLOAT, false)?),
        (c"Output", blank(device, output, DXGI_FORMAT_R16G16B16A16_FLOAT, true)?),
    ];
    // SAFETY: plain creations.
    let (allocator, list) = unsafe {
        let allocator: ID3D12CommandAllocator =
            device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).map_err(|e| format!("no allocator ({:#x})", e.code().0))?;
        let list: ID3D12GraphicsCommandList = device
            .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
            .map_err(|e| format!("no list ({:#x})", e.code().0))?;
        (allocator, list)
    };
    let held = lock();
    if seen_list().contains(&(render, output)) {
        return Ok(false);
    }
    let feature = make_feature(ngx, flags, list.as_raw(), render, output, true);
    let result = feature.as_ref().map(|feature| {
        let map = Map { params: feature.params as *mut Params, layout: ngx.layout };
        for (name, texture) in &textures {
            map.set_resource(name, texture.as_raw());
        }
        map.set_resource(c"ExposureTexture", std::ptr::null_mut());
        set_dispatch(&map, [0.0; 2], [1.0; 2], true, render, 1.0, 16.7);
        // SAFETY: an open list, a live feature and its map; the textures outlive both.
        unsafe { ngx.evaluate(list.as_raw(), feature.handle as *const c_void, map.params) }
    });
    // The list first: it names what the feature and the textures are. The feature before the lock:
    // the title's own is made once this one is gone.
    drop(list);
    drop(allocator);
    if let Some(feature) = feature {
        feature.let_go(&held);
    }
    drop(held);
    drop(textures);
    match result {
        Some(result) if succeeded(result) => Ok(true),
        Some(result) => Err(format!("its evaluation failed ({result:#x})")),
        None => Err("no feature".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn the_sizes_are_those_the_title_will_be_told() {
        let asked = |scale: f32| u64::from(scale.to_bits()) | u64::from(DLSS) << UPSCALER_SHIFT;
        assert_eq!(sizes_of(asked(1.0), [1920, 1080]), Some(([1920, 1072], [1920, 1080])));
        assert_eq!(sizes_of(asked(0.5), [3840, 2160]), Some(([1920, 1088], [3840, 2160])));
        assert_eq!(sizes_of(asked(0.5), [0, 0]), None, "before the title named its output");
    }

    /// Without HelixSR as the core nothing is owed, whatever is asked, and a context begins nothing.
    #[test]
    fn nothing_is_made_where_helixsr_is_not_the_core() {
        assert!(!helix_core());
        output_is(1920, 1080);
        for upscaler in [OWN, DLSS, FSR, XESS] {
            assert!(!owed(u64::from(1.0f32.to_bits()) | u64::from(upscaler) << UPSCALER_SHIFT));
        }
        context_made(TITLE_FLAGS, [1920, 1072], [1920, 1080]);
        assert!(!awaited(TITLE_FLAGS, [1920, 1072], [1920, 1080]), "the title's frame makes them itself");
        assert!(!UNDER_WAY.load(Relaxed));
        assert!(!seen_list().contains(&([1920, 1072], [1920, 1080])));
    }

    #[test]
    fn none_is_made_ahead_in_play_on_a_card_without_room() {
        const MB: u64 = 1 << 20;
        let card = |budget: u64, used: u64| {
            Some(crate::cardmem::Figures { budget: budget * MB, system: budget * MB, used: used * MB })
        };
        let at_1080p = takes([1920, 1072], [1920, 1080]);
        assert!((200 * MB..260 * MB).contains(&at_1080p));
        // An 8 GB card (its target 6,920 MB): with 420 MB under it, and with 120.
        assert!(fits(card(7382, 6500), at_1080p, false));
        assert!(!fits(card(7382, 6800), at_1080p, false));
        // 4K takes more than the first has.
        assert!(!fits(card(7382, 6500), takes([1920, 1088], [3840, 2160]), false));
        assert!(!fits(card(7382, 8000), at_1080p, false), "past the budget");
        assert!(fits(None, at_1080p, false), "no figures: as without the look");
        // Where loads stop, without the lines (678 MB free of 6,750) and with them (454): the same answer, and 224 MB stay free.
        for (used, lines) in [(6750 - 678, false), (6750 - 454, true)] {
            assert!(fits(card(6750, used), at_1080p, lines), "{lines}");
            assert!(!fits(card(6750, used), takes([1920, 1088], [2560, 1440]), lines), "{lines}");
        }
        assert!(!fits(card(6750, 6750 - 454), at_1080p, false) && !fits(card(6750, 6750 - 440), at_1080p, true));
    }

    /// Without room beside another upscaler the change does not wait, and the shaders are still
    /// to be made after it.
    #[test]
    fn sizes_there_was_no_room_for_are_made_after_the_change() {
        let sizes = ([1712, 960], [2560, 1440]);
        assert!(still_owed(sizes));
        no_room_list().push(sizes);
        assert!(!still_owed(sizes));
        assert!(!seen_list().contains(&sizes), "nobody evaluated them");
        no_room_list().retain(|s| *s != sizes);
        seen(sizes.0, sizes.1);
        assert!(!still_owed(sizes));
    }

    #[test]
    fn it_waits_for_the_features_there_were() {
        use std::cell::Cell;
        let waited = Cell::new(Duration::ZERO);
        // Gone after 100 ms.
        let goes = || u64::from(waited.get() < Duration::from_millis(100));
        let pause = |d: Duration| waited.set(waited.get() + d);
        assert_eq!(alone(|| 0, || false, pause), Some(true));
        assert_eq!(waited.get(), Duration::ZERO);
        assert_eq!(alone(goes, || false, pause), Some(true));
        assert_eq!(waited.get(), Duration::from_millis(100));
        // One that stays, and the title making its own meanwhile.
        waited.set(Duration::ZERO);
        assert_eq!(alone(|| 1, || false, pause), Some(false));
        assert_eq!(waited.get(), GONE_IN);
        assert_eq!(alone(|| 1, || true, pause), None);
    }

    static MADE: AtomicUsize = AtomicUsize::new(0);
    static EVALUATIONS: AtomicUsize = AtomicUsize::new(0);
    static LET_GO: AtomicUsize = AtomicUsize::new(0);
    static RESOURCES: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn set(_: *mut Params, _: *const u8, _: u64) -> u32 {
        1
    }
    unsafe extern "C" fn set_resource(_: *mut Params, name: *const u8, value: *mut c_void) {
        // SAFETY: a terminated name.
        let name = unsafe { std::ffi::CStr::from_ptr(name.cast()) };
        assert_eq!(value.is_null(), name == c"ExposureTexture", "{name:?}");
        RESOURCES.fetch_add(1, Relaxed);
    }
    unsafe extern "C" fn allocate(out: *mut *mut Params) -> u32 {
        let layout = LAYOUTS[0];
        let mut table = vec![set as *const () as usize; 17];
        table[layout.set_d3d12] = set_resource as *const () as usize;
        // SAFETY: the caller's pointer; both live for the program.
        unsafe { out.write(Box::leak(Box::new(Params { vtable: table.leak().as_ptr() }))) };
        1
    }
    unsafe extern "C" fn destroy(_: *mut Params) -> u32 {
        1
    }
    unsafe extern "C" fn create(list: *mut c_void, _: i32, _: *mut Params, handle: *mut *mut c_void) -> u32 {
        assert!(!list.is_null());
        assert!(LOCK.try_lock().is_err(), "NGX is called under its lock");
        MADE.fetch_add(1, Relaxed);
        // SAFETY: the caller's pointer.
        unsafe { handle.write(8 as *mut c_void) };
        1
    }
    unsafe extern "C" fn evaluate(list: *mut c_void, handle: *const c_void, _: *const Params, _: *const c_void) -> u32 {
        assert!(!list.is_null() && handle as usize == 8);
        assert!(LOCK.try_lock().is_err(), "NGX is called under its lock");
        EVALUATIONS.fetch_add(1, Relaxed);
        1
    }
    unsafe extern "C" fn release(_: *mut c_void) -> u32 {
        assert!(LOCK.try_lock().is_err(), "let go before another can be made");
        LET_GO.fetch_add(1, Relaxed);
        1
    }

    /// With a core of the test's on the software adapter: one feature, evaluated once with all its
    /// textures and let go; none where the title was first.
    #[test]
    fn a_feature_is_evaluated_once_and_let_go() {
        let _one = crate::softdevice::one();
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
        // SAFETY: plain creations on the software adapter.
        let device = unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
            let adapter: IDXGIAdapter = factory.EnumWarpAdapter().expect("the software adapter");
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device");
            device.expect("a device")
        };
        // (Set for `Feature`'s drop, which asks the core that made it.)
        let ngx = NGX.get_or_init(|| Ngx {
            capability: allocate,
            allocate,
            destroy,
            create,
            evaluate,
            release,
            layout: LAYOUTS[0],
            preset: PRESET_M,
            negate_jitter: false,
        });
        let (render, output) = ([320, 176], [640, 352]);
        assert_eq!(evaluate_unsent(ngx, &device, TITLE_FLAGS, render, output), Ok(true));
        let counts = || [&MADE, &EVALUATIONS, &LET_GO, &RESOURCES].map(|n| n.load(Relaxed));
        assert_eq!(counts(), [1, 1, 1, 5]);
        assert_eq!(features_alive(), 0);
        seen(render, output);
        assert_eq!(evaluate_unsent(ngx, &device, TITLE_FLAGS, render, output), Ok(false));
        assert_eq!(counts(), [1, 1, 1, 5]);
    }
}
