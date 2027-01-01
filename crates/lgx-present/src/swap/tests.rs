//! The presenter on a device of its own: `LGX_HARNESS_ADAPTER=warp` or `card` (skipped without). With
//! `LARP_D3D12_DEBUG=1` (and `LARP_D3D12_GBV=1`) the debug layer is on, its messages above INFO are printed as
//! `lgx debug layer: ...` and fail the test that caused them.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::core::PCSTR;

use super::*;

/// Tests that present run one at a time (the overlay's panels are process-wide).
static TURN: Mutex<()> = Mutex::new(());
static MESSAGES: AtomicU64 = AtomicU64::new(0);

unsafe extern "system" fn on_message(
    _category: D3D12_MESSAGE_CATEGORY,
    severity: D3D12_MESSAGE_SEVERITY,
    id: D3D12_MESSAGE_ID,
    text: PCSTR,
    _context: *mut c_void,
) {
    if severity.0 >= D3D12_MESSAGE_SEVERITY_INFO.0 {
        return;
    }
    MESSAGES.fetch_add(1, Ordering::Relaxed);
    // SAFETY: the debug layer passes a NUL-terminated string valid for the call.
    eprintln!("lgx debug layer: {severity:?} {id:?}: {}", unsafe { text.to_string() }.unwrap_or_default());
}

fn on(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| v.trim() == "1")
}

/// A device and its direct queue on the asked adapter, the debug layer on when asked.
fn device() -> Option<(ID3D12Device, ID3D12CommandQueue)> {
    let adapter = std::env::var("LGX_HARNESS_ADAPTER").unwrap_or_default().trim().to_ascii_lowercase();
    if adapter != "warp" && adapter != "card" {
        eprintln!("no adapter asked: skipped");
        return None;
    }
    // SAFETY: plain debug switches before device creation, factory and device creation, and queue creation.
    unsafe {
        if on("LARP_D3D12_DEBUG") {
            let mut debug: Option<ID3D12Debug> = None;
            D3D12GetDebugInterface(&mut debug).expect("debug layer (Graphics Tools)");
            let debug = debug.unwrap();
            debug.EnableDebugLayer();
            if on("LARP_D3D12_GBV")
                && let Ok(d1) = debug.cast::<ID3D12Debug1>()
            {
                d1.SetEnableGPUBasedValidation(true);
            }
        }
        let factory: IDXGIFactory6 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).ok()?;
        let adapter: IDXGIAdapter1 = if adapter == "warp" {
            factory.EnumWarpAdapter().ok()?
        } else {
            (0..)
                .map_while(|i| factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(i, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE).ok())
                .find(|a| a.GetDesc1().is_ok_and(|d| d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0))?
        };
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).ok()?;
        let device = device?;
        if on("LARP_D3D12_DEBUG") {
            let q = device.cast::<ID3D12InfoQueue1>().expect("debug layer message queue");
            let mut cookie = 0;
            q.RegisterMessageCallback(Some(on_message), D3D12_MESSAGE_CALLBACK_FLAG_NONE, std::ptr::null_mut(), &mut cookie)
                .expect("debug layer message callback");
            eprintln!("debug layer on");
        }
        let queue: ID3D12CommandQueue =
            device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).ok()?;
        Some((device, queue))
    }
}

/// A `width` x `height` RGBA8 texture holding `pixels`, left in COMMON (as a presented plane is).
fn plane(device: &ID3D12Device, queue: &ID3D12CommandQueue, width: u32, height: u32, pixels: &[[u8; 4]]) -> ID3D12Resource {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(width),
        Height: height,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    };
    // SAFETY: plain creation, an upload, a copy and a wait, all on live objects owned here.
    unsafe {
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let mut texture: Option<ID3D12Resource> = None;
        device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut texture).unwrap();
        let texture = texture.unwrap();
        let pitch = (width * 4).next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT);
        let upload_desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: u64::from(pitch * height),
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let up = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() };
        let mut upload: Option<ID3D12Resource> = None;
        device.CreateCommittedResource(&up, D3D12_HEAP_FLAG_NONE, &upload_desc, D3D12_RESOURCE_STATE_GENERIC_READ, None, &mut upload).unwrap();
        let upload = upload.unwrap();
        let mut p = std::ptr::null_mut();
        upload.Map(0, Some(&D3D12_RANGE::default()), Some(&mut p)).unwrap();
        for y in 0..height as usize {
            let row = &pixels[y * width as usize..(y + 1) * width as usize];
            std::ptr::copy_nonoverlapping(row.as_ptr().cast::<u8>(), p.cast::<u8>().add(y * pitch as usize), row.len() * 4);
        }
        upload.Unmap(0, None);
        let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
        let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).unwrap();
        let src = D3D12_TEXTURE_COPY_LOCATION {
            pResource: borrowed(&upload),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                        Width: width,
                        Height: height,
                        Depth: 1,
                        RowPitch: pitch,
                    },
                },
            },
        };
        list.CopyTextureRegion(&subresource(&texture), 0, 0, 0, &src, None);
        list.ResourceBarrier(&[transition(&texture, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON)]);
        list.Close().unwrap();
        queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        queue.Signal(&fence, 1).unwrap();
        assert!(Points { fence }.reached(1, STUCK));
        texture
    }
}

