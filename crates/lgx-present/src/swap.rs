//! The swap chain and the present: the title's present plane, a host texture, copied into
//! the back buffer of a flip-model swap chain on the host graphics queue, the overlay's panels copied over it
//! ([`crate::overlay`]), the display's HDR set on the swap chain ([`crate::hdr`]), then `Present`, and a signal of
//! the presenter's own fence whose point the pacing waits on.
//!
//! Present-owned: its window (a thread of its own pumps it), its command list and allocators, its fence, its
//! upload and readback buffers. It takes the host device and graphics queue the layer hands it, nothing else.
//!
//! The swap chain takes the plane's size and format family (8-bit RGBA or BGRA, 10-bit RGB, 16-bit float); the
//! window stretches it (`DXGI_SCALING_STRETCH`). Three buffers, `FLIP_DISCARD`, the frame-latency waitable object at
//! the latency asked (default 2), tearing allowed when the factory says it can and no vsync is asked. Composition
//! of several planes (the Series S scene and UI planes) is not done here: the caller shows the first plane.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicPtr, AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Interface, w};

use crate::overlay::{self, CORNER_INSET, Look, PLACES, Place, Texel};

/// Why a present was not made.
#[derive(Debug, Clone, thiserror::Error)]
pub enum PresentError {
    #[error("lgx present: {what}: {source}")]
    Windows { what: &'static str, source: windows::core::Error },
    #[error("lgx present: the plane's format {0} has no swap chain format")]
    Format(i32),
    #[error("lgx present: the window: {0}")]
    Window(String),
    #[error("lgx present: the card did not finish present point {0} in time")]
    Stuck(u64),
}

fn win(what: &'static str) -> impl FnOnce(windows::core::Error) -> PresentError {
    move |source| PresentError::Windows { what, source }
}

/// The presenter's window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Window {
    /// A visible window for the run, `width` x `height` client pixels.
    Shown { title: String, width: u32, height: u32 },
    /// A visible window far off the screens, not in the taskbar and never active: tests.
    Offscreen,
    /// The title's own window (its handle): the swap chain goes on it, its procedure and thread stay the title's,
    /// and it is never closed here.
    Title { hwnd: usize },
}

/// How the presenter is made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub window: Window,
    /// Present without waiting for the vertical blank (tearing where allowed).
    pub no_vsync: bool,
    /// `SetMaximumFrameLatency`.
    pub latency: u32,
}

impl Default for Options {
    fn default() -> Self {
        Options { window: Window::Offscreen, no_vsync: false, latency: 2 }
    }
}

/// A plane to show: a host texture, the state it is in (left in it), and the part of it to show.
#[derive(Clone, Copy)]
pub struct Source<'a> {
    pub resource: &'a ID3D12Resource,
    pub state: D3D12_RESOURCE_STATES,
    /// `[left, top, right, bottom]`; the whole texture when none or empty.
    pub rect: Option<[i32; 4]>,
}

/// A back buffer read back ([`Presenter::read_next`]): rows of `row` bytes, top to bottom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read {
    pub width: u32,
    pub height: u32,
    pub format: DXGI_FORMAT,
    pub row: usize,
    pub bytes: Vec<u8>,
}

/// The card's progress through the presents: point `p` is passed once present `p` was done on the queue.
#[derive(Clone)]
pub struct Points {
    fence: ID3D12Fence,
}

impl Points {
    /// The last point passed.
    pub fn completed(&self) -> u64 {
        // SAFETY: a plain query on a live fence.
        unsafe { self.fence.GetCompletedValue() }
    }

    /// Whether `point` was passed, waiting up to `timeout`.
    pub fn reached(&self, point: u64, timeout: Duration) -> bool {
        if self.completed() >= point {
            return true;
        }
        let Some(event) = Event::new() else { return false };
        // SAFETY: a live fence and our own event, which outlives the wait.
        if unsafe { self.fence.SetEventOnCompletion(point, event.0) }.is_err() {
            return false;
        }
        wait_handle(event.0, timeout);
        self.completed() >= point
    }
}

