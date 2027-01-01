//! A swap chain for the title's window where Windows refuses the one asked for.
//!
//! Without one there is no picture, and the title plays on in the dark. A player had
//! that from the first present on (`0x887A0001`, asked for again at each of 2,537
//! presents), and had a picture a minute later with the same settings.
//!
//! What the refusal says (tried on Windows 11's software adapter, the tests below):
//! - `0x80070005`, access denied: another swap chain has the window, or its last buffers
//!   live still. No other description helps. That one goes, or a window of our own does it.
//! - `0x887A0001`, invalid call: the description is refused (a format, a count of
//!   buffers), or there is no window. Never that the window is taken. So a plainer
//!   description is tried first, at once.
//!
//! The steps ([`Step`]) each keep what the ones before left out. A round of them costs
//! some milliseconds; between two rounds the title goes on ([`Tries::due`]). From
//! [`OWN_WINDOW_AFTER`] on the last step is a window of ours over the title's client area:
//! a disabled child of it, so that mouse and keys go to the title.
//!
//! Before the first one the window takes its shape ([`Shape`]). A start in borderless made the swap chain
//! for the window with its frame, asked the window's thread for the change, and gave the buffers back for
//! larger ones once it came, seconds later, among the load's first allocations. On one PC (RX 5700 XT,
//! presents from a queue of their own) two starts in a row stood in that `ResizeBuffers`, the driver in
//! `DestroyAllocation2`, until the title's watchdog ended them.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Result, w};

/// What is left out for the window to get a swap chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Step {
    AsAsked,
    /// Without the flag that lets a present tear.
    NoTearing,
    /// Two buffers, whatever frame generation wants.
    TwoBuffers,
    /// Eight bits a colour, and buffers that keep what they have (`FLIP_SEQUENTIAL`).
    Plain,
    /// In a window of ours over the title's.
    OwnWindow,
}

impl Step {
    fn says(self) -> &'static str {
        match self {
            Step::AsAsked => "as asked for",
            Step::NoTearing => "without the tearing flag",
            Step::TwoBuffers => "without the tearing flag, with two buffers",
            Step::Plain => "without the tearing flag, with two buffers of 8 bits a colour",
            Step::OwnWindow => "in a window of our own over the game's",
        }
    }
}

const ACCESS_DENIED: i32 = 0x8007_0005_u32 as i32;
/// The device is gone (removed, hung, reset, a driver's own error): no step helps.
const LOST: [i32; 4] = [0x887A_0005_u32 as i32, 0x887A_0006_u32 as i32, 0x887A_0007_u32 as i32, 0x887A_0020_u32 as i32];

const OWN_WINDOW_AFTER: Duration = Duration::from_secs(2);
const FIRST_PAUSE: Duration = Duration::from_millis(100);
const LONGEST_PAUSE: Duration = Duration::from_secs(1);

/// The rounds so far.
pub(crate) struct Tries {
    since: Option<Instant>,
    next: Option<Instant>,
    rounds: u32,
    refusals: u32,
    said: Vec<(Step, i32)>,
}

static TRIES: Mutex<Tries> = Mutex::new(Tries::new());

pub(crate) fn tries() -> std::sync::MutexGuard<'static, Tries> {
    TRIES.lock().unwrap_or_else(|e| e.into_inner())
}

impl Tries {
    const fn new() -> Tries {
        Tries { since: None, next: None, rounds: 0, refusals: 0, said: Vec::new() }
    }

    /// Whether it is time for a round.
    pub(crate) fn due(&self, now: Instant) -> bool {
        self.next.is_none_or(|next| now >= next)
    }

    /// Nothing was refused yet.
    pub(crate) fn first(&self) -> bool {
        self.rounds == 0
    }