fn pattern(width: u32, height: u32) -> Vec<[u8; 4]> {
    (0..width * height).map(|i| [(i % width * 4) as u8, (i / width * 5) as u8, (i * 7 % 251) as u8, 255]).collect()
}

#[test]
fn swap_formats_keep_the_family() {
    assert_eq!(swap_format(DXGI_FORMAT_R8G8B8A8_UNORM_SRGB), Some(DXGI_FORMAT_R8G8B8A8_UNORM));
    assert_eq!(swap_format(DXGI_FORMAT_R10G10B10A2_UNORM), Some(DXGI_FORMAT_R10G10B10A2_UNORM));
    assert_eq!(swap_format(DXGI_FORMAT_R16G16B16A16_FLOAT), Some(DXGI_FORMAT_R16G16B16A16_FLOAT));
    assert_eq!(swap_format(DXGI_FORMAT_R11G11B10_FLOAT), None);
}

#[test]
fn a_known_image_reaches_the_back_buffer_bit_exact() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let Some((device, queue)) = device() else { return };
    let before = MESSAGES.load(Ordering::Relaxed);
    let (w, h) = (64, 48);
    let pixels = pattern(w, h);
    let texture = plane(&device, &queue, w, h, &pixels);
    let mut presenter = Presenter::new(&device, &queue, Options::default()).unwrap();
    let source = Source { resource: &texture, state: D3D12_RESOURCE_STATE_COMMON, rect: None };
    presenter.read_next();
    let point = presenter.present(&source).unwrap();
    assert!(presenter.points().reached(point, STUCK));
    let read = presenter.take_read().unwrap().expect("read asked");
    assert_eq!((read.width, read.height, read.format), (w, h, DXGI_FORMAT_R8G8B8A8_UNORM));
    let expect: Vec<u8> = pixels.iter().flatten().copied().collect();
    assert_eq!(read.bytes, expect, "the back buffer is the plane, bit for bit");
    // A part of the plane (its rect), and the swap chain made again at that size.
    presenter.read_next();
    presenter.present(&Source { rect: Some([8, 4, 40, 36]), ..source }).unwrap();
    let part = presenter.take_read().unwrap().unwrap();
    assert_eq!((part.width, part.height), (32, 32));
    for y in 0..32usize {
        let want: Vec<u8> = pixels[(y + 4) * w as usize + 8..][..32].iter().flatten().copied().collect();
        assert_eq!(&part.bytes[y * 128..(y + 1) * 128], &want[..], "row {y}");
    }
    // The overlay's middle panel over the frame: its pixels there, the plane's elsewhere.
    let painter: overlay::Painter = Arc::new(|_, _| Some((8, 6, vec![[250, 10, 20, 255]; 48])));
    overlay::show_painted(painter);
    presenter.read_next();
    presenter.present(&source).unwrap();
    overlay::hide();
    let over = presenter.take_read().unwrap().unwrap();
    let at = |x: usize, y: usize| &over.bytes[y * over.row + 4 * x..][..4];
    assert_eq!(at(28, 21), [250, 10, 20, 255]);
    assert_eq!(at(35, 26), [250, 10, 20, 255]);
    assert_eq!(at(27, 21), &pixels[21 * 64 + 27][..]);
    assert_eq!(at(0, 0), &pixels[0][..]);
    let hwnd = presenter.hwnd().expect("window opened");
    drop(presenter);
    // SAFETY: a plain query; the handle may be stale.
    assert!(!unsafe { IsWindow(Some(HWND(hwnd))) }.as_bool(), "window closed with the presenter");
    assert_eq!(MESSAGES.load(Ordering::Relaxed), before, "debug layer messages");
}