/// The swap chain's format for a plane's: the same family, typeless and sRGB read as UNORM (copies stay in the
/// family); none for a format a flip-model swap chain cannot take.
pub fn swap_format(plane: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    match plane {
        DXGI_FORMAT_R8G8B8A8_TYPELESS | DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => {
            Some(DXGI_FORMAT_R8G8B8A8_UNORM)
        }
        DXGI_FORMAT_B8G8R8A8_TYPELESS | DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => {
            Some(DXGI_FORMAT_B8G8R8A8_UNORM)
        }
        DXGI_FORMAT_R10G10B10A2_TYPELESS | DXGI_FORMAT_R10G10B10A2_UNORM => Some(DXGI_FORMAT_R10G10B10A2_UNORM),
        DXGI_FORMAT_R16G16B16A16_TYPELESS | DXGI_FORMAT_R16G16B16A16_FLOAT => Some(DXGI_FORMAT_R16G16B16A16_FLOAT),
        _ => None,
    }
}

fn texel(format: DXGI_FORMAT) -> Texel {
    match format {
        DXGI_FORMAT_B8G8R8A8_UNORM => Texel::Bgra8,
        DXGI_FORMAT_R10G10B10A2_UNORM => Texel::Rgb10a2,
        DXGI_FORMAT_R16G16B16A16_FLOAT => Texel::Rgba16f,
        _ => Texel::Rgba8,
    }
}

/// A window message handler: `(hwnd, message, wparam, lparam)`, true when it took the message (the system layer's
/// input and settings, as beta2's presenter window hands them out).
pub type MessageHandler = fn(*mut c_void, u32, usize, isize) -> bool;

static ON_MESSAGE: AtomicPtr<()> = AtomicPtr::new(std::ptr::null_mut());

fn handler(raw: *mut ()) -> Option<MessageHandler> {
    // SAFETY: only `MessageHandler`s are stored.
    (!raw.is_null()).then(|| unsafe { std::mem::transmute::<*mut (), MessageHandler>(raw) })
}

/// Sets the handler the presenter's window hands its messages to first; returns the one before.
pub fn on_message(next: Option<MessageHandler>) -> Option<MessageHandler> {
    handler(ON_MESSAGE.swap(next.map_or(std::ptr::null_mut(), |f| f as *mut ()), Ordering::AcqRel))
}

/// Our message to the window's thread: destroy the window and end.
const CLOSE: u32 = WM_APP + 0x4c;

extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if message != CLOSE
        && let Some(h) = handler(ON_MESSAGE.load(Ordering::Acquire))
        && h(hwnd.0, message, wparam.0, lparam.0)
    {
        return LRESULT(0);
    }
    match message {
        CLOSE => {
            // SAFETY: our window, on its own thread.
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_CLOSE => {
            tracing::info!("lgx present: the window was asked to close; the run ends from the system layer");
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: plain call on the window's thread.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // SAFETY: the default procedure for everything else.
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// The window and the thread that pumps it (none for the title's window, which is only borrowed).
struct WindowThread {
    hwnd: usize,
    thread: Option<std::thread::JoinHandle<()>>,
    owned: bool,
}

impl WindowThread {
    fn open(window: &Window, size: (u32, u32)) -> Result<WindowThread, PresentError> {
        if let Window::Title { hwnd } = *window {
            // SAFETY: a plain query on a handle.
            if hwnd == 0 || !unsafe { IsWindow(Some(HWND(hwnd as *mut c_void))) }.as_bool() {
                return Err(PresentError::Window(format!("the title's window {hwnd:#x} is gone")));
            }
            return Ok(WindowThread { hwnd, thread: None, owned: false });
        }
        let (tx, rx) = mpsc::channel::<Result<usize, String>>();
        let window = window.clone();
        let thread = std::thread::Builder::new()
            .name("lgx-window".into())
            .spawn(move || {
                let made = make_window(&window, size);
                let ok = made.is_ok();
                let _ = tx.send(made);
                if !ok {
                    return;
                }
                let mut msg = MSG::default();
                // SAFETY: the thread's own message loop.
                while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
                    // SAFETY: as above.
                    unsafe {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            })
            .map_err(|e| PresentError::Window(e.to_string()))?;
        let hwnd = rx.recv().map_err(|e| PresentError::Window(e.to_string()))?.map_err(PresentError::Window)?;
        Ok(WindowThread { hwnd, thread: Some(thread), owned: true })
    }

    fn hwnd(&self) -> HWND {
        HWND(self.hwnd as *mut c_void)
    }
}

impl Drop for WindowThread {
    fn drop(&mut self) {
        if !self.owned {
            return;
        }
        // SAFETY: our window; its thread destroys it.
        let _ = unsafe { PostMessageW(Some(self.hwnd()), CLOSE, WPARAM(0), LPARAM(0)) };
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn make_window(window: &Window, size: (u32, u32)) -> Result<usize, String> {
    // SAFETY: plain window class registration and creation on this thread; the class lives for the process.
    unsafe {
        let instance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: w!("lgx-present"),
            ..Default::default()
        };
        // A second registration fails as made already; the class is the same.
        RegisterClassExW(&class);
        let (ex, style, x, y, width, height, title) = match window {
            Window::Shown { title, width, height } => {
                let mut r = RECT { left: 0, top: 0, right: *width as i32, bottom: *height as i32 };
                let _ = AdjustWindowRect(&mut r, WS_OVERLAPPEDWINDOW, false);
                let (w, h) = (r.right - r.left, r.bottom - r.top);
                (WINDOW_EX_STYLE(0), WS_OVERLAPPEDWINDOW | WS_VISIBLE, CW_USEDEFAULT, CW_USEDEFAULT, w, h, title.clone())
            }
            Window::Offscreen => (
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                WS_POPUP | WS_VISIBLE,
                -20_000,
                -20_000,
                size.0.max(1) as i32,
                size.1.max(1) as i32,
                "lgx present (offscreen)".to_owned(),
            ),
            Window::Title { .. } => unreachable!("the title's window is borrowed, not made"),
        };
        let title = HSTRING::from(title);
        let hwnd =
            CreateWindowExW(ex, w!("lgx-present"), &title, style, x, y, width, height, None, None, Some(instance.into()), None)
                .map_err(|e| e.to_string())?;
        Ok(hwnd.0 as usize)
    }
}

/// An auto-reset event, closed on drop.
struct Event(HANDLE);

impl Event {
    fn new() -> Option<Event> {
        // SAFETY: an unnamed auto-reset event.
        let h = unsafe { windows_sys::Win32::System::Threading::CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        (!h.is_null()).then_some(Event(HANDLE(h)))
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        close(self.0);
    }
}

fn close(h: HANDLE) {
    if !h.is_invalid() {
        // SAFETY: a handle of ours, closed once.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(h.0) };
    }
}

fn wait_handle(h: HANDLE, timeout: Duration) -> bool {
    let ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
    // SAFETY: a live handle.
    unsafe { windows_sys::Win32::System::Threading::WaitForSingleObject(h.0, ms) == 0 }
}

/// One present's slot: its allocator, the point its list ends at, and what must live until then.
struct Slot {
    alloc: ID3D12CommandAllocator,
    point: u64,
    keep: Vec<ID3D12Resource>,
}

/// The swap chain at one size and format.
struct Chain {
    swap: IDXGISwapChain3,
    buffers: Vec<ID3D12Resource>,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    waitable: HANDLE,
}

/// A place's panel picture, uploaded.
struct Panel {
    number: u64,
    upload: ID3D12Resource,
    width: u32,
    height: u32,
    pitch: u32,
    /// The output it was painted for.
    output: (u32, u32, DXGI_FORMAT),
}

/// A read asked or under way.
struct Reading {
    buffer: ID3D12Resource,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    row: usize,
    point: u64,
}

/// Swap chain buffers, and present slots.
const BUFFERS: u32 = 3;
/// How long the presenter waits for the card before it gives a slot up.
const STUCK: Duration = Duration::from_secs(5);
/// How long it waits for the frame-latency object.
const LATENCY_WAIT: Duration = Duration::from_millis(100);

/// Presents made by every presenter (diagnostics).
pub static PRESENTS: AtomicU64 = AtomicU64::new(0);
/// Waits on the frame-latency object that timed out.
pub static LATENCY_TIMEOUTS: AtomicU64 = AtomicU64::new(0);

/// The presenter.
pub struct Presenter {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
    next: u64,
    slots: Vec<Slot>,
    turn: usize,
    chain: Option<Chain>,
    panels: [Option<Panel>; PLACES.len()],
    reading: Option<Reading>,
    read_asked: bool,
    tearing: bool,
    options: Options,
    window: Option<WindowThread>,
}

// SAFETY: its D3D12 and DXGI objects are free-threaded, its waitable handle is a process-wide kernel handle, and
// its window is driven by its own thread (only its address is kept); `&mut self` serializes every use.
unsafe impl Send for Presenter {}

impl Presenter {
    /// A presenter on `device`'s `queue` (the host graphics queue). Its window opens at the first present.
    pub fn new(device: &ID3D12Device, queue: &ID3D12CommandQueue, options: Options) -> Result<Presenter, PresentError> {
        // SAFETY: plain creation on a live device.
        unsafe {
            let slots = (0..BUFFERS)
                .map(|_| {
                    device
                        .CreateCommandAllocator::<ID3D12CommandAllocator>(D3D12_COMMAND_LIST_TYPE_DIRECT)
                        .map(|alloc| Slot { alloc, point: 0, keep: Vec::new() })
                })
                .collect::<Result<Vec<_>, _>>()
                .map_err(win("CreateCommandAllocator"))?;
            let list: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &slots[0].alloc, None)
                .map_err(win("CreateCommandList"))?;
            list.Close().map_err(win("Close"))?;
            let _ = list.SetName(w!("lgx present"));
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(win("CreateFence"))?;
            Ok(Presenter {
                device: device.clone(),
                queue: queue.clone(),
                list,
                fence,
                next: 0,
                slots,
                turn: 0,
                chain: None,
                panels: std::array::from_fn(|_| None),
                reading: None,
                read_asked: false,
                tearing: tearing_allowed(),
                options,
                window: None,
            })
        }
    }

    /// The card's progress through this presenter's presents.
    pub fn points(&self) -> Points {
        Points { fence: self.fence.clone() }
    }

    /// The window, once open.
    pub fn hwnd(&self) -> Option<*mut c_void> {
        self.window.as_ref().map(|w| w.hwnd as *mut c_void)
    }

    /// The swap chain's size and format, once made.
    pub fn output(&self) -> Option<(u32, u32, DXGI_FORMAT)> {
        self.chain.as_ref().map(|c| (c.width, c.height, c.format))
    }

    /// Whether DXGI allows tearing presents here (used with `no_vsync`).
    pub fn tearing(&self) -> bool {
        self.tearing
    }

    /// The next present also copies its back buffer, as presented, for [`Presenter::take_read`].
    pub fn read_next(&mut self) {
        self.read_asked = true;
    }

    /// The back buffer the last asked read copied, once the card is done with it.
    pub fn take_read(&mut self) -> Result<Option<Read>, PresentError> {
        let Some(r) = self.reading.take() else { return Ok(None) };
        if !self.points().reached(r.point, STUCK) {
            return Err(PresentError::Stuck(r.point));
        }
        let f = r.footprint.Footprint;
        let mut bytes = Vec::with_capacity(r.row * f.Height as usize);
        // SAFETY: a readback buffer of the footprint's size, mapped for reading, the card done with it.
        unsafe {
            let mut p = std::ptr::null_mut();
            r.buffer.Map(0, None, Some(&mut p)).map_err(win("Map"))?;
            for y in 0..f.Height as usize {
                bytes.extend_from_slice(std::slice::from_raw_parts(p.cast::<u8>().add(y * f.RowPitch as usize), r.row));
            }
            r.buffer.Unmap(0, Some(&D3D12_RANGE::default()));
        }
        Ok(Some(Read { width: f.Width, height: f.Height, format: f.Format, row: r.row, bytes }))
    }

    /// Shows `source`: copies it into the next back buffer, the overlay over it, presents, and signals the
    /// presenter's fence. Returns the point the pacing waits on.
    pub fn present(&mut self, source: &Source) -> Result<u64, PresentError> {
        // SAFETY: plain query on a live resource.
        let desc = unsafe { source.resource.GetDesc() };
        let format = swap_format(desc.Format).ok_or(PresentError::Format(desc.Format.0))?;
        let full = [0, 0, desc.Width as i32, desc.Height as i32];
        let [l, t, r, b] = match source.rect {
            Some([l, t, r, b]) if r > l && b > t => [l.max(0), t.max(0), r.min(full[2]), b.min(full[3])],
            _ => full,
        };
        let (width, height) = ((r - l).max(1) as u32, (b - t).max(1) as u32);
        if self.window.is_none() {
            self.window = Some(WindowThread::open(&self.options.window, (width, height))?);
        }
        self.ensure_chain(width, height, format)?;
        let (back, waitable) = {
            let chain = self.chain.as_ref().expect("made above");
            // SAFETY: plain query on a live swap chain.
            (chain.buffers[unsafe { chain.swap.GetCurrentBackBufferIndex() } as usize].clone(), chain.waitable)
        };
        if !waitable.is_invalid() && !wait_handle(waitable, LATENCY_WAIT) {
            LATENCY_TIMEOUTS.fetch_add(1, Ordering::Relaxed);
        }
        // The slot: its last list done before its allocator is reused.
        let turn = self.turn;
        self.turn = (self.turn + 1) % self.slots.len();
        let points = self.points();
        let slot = &mut self.slots[turn];
        if !points.reached(slot.point, STUCK) {
            return Err(PresentError::Stuck(slot.point));
        }
        slot.keep.clear();
        // SAFETY: the card is done with the allocator; the list is closed.
        unsafe {
            slot.alloc.Reset().map_err(win("allocator Reset"))?;
            self.list.Reset(&slot.alloc, None).map_err(win("list Reset"))?;
        }
        let copy_source = D3D12_RESOURCE_STATE_COPY_SOURCE;
        // A texture in COMMON is promoted to a copy source on its own, and decays back after the list.
        let moves = source.state != copy_source && source.state != D3D12_RESOURCE_STATE_COMMON;
        let mut before = vec![transition(&back, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_COPY_DEST)];
        if moves {
            before.push(transition(source.resource, source.state, copy_source));
        }
        let bx = D3D12_BOX { left: l as u32, top: t as u32, front: 0, right: r as u32, bottom: b as u32, back: 1 };
        // SAFETY: recording on our open list; the plane is held by its owner and the back buffer by the chain
        // until the list ran.
        unsafe {
            self.list.ResourceBarrier(&before);
            self.list.CopyTextureRegion(&subresource(&back), 0, 0, 0, &subresource(source.resource), Some(&bx));
        }
        let output = (width, height, format);
        self.overlay(turn, &back, output)?;
        let read = if std::mem::take(&mut self.read_asked) { Some(self.read(turn, &back)?) } else { None };
        let mut after = vec![transition(
            &back,
            if read.is_some() { copy_source } else { D3D12_RESOURCE_STATE_COPY_DEST },
            D3D12_RESOURCE_STATE_PRESENT,
        )];
        if moves {
            after.push(transition(source.resource, copy_source, source.state));
        }
        let (sync, flags) = if self.options.no_vsync {
            (0, if self.tearing { DXGI_PRESENT_ALLOW_TEARING } else { DXGI_PRESENT(0) })
        } else {
            (1, DXGI_PRESENT(0))
        };
        let swap = self.chain.as_ref().expect("made above").swap.clone();
        // SAFETY: as above; then our closed list on the live queue, the swap chain's present, and our fence.
        let point = unsafe {
            self.list.ResourceBarrier(&after);
            self.list.Close().map_err(win("list Close"))?;
            let list = self.list.cast::<ID3D12CommandList>().map_err(win("ID3D12CommandList"))?;
            self.queue.ExecuteCommandLists(&[Some(list)]);
            let hr = swap.Present(sync, flags);
            if hr.is_err() {
                tracing::warn!(hr = format_args!("{:#x}", hr.0), "lgx present: Present failed");
            }
            self.next += 1;
            self.queue.Signal(&self.fence, self.next).map_err(win("Signal"))?;
            self.next
        };
        self.slots[turn].point = point;
        if let Some(mut r) = read {
            r.point = point;
            self.reading = Some(r);
        }
        PRESENTS.fetch_add(1, Ordering::Relaxed);
        Ok(point)
    }

    /// Waits until the card is done with every present; whether it was in time.
    pub fn idle(&self) -> bool {
        self.points().reached(self.next, STUCK)
    }

    fn ensure_chain(&mut self, width: u32, height: u32, format: DXGI_FORMAT) -> Result<(), PresentError> {
        if self.chain.as_ref().is_some_and(|c| (c.width, c.height, c.format) == (width, height, format)) {
            return Ok(());
        }
        if !self.idle() {
            return Err(PresentError::Stuck(self.next));
        }
        let flags = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0
            | if self.tearing { DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 } else { 0 };
        let hwnd = self.window.as_ref().expect("opened before").hwnd();
        // SAFETY: plain DXGI calls on live objects; the old buffers are let go before the resize.
        let chain = unsafe {
            let swap = match self.chain.take() {
                Some(mut old) => {
                    old.buffers.clear();
                    close(old.waitable);
                    old.swap
                        .ResizeBuffers(BUFFERS, width, height, format, DXGI_SWAP_CHAIN_FLAG(flags))
                        .map_err(win("ResizeBuffers"))?;
                    old.swap.clone()
                }
                None => {
                    let factory: IDXGIFactory2 =
                        CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).map_err(win("CreateDXGIFactory2"))?;
                    let desc = DXGI_SWAP_CHAIN_DESC1 {
                        Width: width,
                        Height: height,
                        Format: format,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                        BufferCount: BUFFERS,
                        Scaling: DXGI_SCALING_STRETCH,
                        SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                        AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                        Flags: flags as u32,
                        ..Default::default()
                    };
                    let swap = factory
                        .CreateSwapChainForHwnd(&self.queue, hwnd, &desc, None, None)
                        .map_err(win("CreateSwapChainForHwnd"))?;
                    let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
                    swap.cast::<IDXGISwapChain3>().map_err(win("IDXGISwapChain3"))?
                }
            };
            let _ = swap.SetMaximumFrameLatency(self.options.latency.clamp(1, 16));
            let waitable = swap.GetFrameLatencyWaitableObject();
            crate::hdr::apply_swap_chain(&swap, format);
            let buffers =
                (0..BUFFERS).map(|i| swap.GetBuffer::<ID3D12Resource>(i)).collect::<Result<Vec<_>, _>>().map_err(win("GetBuffer"))?;
            Chain { swap, buffers, width, height, format, waitable }
        };
        tracing::info!(width, height, format = format.0, tearing = self.tearing, "lgx present: swap chain");
        self.chain = Some(chain);
        Ok(())
    }

    /// Copies each shown panel into the back buffer (opaque), uploading its picture again only when it changed.
    fn overlay(&mut self, turn: usize, back: &ID3D12Resource, output: (u32, u32, DXGI_FORMAT)) -> Result<(), PresentError> {
        if !overlay::shown() {
            return Ok(());
        }
        let (width, height, format) = output;
        for place in PLACES {
            let i = place as usize;
            if !overlay::drawn_beside(place, |p| overlay::SLOTS[p as usize].shown.load(Ordering::Acquire)) {
                continue;
            }
            let drawn = self.panels[i].as_ref().filter(|p| p.output == output).map_or(u64::MAX, |p| p.number);
            let look_of = |panel: &overlay::Panel| match place {
                Place::Middle => {
                    let s = overlay::scale(panel, width, height);
                    (s > 0).then(|| Look::menu(s))
                }
                Place::Corner | Place::Top | Place::Popup | Place::Meter | Place::Notice | Place::Memory => {
                    overlay::fit_corner(panel, (height as f32 / 1080.0).max(1.0), width, height)
                }
            };
            if let Some((number, picture, _)) = overlay::picture(place, drawn, (width, height), look_of)
                && picture.width <= width
                && picture.height <= height
            {
                let pitch =
                    (picture.width * texel(format).bytes() as u32).next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT);
                let upload = self.buffer(D3D12_HEAP_TYPE_UPLOAD, u64::from(pitch) * u64::from(picture.height))?;
                // SAFETY: an upload buffer of `pitch * height` bytes, mapped for writing.
                unsafe {
                    let mut p = std::ptr::null_mut();
                    upload.Map(0, Some(&D3D12_RANGE::default()), Some(&mut p)).map_err(win("Map"))?;
                    overlay::encode(&picture, texel(format), p.cast(), pitch as usize);
                    upload.Unmap(0, None);
                }
                if let Some(old) = self.panels[i].take() {
                    self.slots[turn].keep.push(old.upload);
                }
                self.panels[i] = Some(Panel { number, upload, width: picture.width, height: picture.height, pitch, output });
            }
            let Some(p) = self.panels[i].as_ref().filter(|p| p.output == output) else { continue };
            let (x, y) = match place {
                Place::Middle => ((width - p.width) / 2, (height - p.height) / 2),
                Place::Corner | Place::Meter => (CORNER_INSET.min(width - p.width), CORNER_INSET.min(height - p.height)),
                Place::Top => ((width - p.width) / 2, CORNER_INSET.min(height - p.height)),
                Place::Notice | Place::Memory => overlay::notice_corner((width, height), (p.width, p.height), CORNER_INSET),
                Place::Popup => overlay::popup_at((width, height), (p.width, p.height)),
            };
            let src = D3D12_TEXTURE_COPY_LOCATION {
                pResource: borrowed(&p.upload),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: format,
                            Width: p.width,
                            Height: p.height,
                            Depth: 1,
                            RowPitch: p.pitch,
                        },
                    },
                },
            };
            // SAFETY: recording on our open list; the upload buffer is kept until the list ran.
            unsafe { self.list.CopyTextureRegion(&subresource(back), x, y, 0, &src, None) };
        }
        Ok(())
    }

    /// Records the copy of the back buffer (left in COPY_SOURCE) into a readback buffer.
    fn read(&mut self, turn: usize, back: &ID3D12Resource) -> Result<Reading, PresentError> {
        // SAFETY: plain query on a live resource.
        let desc = unsafe { back.GetDesc() };
        let (mut footprint, mut row, mut total) = (D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(), 0u64, 0u64);
        // SAFETY: plain query into locals.
        unsafe { self.device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut footprint), None, Some(&mut row), Some(&mut total)) };
        let buffer = self.buffer(D3D12_HEAP_TYPE_READBACK, total)?;
        let dst = D3D12_TEXTURE_COPY_LOCATION {
            pResource: borrowed(&buffer),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
        };
        // SAFETY: recording on our open list; the buffer is kept until the list ran.
        unsafe {
            self.list.ResourceBarrier(&[transition(back, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            self.list.CopyTextureRegion(&dst, 0, 0, 0, &subresource(back), None);
        }
        self.slots[turn].keep.push(buffer.clone());
        Ok(Reading { buffer, footprint, row: row as usize, point: 0 })
    }

    fn buffer(&self, heap: D3D12_HEAP_TYPE, size: u64) -> Result<ID3D12Resource, PresentError> {
        let props = D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: size.max(1),
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let state =
            if heap == D3D12_HEAP_TYPE_UPLOAD { D3D12_RESOURCE_STATE_GENERIC_READ } else { D3D12_RESOURCE_STATE_COPY_DEST };
        let mut out: Option<ID3D12Resource> = None;
        // SAFETY: plain creation with valid descriptions.
        unsafe { self.device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut out) }
            .map_err(win("CreateCommittedResource"))?;
        out.ok_or_else(|| win("CreateCommittedResource")(windows::core::Error::empty()))
    }
}