    /// One round: what `make` makes at the first step it can, and that step. `helps`: the
    /// steps that change something here. `facts`: for the log, at the first refusal.
    pub(crate) fn round<T>(
        &mut self,
        now: Instant,
        helps: impl Fn(Step) -> bool,
        facts: impl Fn() -> String,
        mut make: impl FnMut(Step) -> Result<T>,
    ) -> Option<(T, Step)> {
        let since = *self.since.get_or_insert(now);
        let mut taken = false;
        for step in [Step::AsAsked, Step::NoTearing, Step::TwoBuffers, Step::Plain, Step::OwnWindow] {
            let tried = match step {
                Step::AsAsked => true,
                Step::OwnWindow => now.duration_since(since) >= OWN_WINDOW_AFTER,
                _ => !taken && helps(step),
            };
            if !tried {
                continue;
            }
            match make(step) {
                Ok(made) => {
                    if self.refusals > 0 {
                        tracing::warn!(
                            refusals = self.refusals,
                            after_ms = now.duration_since(since).as_millis() as u64,
                            "swap chain: made at last, {}",
                            step.says()
                        );
                    }
                    *self = Tries::new();
                    return Some((made, step));
                }
                Err(e) => {
                    let code = e.code().0;
                    if self.refusals == 0 {
                        tracing::warn!("swap chain: refused at first; {}", facts());
                    }
                    self.refusals += 1;
                    if !self.said.contains(&(step, code)) {
                        self.said.push((step, code));
                        tracing::warn!(
                            code = format_args!("{code:#010x}"),
                            error = %e.message().lines().next().unwrap_or_default(),
                            "swap chain: not made {} (said once for each code)",
                            step.says()
                        );
                    }
                    if LOST.contains(&code) {
                        break;
                    }
                    taken |= step == Step::AsAsked && code == ACCESS_DENIED;
                }
            }
        }
        self.next = Some(now + (FIRST_PAUSE * 2u32.pow(self.rounds.min(8))).min(LONGEST_PAUSE));
        self.rounds += 1;
        None
    }
}

/// How long the first swap chain is waited with for the window's thread: it takes messages a second after
/// the first present as a rule, 9 s after it on a slow start.
const SHAPE_MOST: Duration = Duration::from_secs(10);

/// Whether a start in borderless changes the window before the first swap chain. By itself only where the hang was
/// seen: an `amd` card whose swap chain gets a queue of its own (`own_queue`, `crate::presentqueue::wanted`).
/// `said`: `LARP_BORDERLESS_FIRST`, which goes before that.
pub(crate) fn shape_first(said: Option<&str>, amd: bool, own_queue: bool) -> bool {
    match said.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("1" | "on" | "true" | "yes") => true,
        Some("0" | "off" | "false" | "no") => false,
        _ => amd && own_queue,
    }
}

/// The title's window on its way to borderless before the first swap chain. Nothing waits: a present
/// before that shows no picture.
pub(crate) struct Shape {
    /// The window asked, and when the first one was.
    asked: Option<(usize, Instant)>,
    over: bool,
}

static SHAPE: Mutex<Shape> = Mutex::new(Shape::new());
/// The window whose thread is through with the change.
static SHAPED: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn shape() -> std::sync::MutexGuard<'static, Shape> {
    SHAPE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The thread of `window` is through with the change asked for, made or not.
pub(crate) fn shaped(window: HWND) {
    SHAPED.store(window.0 as usize, std::sync::atomic::Ordering::Release);
}

impl Shape {
    const fn new() -> Shape {
        Shape { asked: None, over: false }
    }

    /// Whether `window` was asked already.
    pub(crate) fn asked(&self, window: HWND) -> bool {
        self.asked.is_some_and(|a| a.0 == window.0 as usize)
    }