/// Commit and handles of this process.
fn counts() -> (u64, u32) {
    use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};
    let mut pmc: PROCESS_MEMORY_COUNTERS_EX = unsafe { std::mem::zeroed() };
    let mut handles = 0u32;
    // SAFETY: plain queries of our own process into locals.
    unsafe {
        GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut pmc).cast(), size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32);
        GetProcessHandleCount(GetCurrentProcess(), &mut handles);
    }
    (pmc.PrivateUsage as u64, handles)
}

#[test]
fn a_present_loop_of_300_frames_leaks_nothing() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let Some((device, queue)) = device() else { return };
    let before_messages = MESSAGES.load(Ordering::Relaxed);
    let (w, h) = (320, 180);
    let texture = plane(&device, &queue, w, h, &pattern(w, h));
    let mut presenter = Presenter::new(&device, &queue, Options { no_vsync: true, ..Options::default() }).unwrap();
    let source = Source { resource: &texture, state: D3D12_RESOURCE_STATE_COMMON, rect: None };
    for _ in 0..30 {
        presenter.present(&source).unwrap();
    }
    assert!(presenter.idle());
    let mut run = |from: u32| -> u64 {
        let mut last = 0;
        for i in from..from + 300 {
            // An overlay change every 100 frames: uploads replaced and retired.
            if i % 100 == 50 {
                let n = i as u8;
                overlay::show_painted(Arc::new(move |_, _| Some((16, 16, vec![[n, 1, 2, 255]; 256]))));
            } else if i % 100 == 99 {
                overlay::hide();
            }
            last = presenter.present(&source).unwrap();
        }
        assert!(presenter.idle());
        last
    };
    // The first 300 may grow what the runtime and the debug layer make once; the second 300 must not grow with the
    // presents (a leak per present is +300; WARP's worker threads move the count by a few either way).
    let (commit0, handles0) = counts();
    let timeouts0 = LATENCY_TIMEOUTS.load(Ordering::Relaxed);
    let start = std::time::Instant::now();
    run(0);
    let first = start.elapsed();
    let (commit1, handles1) = counts();
    let last = run(300);
    let (commit2, handles2) = counts();
    let timeouts = LATENCY_TIMEOUTS.load(Ordering::Relaxed) - timeouts0;
    let kib = |c: u64| c / 1024;
    println!(
        "300 presents in {first:?}: commit {} -> {} -> {} KiB, handles {handles0} -> {handles1} -> {handles2}, last point \
         {last}, latency waits timed out {timeouts}, tearing {}",
        kib(commit0),
        kib(commit1),
        kib(commit2),
        presenter.tearing()
    );
    assert!(handles1 <= handles0 + 16 && handles2 <= handles1 + 8, "handles {handles0} -> {handles1} -> {handles2}");
    assert!(commit2 <= commit1 + 4 * 1024 * 1024, "commit {commit0} -> {commit1} -> {commit2}");
    drop(presenter);
    assert_eq!(MESSAGES.load(Ordering::Relaxed), before_messages, "debug layer messages");
}

/// The title's window is borrowed: a gone one is refused, a live one is used as is and outlives the presenter's
/// hold on it (no adapter needed).
#[test]
fn the_title_window_is_borrowed_never_closed() {
    assert!(WindowThread::open(&Window::Title { hwnd: 0 }, (64, 64)).is_err());
    // SAFETY: a plain window of a system class on this thread, destroyed below.
    let hwnd = unsafe {
        CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("title"), WS_POPUP, 0, 0, 64, 64, None, None, None, None)
    }
    .expect("a window");
    let held = WindowThread::open(&Window::Title { hwnd: hwnd.0 as usize }, (64, 64)).expect("borrowed");
    assert_eq!(held.hwnd(), hwnd);
    drop(held);
    // SAFETY: plain queries and the destruction of the window made above.
    unsafe {
        assert!(IsWindow(Some(hwnd)).as_bool(), "the presenter closed the title's window");
        let _ = DestroyWindow(hwnd);
    }
}