impl Drop for Presenter {
    fn drop(&mut self) {
        if !self.idle() {
            tracing::warn!("lgx present: the card is still on a present at the end; the swap chain goes anyway");
        }
        if let Some(c) = self.chain.take() {
            close(c.waitable);
        }
        // The window closes after its swap chain.
        self.window.take();
    }
}

/// Whether DXGI allows tearing presents here.
fn tearing_allowed() -> bool {
    // SAFETY: plain factory creation and a feature query into a local.
    unsafe {
        let Ok(factory) = CreateDXGIFactory2::<IDXGIFactory5>(DXGI_CREATE_FACTORY_FLAGS(0)) else { return false };
        let mut allowed = windows::core::BOOL(0);
        factory
            .CheckFeatureSupport(
                DXGI_FEATURE_PRESENT_ALLOW_TEARING,
                (&raw mut allowed).cast(),
                size_of::<windows::core::BOOL>() as u32,
            )
            .is_ok()
            && allowed.as_bool()
    }
}

/// A resource pointer in a D3D12 struct, without a reference of its own.
fn borrowed(r: &ID3D12Resource) -> ManuallyDrop<Option<ID3D12Resource>> {
    // SAFETY: the same pointer, not counted and never released (ManuallyDrop); `r` outlives the struct's use.
    unsafe { std::mem::transmute_copy(r) }
}

fn subresource(r: &ID3D12Resource) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: borrowed(r),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
    }
}

fn transition(r: &ID3D12Resource, from: D3D12_RESOURCE_STATES, to: D3D12_RESOURCE_STATES) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: borrowed(r),
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: from,
                StateAfter: to,
            }),
        },
    }
}

#[cfg(test)]
mod tests;