    /// Whether the swap chain for `window` is left for a later present. `ask` asks its thread for the change,
    /// once for each window; false: it could not.
    pub(crate) fn awaited(&mut self, window: HWND, now: Instant, ask: impl FnOnce() -> bool) -> bool {
        if self.over {
            return false;
        }
        let since = self.asked.map_or(now, |a| a.1);
        if !self.asked(window) {
            if !ask() {
                self.over = true;
                return false;
            }
            self.asked = Some((window.0 as usize, since));
        }
        let done = SHAPED.load(std::sync::atomic::Ordering::Acquire) == window.0 as usize;
        let waited = now.duration_since(since);
        self.over = done || waited >= SHAPE_MOST;
        if self.over {
            let after_ms = waited.as_millis() as u64;
            if done {
                tracing::info!(after_ms, "display mode: the window is borderless before the first picture (LARP_BORDERLESS_FIRST)");
            } else {
                tracing::warn!(after_ms, "display mode: the window's thread took no message; the picture comes before the borderless window");
            }
        }
        !self.over
    }
}

/// Our window over the title's, and the title's; 0 without one.
static OVER: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

fn client(hwnd: HWND) -> Option<(i32, i32)> {
    let mut rect = RECT::default();
    // SAFETY: a plain query of a window of this process.
    unsafe { GetClientRect(hwnd, &mut rect) }.ok()?;
    Some((rect.right, rect.bottom)).filter(|&(w, h)| w > 0 && h > 0)
}

/// Our window over the client area of `title`, made at the first call.
pub(crate) fn own_window(title: HWND) -> Result<HWND> {
    use windows::Win32::Foundation::{E_FAIL, ERROR_TIMEOUT};
    let made = OVER[0].load(Relaxed);
    if made != 0 {
        return Ok(HWND(made as *mut _));
    }
    // (One that did not come in time may come yet: no second one.)
    static ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if ASKED.swap(true, Relaxed) {
        return Err(ERROR_TIMEOUT.to_hresult().into());
    }
    let title = title.0 as usize;
    let (sender, receiver) = std::sync::mpsc::channel();
    // On a thread of its own: this one shows pictures and takes no messages.
    std::thread::Builder::new()
        .name("larp-over".into())
        .spawn(move || {
            larp_core::stack::commit();
            let made = make_over(HWND(title as *mut _));
            let ok = made.is_ok();
            if let Ok(hwnd) = &made {
                OVER[1].store(title, Relaxed);
                OVER[0].store(hwnd.0 as usize, Relaxed);
            }
            let _ = sender.send(made.map(|h| h.0 as usize));
            if ok {
                crate::host::pump();
            }
        })
        .map_err(|_| windows::core::Error::from(E_FAIL))?;
    let hwnd = receiver.recv_timeout(Duration::from_secs(1)).map_err(|_| windows::core::Error::from(ERROR_TIMEOUT.to_hresult()))??;
    Ok(HWND(hwnd as *mut _))
}

fn make_over(title: HWND) -> Result<HWND> {
    extern "system" fn over(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if message == WM_ERASEBKGND {
            // The swap chain has all of it.
            return LRESULT(1);
        }
        // SAFETY: the default handling for our window.
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }
    let (width, height) = client(title).unwrap_or((1280, 720));
    // SAFETY: registers our class and makes a window of it.
    unsafe {
        let instance = windows::Win32::System::LibraryLoader::GetModuleHandleW(None)?;
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(over),
            hInstance: instance.into(),
            lpszClassName: w!("larp.over"),
            ..Default::default()
        };
        RegisterClassExW(&class);
        CreateWindowExW(
            WS_EX_NOPARENTNOTIFY | WS_EX_NOACTIVATE,
            w!("larp.over"),
            w!("LumeGX"),
            WS_CHILD | WS_VISIBLE | WS_DISABLED,
            0,
            0,
            width,
            height,
            Some(title),
            None,
            Some(instance.into()),
            None,
        )
    }
}

/// Our window, where the picture is in one, goes with the size of the title's. At each present.
pub(crate) fn follow() {
    let [own, title] = [0, 1].map(|i| HWND(OVER[i].load(Relaxed) as *mut _));
    if own.0.is_null() {
        return;
    }
    let Some((width, height)) = client(title) else { return };
    if client(own) != Some((width, height)) {
        let flags = SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS;
        // SAFETY: our window; its thread does it, not waited for.
        let _ = unsafe { SetWindowPos(own, Some(HWND_TOP), 0, 0, width, height, flags) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::Win32::Graphics::Dxgi::*;
    use windows::core::{HRESULT, Interface};

    const INVALID_CALL: i32 = DXGI_ERROR_INVALID_CALL.0;

    fn refuse<T>(code: i32) -> Result<T> {
        Err(HRESULT(code).into())
    }

    /// Presents every 16 ms for `ms` with `make`: the step that gave a picture, when, and
    /// each step tried with its time.
    fn play(ms: u64, helps: fn(Step) -> bool, make: impl Fn(Step, u64) -> Result<()>) -> (Option<(Step, u64)>, Vec<(Step, u64)>) {
        let start = Instant::now();
        let mut tries = Tries::new();
        let mut asked = Vec::new();
        for at in (0..ms).step_by(16) {
            let now = start + Duration::from_millis(at);
            if !tries.due(now) {
                continue;
            }
            let round = tries.round(now, helps, String::new, |step| {
                asked.push((step, at));
                make(step, at)
            });
            if let Some(((), step)) = round {
                assert!(tries.first() && tries.due(now));
                return (Some((step, at)), asked);
            }
        }
        (None, asked)
    }

    #[test]
    fn a_refused_description_gets_a_plainer_one_in_the_same_present() {
        assert_eq!(play(5000, |_| true, |_, _| Ok(())), (Some((Step::AsAsked, 0)), vec![(Step::AsAsked, 0)]));
        for step in [Step::NoTearing, Step::TwoBuffers, Step::Plain] {
            let (made, asked) = play(5000, |_| true, |s, _| if s >= step { Ok(()) } else { refuse(INVALID_CALL) });
            assert_eq!(made, Some((step, 0)), "{asked:?}");
        }
        // One that would change nothing is left out.
        let (_, asked) = play(10, |s| s == Step::Plain, |_, _| refuse(INVALID_CALL));
        assert_eq!(asked, [(Step::AsAsked, 0), (Step::Plain, 0)]);
    }

    #[test]
    fn refused_at_every_step_it_gets_a_window_of_ours_after_two_seconds() {
        for code in [INVALID_CALL, ACCESS_DENIED] {
            let (made, asked) = play(5000, |_| true, |s, _| if s == Step::OwnWindow { Ok(()) } else { refuse(code) });
            let (step, at) = made.expect("a picture");
            assert!(step == Step::OwnWindow && (2000..3100).contains(&at), "{at}");
            // Not at every present, and no other description where the window is taken.
            let rounds = asked.iter().filter(|a| a.0 == Step::AsAsked).count();
            assert!((5..8).contains(&rounds), "{asked:?}");
            assert_eq!(asked.iter().any(|a| a.0 == Step::Plain), code == INVALID_CALL);
        }
        // What passes is seen soon: as asked for, not in a window of ours.
        let (made, _) = play(5000, |_| true, |_, at| if at < 600 { refuse(ACCESS_DENIED) } else { Ok(()) });
        assert!(made.is_some_and(|(step, at)| step == Step::AsAsked && at < 800), "{made:?}");
    }

    #[test]
    fn a_lost_card_is_asked_for_no_other_description() {
        let (made, asked) = play(4000, |_| true, |_, _| refuse(LOST[1]));
        assert!(made.is_none() && asked.iter().all(|a| a.0 == Step::AsAsked) && asked.len() < 10, "{asked:?}");
    }

    /// A real window whose thread is busy for a while, as the title's is in its load: no swap chain until it
    /// covers its monitor, and nothing waits for it. (Never shown.)
    #[test]
    fn the_first_swap_chain_comes_after_the_borderless_window() {
        extern "system" fn procedure(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
            if crate::host::alt_enter(hwnd.0, message, wparam.0, lparam.0) {
                return LRESULT(0);
            }
            // SAFETY: the message as it came.
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        const BUSY: Duration = Duration::from_millis(600);
        let (send, made) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            // SAFETY: a window of this thread, which takes its messages after a while.
            unsafe {
                let made = CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, w!("STATIC"), w!("test"), WS_OVERLAPPEDWINDOW, 0, 0, 320, 200, None, None, None, None);
                if let Ok(hwnd) = &made {
                    SetWindowLongPtrW(*hwnd, GWLP_WNDPROC, procedure as *const () as isize);
                }
                let _ = send.send(made.map(|hwnd| hwnd.0 as usize).ok());
                std::thread::sleep(BUSY);
                let mut message = MSG::default();
                while GetMessageW(&mut message, None, 0, 0).as_bool() {
                    DispatchMessageW(&message);
                }
            }
        });
        let Some(hwnd) = made.recv().unwrap() else {
            eprintln!("no desktop: not tested");
            return;
        };
        let hwnd = HWND(hwnd as *mut _);
        let [_, monitor] = crate::host::window_pixels(hwnd).expect("its size");
        let (mut shape, mut asks, start) = (Shape::new(), 0, Instant::now());
        let mut longest = Duration::ZERO;
        loop {
            let called = Instant::now();
            let awaited = shape.awaited(hwnd, called, || {
                asks += 1;
                crate::host::post_borderless(hwnd)
            });
            longest = longest.max(called.elapsed());
            if !awaited {
                break;
            }
            assert!(crate::host::window_pixels(hwnd).unwrap()[0] != monitor || start.elapsed() >= BUSY / 2);
            assert!(start.elapsed() < SHAPE_MOST, "never changed");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(start.elapsed() >= BUSY / 2 && longest < BUSY / 4, "{:?}, longest call {longest:?}", start.elapsed());
        assert_eq!((asks, shape.asked(hwnd)), (1, true));
        let [client, _] = crate::host::window_pixels(hwnd).unwrap();
        assert!(client[0] == monitor[0] && client[1].abs_diff(monitor[1]) <= 1, "{client:?} on {monitor:?}");
        assert!(!shape.awaited(hwnd, Instant::now(), || unreachable!("asked once")));
        crate::host::forget_borderless(hwnd);
        // SAFETY: ends the thread's loop.
        unsafe { PostMessageW(Some(hwnd), WM_QUIT, WPARAM(0), LPARAM(0)) }.unwrap();
        thread.join().unwrap();
    }

    #[test]
    fn the_window_changes_first_only_where_the_hang_was_seen() {
        let cases = [(false, false), (false, true), (true, false), (true, true)];
        assert_eq!(cases.map(|(amd, own)| shape_first(None, amd, own)), [false, false, false, true]);
        assert_eq!(cases.map(|(amd, own)| shape_first(Some(""), amd, own)), [false, false, false, true]);
        assert!(cases.iter().all(|&(amd, own)| shape_first(Some(" 1 "), amd, own) && !shape_first(Some("0"), amd, own)));
    }

    #[test]
    fn a_window_that_takes_no_message_holds_the_picture_back_for_ten_seconds_at_most() {
        let (one, two) = (HWND(8 as *mut _), HWND(16 as *mut _));
        let (start, mut shape) = (Instant::now(), Shape::new());
        let at = |s: u64| start + Duration::from_secs(s);
        assert!(shape.awaited(one, at(0), || true));
        // The title makes itself another window: that one is asked, in the same time.
        assert!(shape.awaited(two, at(6), || true) && !shape.asked(one));
        assert!(!shape.awaited(two, at(10), || unreachable!()));
        assert!(!shape.awaited(one, at(11), || unreachable!()), "once a run");
        assert!(!Shape::new().awaited(one, at(0), || false), "not to be asked");
    }

    /// Windows' own answers, on its software adapter: what each refusal says, and that a
    /// window whose swap chain another holds shows a picture through one of ours. (Needs a
    /// desktop; the windows lie outside of it.)
    #[test]
    fn what_windows_refuses_and_what_helps() {
        let _one = crate::softdevice::one();
        // SAFETY: plain creations on the software adapter, for windows of this thread.
        unsafe {
            let window = || {
                CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, w!("STATIC"), w!("test"), WS_POPUP, -3000, 0, 320, 200, None, None, None, None)
            };
            let Ok(title) = window() else {
                eprintln!("no desktop: not tested");
                return;
            };
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
            let adapter: IDXGIAdapter = factory.EnumWarpAdapter().expect("the software adapter");
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device");
            let device = device.expect("a device");
            let queue = D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() };
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&queue).expect("a queue");
            let plain = DXGI_SWAP_CHAIN_DESC1 {
                Width: 320,
                Height: 200,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                ..Default::default()
            };
            let make = |hwnd: HWND, desc: &DXGI_SWAP_CHAIN_DESC1| {
                factory.CreateSwapChainForHwnd(&queue, hwnd, desc, None, None)?.cast::<IDXGISwapChain3>()
            };
            let code = |made: Result<IDXGISwapChain3>| made.err().map(|e| e.code().0);
            // The description, and no window.
            for wrong in [
                DXGI_SWAP_CHAIN_DESC1 { BufferCount: 17, ..plain },
                DXGI_SWAP_CHAIN_DESC1 { Format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, ..plain },
            ] {
                assert_eq!(code(make(title, &wrong)), Some(INVALID_CALL));
            }
            assert_eq!(code(make(HWND(std::ptr::null_mut()), &plain)), Some(INVALID_CALL));
            // A buffer count and a format refused leave a swap chain as it was.
            let theirs = make(title, &plain).expect("theirs");
            for (count, format) in [(17, plain.Format), (2, DXGI_FORMAT_R32G32B32A32_FLOAT)] {
                let refused = theirs.ResizeBuffers(count, 320, 200, format, DXGI_SWAP_CHAIN_FLAG(0));
                assert!(refused.is_err());
                theirs.GetBuffer::<ID3D12Resource>(theirs.GetCurrentBackBufferIndex()).expect("a buffer");
                theirs.Present(0, DXGI_PRESENT(0)).ok().expect("presented");
            }
            // The window is taken: the whole way to a picture.
            let start = Instant::now();
            let mut tries = Tries::new();
            let mut own = None;
            for at in (0..4000).step_by(16) {
                let now = start + Duration::from_millis(at);
                if tries.due(now)
                    && let Some(made) = tries.round(now, |_| true, crate::guests::names, |step| {
                        assert!(matches!(step, Step::AsAsked | Step::OwnWindow));
                        make(if step == Step::OwnWindow { own_window(title)? } else { title }, &plain)
                    })
                {
                    own = Some(made);
                    break;
                }
            }
            let (ours, step) = own.expect("a picture");
            assert_eq!(step, Step::OwnWindow);
            ours.Present(0, DXGI_PRESENT(0)).ok().expect("presented");
            let over = own_window(title).unwrap();
            assert_eq!((GetParent(over).unwrap(), client(over)), (title, client(title)));
            assert!(GetWindowLongPtrW(over, GWL_STYLE) as u32 & WS_DISABLED.0 != 0, "input goes to the title");
            // It goes with the title's window.
            SetWindowPos(title, None, -3000, 0, 400, 300, SWP_NOACTIVATE | SWP_NOZORDER).unwrap();
            follow();
            let until = Instant::now() + Duration::from_secs(5);
            while client(over) != Some((400, 300)) && Instant::now() < until {
                let mut message = MSG::default();
                let _ = PeekMessageW(&mut message, None, 0, 0, PM_REMOVE);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(client(over), Some((400, 300)));
            drop((ours, theirs));
            let _ = DestroyWindow(title);
            OVER.iter().for_each(|w| w.store(0, Relaxed));
        }
    }

    /// The title's window on a thread of its own (`LARP_MOUSE_THREAD`): presents, new buffer sizes, and
    /// the window's size and frame changed meanwhile, with the thread that asked for the window standing still.
    #[test]
    fn a_window_with_a_thread_of_its_own_changes_while_another_thread_presents() {
        extern "system" fn changes(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
            // SAFETY: the window's own thread.
            unsafe {
                if message == WM_APP {
                    let (style, wide) = if wparam.0 % 2 == 0 { (WS_POPUP, 400) } else { (WS_OVERLAPPEDWINDOW, 320) };
                    SetWindowLongPtrW(hwnd, GWL_STYLE, (style | WS_VISIBLE).0 as isize);
                    let _ = SetWindowPos(hwnd, None, -3000, 0, wide, 300, SWP_NOACTIVATE | SWP_NOZORDER | SWP_FRAMECHANGED);
                    CHANGED.fetch_add(1, Relaxed);
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, message, wparam, lparam)
            }
        }
        static CHANGED: AtomicUsize = AtomicUsize::new(0);
        let _one = crate::softdevice::one();
        let (made, window) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // SAFETY: a window of this thread and its loop.
            unsafe {
                let ex = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
                let hwnd = CreateWindowExW(ex, w!("STATIC"), w!("test"), WS_POPUP | WS_VISIBLE, -3000, 0, 320, 200, None, None, None, None);
                if let Ok(hwnd) = hwnd {
                    SetWindowLongPtrW(hwnd, GWLP_WNDPROC, changes as *const () as isize);
                }
                let _ = made.send(hwnd.map_or(0, |hwnd| hwnd.0 as usize));
                crate::host::pump();
            }
        });
        let hwnd = window.recv().unwrap();
        if hwnd == 0 {
            eprintln!("no desktop: not tested");
            return;
        }
        let (done, presented) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // SAFETY: plain creations on the software adapter; no buffer is held at a resize.
            unsafe {
                let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
                let adapter: IDXGIAdapter = factory.EnumWarpAdapter().expect("the software adapter");
                let mut device: Option<ID3D12Device> = None;
                D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device");
                let queue = D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() };
                let queue: ID3D12CommandQueue = device.expect("a device").CreateCommandQueue(&queue).expect("a queue");
                let desc = DXGI_SWAP_CHAIN_DESC1 {
                    Width: 320,
                    Height: 200,
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                    BufferCount: 2,
                    SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                    ..Default::default()
                };
                let hwnd = HWND(hwnd as *mut _);
                let chain = factory.CreateSwapChainForHwnd(&queue, hwnd, &desc, None, None).expect("a swap chain");
                factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER).expect("no Alt+Enter");
                for n in 0..60u32 {
                    PostMessageW(Some(hwnd), WM_APP, WPARAM(n as usize), LPARAM(0)).expect("asked");
                    chain.Present(0, DXGI_PRESENT(0)).ok().expect("presented");
                    if n % 6 == 5 {
                        chain.ResizeBuffers(2, 320 + n, 200, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0)).expect("another size");
                    }
                }
                drop(chain);
                let _ = done.send(());
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        });
        // This thread waits as the title's may: nobody needs it.
        presented.recv_timeout(Duration::from_secs(30)).expect("the present and the window do not wait for each other");
        // (The changes were posted, and 60 pictures on the software device can be quicker than they: each is still made.)
        let asked = std::time::Instant::now();
        while CHANGED.load(Relaxed) < 60 && asked.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(CHANGED.load(Relaxed), 60);
    }
}
