//! The mouse of the title's window, as RDR2 on a PC takes it (read in its code, 2026-12-24; its
//! `rage::ioMouse`). The one place that asks Windows for raw input, reads it, keeps the pointer in
//! the window and hides it; `mouse` and `mnk` say when.
//!
//! - Raw input is asked for, for the generic mouse, without flags and in the name of a window of
//!   its own thread ([`reader`]; `LARP_MOUSE_THREAD=0`: of the window that has the mouse, whose
//!   thread is the title's and takes messages about once a frame). Windows sends a process's raw mouse to one window, the last that asked:
//!   a plugin or an overlay in our process can take it, or let it go for everybody. So the
//!   registration is looked at while the game has the mouse, and taken back ([`Watch`]).
//! - While the game has the mouse the pointer is hidden and kept to the window's whole client
//!   area. It is not moved: a mouse that gives motion gives it at a side too, and one that gives
//!   positions (`positions`) needs the way.
//! - Refused by Windows, or lost for good, the motion is that of the pointer's messages: its place
//!   less the last one. Away from the middle of the window it is put back there, where that works.

use std::sync::{LazyLock, Mutex, Once, PoisonError};
use super::mouse::Free;
use super::super::windowthread;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::UI::WindowsAndMessaging as wm;

/// `LARP_MOUSE_WATCH`: on; `0` asks for raw input once in a run, for whichever window of ours has
/// the focus, and never looks again.
fn watched() -> bool {
    static ON: LazyLock<bool> = LazyLock::new(|| larp_core::switch::on_or("LARP_MOUSE_WATCH", true));
    *ON
}

/// `LARP_MOUSE_THREAD`: on; `0` reads the mouse on the thread of the title's window, as up to 1.0.17, and
/// `window` moves that window to a thread of ours, which then reads the mouse ([`windowthread`]).
/// Without the looks at the registration (`LARP_MOUSE_WATCH=0`) it is read there too.
fn threaded() -> bool {
    watched() && windowthread::by() == windowthread::By::Reader
}

/// The window of [`reader`] is there.
static READS: AtomicBool = AtomicBool::new(false);

/// Whether a thread that does nothing else reads the mouse: motion is there as it comes, also in a hitch.
pub(crate) fn as_it_comes() -> bool {
    READS.load(Relaxed) || windowthread::on()
}

/// The window raw input is asked for in the name of: a message window whose thread does nothing
/// else, above the title's threads. So each report is read when it comes, and not when the title's
/// thread next looks at its messages: some frames then had no motion and the next ones that of two,
/// and thousands of reports a second took that thread's time. Without flags Windows sends it the
/// mouse while a window of this process is in front, as SDL's raw input thread has it.
/// 0: there is none.
fn reader() -> usize {
    static WINDOW: LazyLock<usize> = LazyLock::new(|| {
        let window = read_on_a_thread(|lparam| super::mouse::on_raw(lparam));
        if window == 0 {
            tracing::warn!("mouse: no thread of its own to read it: the title's window gets its raw input");
        } else {
            READS.store(true, Relaxed);
            larp_gpu::inputage::mouse_as_it_comes(true);
            tracing::info!("mouse: read on a thread of its own (LARP_MOUSE_THREAD)");
        }
        window
    });
    *WINDOW
}

/// Makes a message window with a thread that hands the `lparam` of each `WM_INPUT` to `read`; 0 if
/// it could not.
fn read_on_a_thread(read: impl Fn(isize) + Send + 'static) -> usize {
    let (sender, receiver) = std::sync::mpsc::channel();
    let thread = std::thread::Builder::new().name("larp-mouse".into()).spawn(move || {
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let null = std::ptr::null_mut;
        // SAFETY: a window without a picture, of a class Windows has.
        let window = unsafe {
            wm::CreateWindowExW(0, class.as_ptr(), std::ptr::null(), 0, 0, 0, 0, 0, wm::HWND_MESSAGE, null(), null(), std::ptr::null())
        };
        let _ = sender.send(window as usize);
        if window.is_null() {
            return;
        }
        super::host::above_the_title("the mouse's thread");
        let mut message = wm::MSG::default();
        // SAFETY: the standard message loop of this thread. The default handling of a `WM_INPUT`,
        // which frees its data, comes with the dispatch.
        unsafe {
            while wm::GetMessageW(&mut message, null(), 0, 0) > 0 {
                if message.message == wm::WM_INPUT {
                    // (A panic must not end the thread: the mouse would be gone for good.)
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read(message.lParam)));
                }
                wm::DispatchMessageW(&message);
            }
        }
    });
    if thread.is_err() {
        return 0;
    }
    receiver.recv().unwrap_or(0)
}

/// In whose name raw input is asked for while `hwnd` has the mouse.
fn target(hwnd: HWND) -> usize {
    if hwnd.is_null() || !threaded() {
        return hwnd as usize;
    }
    match reader() {
        0 => hwnd as usize,
        reader => reader,
    }
}

/// How often the registration is looked at while the game has the mouse, and how long without a
/// raw event a click is suspect.
const EACH_US: u64 = 1_000_000;
/// How often in a row it is taken back before it is left to whoever keeps taking it.
const TRIES: u8 = 3;

/// Where Windows sends this process's raw mouse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seen {
    Ours,
    /// To the window with the keyboard's focus.
    Focus,
    /// To another window of this process.
    Other(usize),
    /// Nobody has asked for it, or who did has let it go or is gone.
    Nobody,
    /// Windows did not say.
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Keep,
    Take,
    Leave,
}

/// What the looks at the registration found so far.
#[derive(Default)]
struct Book {
    /// The window it was asked for in the name of.
    window: usize,
    tries: u8,
    /// The last look found it ours.
    settled: bool,
    /// It was left to another window.
    left: bool,
}

impl Book {
    /// What to do after a look; `click`: a click came without a raw event, so that one that goes by
    /// the focus does not reach us either. Two looks in a row that find it ours forget the tries.
    fn step(&mut self, seen: Seen, click: bool) -> Act {
        if matches!(seen, Seen::Ours | Seen::Unknown) || seen == Seen::Focus && !click {
            if std::mem::replace(&mut self.settled, true) {
                self.tries = 0;
            }
            return Act::Keep;
        }
        self.settled = false;
        // Whoever it was left to has done with it.
        if seen == Seen::Nobody && std::mem::take(&mut self.left) {
            self.tries = 0;
        }
        if self.tries < TRIES {
            self.tries += 1;
            return Act::Take;
        }
        self.left |= matches!(seen, Seen::Other(_));
        Act::Leave
    }

    fn forget(&mut self) {
        (self.tries, self.left) = (0, false);
    }
}

/// The looks at who gets the raw mouse. That it is looked at each second and taken back a few times
/// is after Mandy (32bb95077), that it is taken back once the taker is gone after VODKA
/// (mouselook.rs); see NOTICE. The code is our own.
struct Watch {
    book: Mutex<Book>,
    looked: AtomicU64,
    /// When the last raw event of a mouse came.
    raw: AtomicU64,
    /// The pointer's messages are read in place of raw input.
    messages: AtomicBool,
    /// The pointer's places in those messages.
    pointer: Mutex<Pointer>,
    /// The messages have turned the camera, and the log says so.
    said: AtomicBool,
}

static WATCH: Watch = Watch::new();

impl Watch {
    const fn new() -> Self {
        Self {
            book: Mutex::new(Book { window: 0, tries: 0, settled: false, left: false }),
            looked: AtomicU64::new(0),
            raw: AtomicU64::new(0),
            messages: AtomicBool::new(false),
            pointer: Mutex::new(Pointer::NEW),
            said: AtomicBool::new(false),
        }
    }

    fn book(&self) -> std::sync::MutexGuard<'_, Book> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn read_messages(&self, on: bool) {
        if self.messages.swap(on, Relaxed) != on {
            self.anew();
        }
        if !on {
            self.said.store(false, Relaxed);
        }
    }

    /// The next place of the mouse is no motion, in raw input as in the messages: it may have gone
    /// anywhere since the last.
    fn anew(&self) {
        *self.pointer.lock().unwrap_or_else(PoisonError::into_inner) = Pointer::NEW;
        super::positions::forget();
    }

    /// The mouse is `hwnd`'s: raw input is asked for in its name, if it is not yet.
    fn give(&self, hwnd: usize) {
        let mut book = self.book();
        if hwnd == 0 || book.window == hwnd {
            return;
        }
        let (before, had) = (seen(hwnd), book.window);
        *book = Book { window: hwnd, ..Default::default() };
        self.anew();
        let given = register(hwnd);
        self.read_messages(!given);
        if !given {
            say_refused();
        } else if let Seen::Other(other) = before
            && other != had
            && may_say()
        {
            tracing::info!("mouse: raw input asked for; until now it went to {}", whose(other));
        } else if may_say() {
            tracing::info!("mouse: raw input asked for");
        }
    }

    /// Looks whether raw input still comes to `hwnd`, which has the mouse, and takes it back.
    fn check(&self, hwnd: usize, click: bool) {
        self.give(hwnd);
        self.looked.store(super::now(), Relaxed);
        let mut book = self.book();
        let seen = seen(hwnd);
        match book.step(seen, click) {
            Act::Keep if click => self.read_messages(true),
            Act::Keep => {}
            Act::Take => {
                // (Before it is asked for: no raw event comes yet.)
                self.anew();
                let taken = register(hwnd);
                self.read_messages(!taken);
                if !taken {
                    say_refused();
                } else if may_say() {
                    let whose = match seen {
                        Seen::Other(other) => format!("another part of this process took it: {}", whose(other)),
                        Seen::Focus => "it went by the focus, which our window has not".to_owned(),
                        _ => "another part of this process let it go for everybody".to_owned(),
                    };
                    tracing::warn!("mouse: raw input did not come to the game's window any more ({whose}); taken back, {} of {TRIES}", book.tries);
                }
            }
            Act::Leave => {
                if !self.messages.load(Relaxed) && may_say() {
                    let whose = if let Seen::Other(other) = seen { whose(other) } else { "nobody, it is let go each time".to_owned() };
                    tracing::warn!("mouse: raw input is lost each time it is taken back, and left to {whose}; the pointer's messages are read");
                }
                self.read_messages(true);
            }
        }
    }

    /// A raw event of a mouse came to the window that has it.
    fn raw(&self, now: u64) {
        self.raw.store(now.max(1), Relaxed);
        if self.messages.load(Relaxed) {
            let said = self.said.load(Relaxed);
            self.read_messages(false);
            if said && may_say() {
                tracing::info!("mouse: raw input comes again, the pointer's messages are left");
            }
        }
    }

    /// Whether a click now came without the raw event it is made of.
    fn suspect(&self, now: u64) -> bool {
        !self.messages.load(Relaxed) && now.saturating_sub(self.raw.load(Relaxed)) >= EACH_US
    }

    fn due(&self, now: u64) -> bool {
        now.saturating_sub(self.looked.load(Relaxed)) >= EACH_US
    }
}

/// Some lines a run: two programs that take the mouse from each other would fill the log.
fn may_say() -> bool {
    static SAID: AtomicU32 = AtomicU32::new(0);
    SAID.fetch_add(1, Relaxed) < 40
}

fn say_refused() {
    let error = std::io::Error::last_os_error();
    if may_say() {
        tracing::warn!(%error, "mouse: raw input refused: the pointer's messages are read instead");
    }
}

/// Asks for the mouse's raw input for `hwnd`; 0: for the window with the focus.
fn register(hwnd: usize) -> bool {
    use windows_sys::Win32::UI::Input::{RAWINPUTDEVICE, RegisterRawInputDevices};
    let mouse = RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x02, dwFlags: 0, hwndTarget: hwnd as HWND };
    // SAFETY: one valid entry.
    unsafe { RegisterRawInputDevices(&mouse, 1, size_of::<RAWINPUTDEVICE>() as u32) != 0 }
}

fn seen(hwnd: usize) -> Seen {
    use windows_sys::Win32::UI::Input::{GetRegisteredRawInputDevices, RAWINPUTDEVICE};
    let mut devices = [RAWINPUTDEVICE::default(); 64];
    let mut count = devices.len() as u32;
    // SAFETY: room for `count` entries of the size given.
    let got = unsafe { GetRegisteredRawInputDevices(devices.as_mut_ptr(), &mut count, size_of::<RAWINPUTDEVICE>() as u32) };
    // (`u32::MAX` where it failed.)
    let Some(devices) = devices.get(..got as usize) else { return Seen::Unknown };
    match devices.iter().find(|d| (d.usUsagePage, d.usUsage) == (0x01, 0x02)).map(|d| d.hwndTarget as usize) {
        None => Seen::Nobody,
        Some(0) => Seen::Focus,
        Some(target) if target == hwnd => Seen::Ours,
        // SAFETY: a plain query; a window that is gone fails it.
        Some(target) if unsafe { wm::IsWindow(target as HWND) } == 0 => Seen::Nobody,
        Some(target) => Seen::Other(target),
    }
}

/// A window of this process for the log: its class, the module its messages go to, the one it
/// was made for and the one whose thread it is (which tells most: many are of a class of Windows' own).
fn whose(hwnd: usize) -> String {
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW, GetModuleHandleExW,
    };
    let module = |at: isize| {
        let mut module = std::ptr::null_mut();
        let mut path = [0u16; 512];
        let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        // SAFETY: the address is only looked up; a local buffer of the length given.
        let len = unsafe {
            if at == 0 || GetModuleHandleExW(flags, at as *const u16, &mut module) == 0 {
                return "?".to_owned();
            }
            GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32)
        };
        let path = String::from_utf16_lossy(&path[..(len as usize).min(path.len())]);
        path.rsplit(['\\', '/']).next().unwrap_or_default().to_owned()
    };
    let mut class = [0u16; 128];
    // SAFETY: plain queries of a window, which fail where it is gone; none sends it a message.
    let (len, procedure, maker) = unsafe {
        let len = wm::GetClassNameW(hwnd as HWND, class.as_mut_ptr(), class.len() as i32);
        (len, wm::GetWindowLongPtrW(hwnd as HWND, wm::GWLP_WNDPROC), wm::GetWindowLongPtrW(hwnd as HWND, wm::GWLP_HINSTANCE))
    };
    let class = String::from_utf16_lossy(&class[..len.max(0) as usize]);
    let thread = module(thread_start(hwnd) as isize);
    format!("window {hwnd:#x}, class \"{class}\", of a thread of {thread}, procedure in {}, made for {}", module(procedure), module(maker))
}

/// Where the thread of a window began; 0: not known.
fn thread_start(hwnd: usize) -> usize {
    use windows_sys::Wdk::System::Threading::{NtQueryInformationThread, ThreadQuerySetWin32StartAddress};
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenThread, THREAD_QUERY_INFORMATION};
    let mut start = 0usize;
    // SAFETY: plain queries; the handle is closed, and one pointer-sized address is written.
    unsafe {
        let thread = OpenThread(THREAD_QUERY_INFORMATION, 0, wm::GetWindowThreadProcessId(hwnd as HWND, std::ptr::null_mut()));
        if thread.is_null() {
            return 0;
        }
        let size = size_of::<usize>() as u32;
        let status = NtQueryInformationThread(thread, ThreadQuerySetWin32StartAddress, (&raw mut start).cast(), size, std::ptr::null_mut());
        CloseHandle(thread);
        if status == 0 { start } else { 0 }
    }
}

/// The mouse is to be `hwnd`'s: raw input is asked for.
pub(crate) fn give(hwnd: HWND) {
    if cfg!(test) {
        return;
    }
    if watched() {
        return WATCH.give(target(hwnd));
    }
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        if register(0) {
            tracing::info!("mouse: raw input asked for, once (LARP_MOUSE_WATCH=0)");
        } else {
            say_refused();
            WATCH.read_messages(true);
        }
    });
}

/// The game takes the mouse in `hwnd`.
pub(super) fn taken(hwnd: HWND) {
    give(hwnd);
    WATCH.anew();
    if !cfg!(test) && watched() {
        WATCH.check(target(hwnd), false);
    }
}

/// At each poll while the game has the mouse in `hwnd`: once a second a look at the registration.
pub(super) fn look(hwnd: HWND) {
    if !cfg!(test) && watched() && !hwnd.is_null() && WATCH.due(super::now()) {
        WATCH.check(target(hwnd), false);
    }
}

/// The window is no longer in front: at the return raw input may be taken back anew.
pub(super) fn left_front() {
    WATCH.book().forget();
}

/// A click of the captured mouse. One without a raw event in the last second: raw input goes elsewhere.
fn click(hwnd: HWND) {
    if cfg!(test) || !watched() || !WATCH.suspect(super::now()) {
        return;
    }
    // Touch and pen click without a mouse (the signature Windows gives their messages).
    // SAFETY: a plain query of this thread's last message.
    if unsafe { wm::GetMessageExtraInfo() } as u32 & 0xFFFF_FF00 != 0xFF51_5700 {
        WATCH.check(target(hwnd), true);
    }
}

/// What came to the window, whoever had the mouse: raw events, moves and clicks; and of the raw
/// events those left out, by reason.
pub(super) static CAME: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
pub(super) static LEFT_OUT: [AtomicU32; Free::ALL.len()] = [const { AtomicU32::new(0) }; Free::ALL.len()];

/// A message of the window; `free`: why the game does not have the mouse.
pub(crate) fn came(hwnd: HWND, message: u32, free: Option<Free>) {
    let kind = match message {
        wm::WM_INPUT => 0,
        wm::WM_MOUSEMOVE => 1,
        wm::WM_LBUTTONDOWN | wm::WM_RBUTTONDOWN | wm::WM_MBUTTONDOWN | wm::WM_XBUTTONDOWN => 2,
        _ => return,
    };
    CAME[kind].fetch_add(1, Relaxed);
    if kind == 2 && free.is_none() {
        click(hwnd);
    }
    if let Some(n) = free.filter(|_| kind == 0).and_then(|free| Free::ALL.iter().position(|f| *f == free)) {
        LEFT_OUT[n].fetch_add(1, Relaxed);
    }
}

/// The motion in a `WM_INPUT`; none for other devices, nor for a click of a mouse that gives positions.
pub(super) fn read(lparam: isize) -> Option<(i32, i32)> {
    use windows_sys::Win32::UI::Input::{GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTHEADER, RID_INPUT, RIM_TYPEMOUSE};
    let mut raw = std::mem::MaybeUninit::<RAWINPUT>::zeroed();
    let mut size = size_of::<RAWINPUT>() as u32;
    let head = size_of::<RAWINPUTHEADER>() as u32;
    // SAFETY: a buffer of the size given; zeroes are a valid `RAWINPUT`.
    let (got, raw) = unsafe {
        let got = GetRawInputData(lparam as HRAWINPUT, RID_INPUT, raw.as_mut_ptr().cast(), &mut size, head);
        (got, raw.assume_init())
    };
    if got == u32::MAX || got < head || raw.header.dwType != RIM_TYPEMOUSE {
        return None;
    }
    WATCH.raw(super::now());
    // SAFETY: a mouse's data.
    super::positions::motion(unsafe { &raw.data.mouse })
}

/// How long the message the window's thread took last had lain in Windows' queue, in microseconds.
/// Windows' clock for it goes in steps of 16 ms: right over many, not for one.
pub(crate) fn waited() -> u64 {
    // SAFETY: plain queries.
    let ms = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount().wrapping_sub(wm::GetMessageTime() as u32) };
    // (A message of this very moment may be stamped ahead.)
    if ms > i32::MAX as u32 { 0 } else { u64::from(ms) * 1000 }
}

/// Where raw input was refused or lost: the motion in a `WM_MOUSEMOVE` of the captured mouse.
pub(super) fn by_message(hwnd: HWND, lparam: isize) -> Option<(i32, i32)> {
    if !WATCH.messages.load(Relaxed) {
        return None;
    }
    keep(hwnd, false);
    let area = client(hwnd)?;
    let middle = ((area.left + area.right) / 2, (area.top + area.bottom) / 2);
    let reach = ((area.right - area.left) / 4, (area.bottom - area.top) / 4);
    let mut at = POINT { x: i32::from(lparam as i16), y: i32::from((lparam >> 16) as i16) };
    // SAFETY: a plain call with a local point.
    unsafe { ClientToScreen(hwnd, &mut at) };
    let by = {
        let mut pointer = WATCH.pointer.lock().unwrap_or_else(PoisonError::into_inner);
        let by = pointer.moved((at.x, at.y));
        // SAFETY: a plain call.
        if pointer.far(middle, reach) && unsafe { wm::SetCursorPos(middle.0, middle.1) } != 0 {
            pointer.put(middle);
        }
        by
    };
    if by == (0, 0) {
        return None;
    }
    if !WATCH.said.swap(true, Relaxed) && may_say() {
        tracing::warn!("mouse: no raw input comes to the game's window: the pointer's messages turn the camera");
    }
    Some(by)
}

/// The pointer's place, followed through its messages. Putting it in the middle does not hold over
/// remote desktop: Windows says it is there, and the next message has the place the other PC's
/// pointer never left. So what counts is the last place, and after a put the nearer of the two.
struct Pointer {
    last: Option<(i32, i32)>,
    /// Where it was before it was put in the middle, until a message shows which of the two holds.
    before: Option<(i32, i32)>,
    /// Puts in a row that did not hold.
    vain: u8,
}

impl Pointer {
    const NEW: Self = Self { last: None, before: None, vain: 0 };
    /// So many puts in vain and it is put no more: it stops at the side of the window, and the view with it.
    const VAIN: u8 = 3;

    /// The motion to `at`: none for the first place.
    fn moved(&mut self, at: (i32, i32)) -> (i32, i32) {
        let mut from = self.last.unwrap_or(at);
        if at != from
            && let Some(before) = self.before.take()
        {
            let way = |to: (i32, i32)| (at.0 - to.0).unsigned_abs() + (at.1 - to.1).unsigned_abs();
            if way(before) < way(from) {
                self.vain += 1;
                from = before;
            } else {
                self.vain = 0;
            }
        }
        self.last = Some(at);
        (at.0 - from.0, at.1 - from.1)
    }

    /// Whether it is to be put in the middle: more than `reach` away.
    fn far(&self, middle: (i32, i32), reach: (i32, i32)) -> bool {
        self.vain < Self::VAIN && self.last.is_some_and(|at| (at.0 - middle.0).abs() > reach.0 || (at.1 - middle.1).abs() > reach.1)
    }

    fn put(&mut self, middle: (i32, i32)) {
        self.before = self.last.replace(middle);
    }
}

/// The window's client area on the screen; none for a minimized window.
fn client(hwnd: HWND) -> Option<RECT> {
    let mut area = RECT::default();
    let (mut from, mut to) = (POINT { x: 0, y: 0 }, POINT { x: 0, y: 0 });
    // SAFETY: plain calls with local out values.
    unsafe {
        if wm::GetClientRect(hwnd, &mut area) == 0 || area.right <= 0 || area.bottom <= 0 {
            return None;
        }
        (to.x, to.y) = (area.right, area.bottom);
        if ClientToScreen(hwnd, &mut from) == 0 || ClientToScreen(hwnd, &mut to) == 0 {
            return None;
        }
    }
    Some(RECT { left: from.x, top: from.y, right: to.x, bottom: to.y })
}

/// The part of `area` on the desktop: Windows cuts a clip to it.
fn on_desktop(area: RECT, desktop: RECT) -> RECT {
    RECT {
        left: area.left.max(desktop.left),
        top: area.top.max(desktop.top),
        right: area.right.min(desktop.right),
        bottom: area.bottom.min(desktop.bottom),
    }
}

/// When the clip was last looked at (µs, `super::now`), and how often it is at most.
static LOOKED: AtomicU64 = AtomicU64::new(0);
const LOOK_US: u64 = 50_000;

/// Keeps the pointer to the window's client area while the window is in front. Windows drops the
/// clip whenever another window takes the front even for a moment (a notification, an overlay, a
/// launcher), or the window moves or changes its size: so also with each motion, but at most every
/// [`LOOK_US`] unless `now`.
pub(super) fn keep(hwnd: HWND, now: bool) {
    let time = super::now();
    if !now && time.saturating_sub(LOOKED.load(Relaxed)) < LOOK_US {
        return;
    }
    LOOKED.store(time, Relaxed);
    let Some(area) = client(hwnd) else { return };
    // SAFETY: plain calls with local values.
    unsafe {
        if wm::GetForegroundWindow() != hwnd {
            return;
        }
        let [left, top, width, height] =
            [wm::SM_XVIRTUALSCREEN, wm::SM_YVIRTUALSCREEN, wm::SM_CXVIRTUALSCREEN, wm::SM_CYVIRTUALSCREEN].map(|n| wm::GetSystemMetrics(n));
        let area = on_desktop(area, RECT { left, top, right: left + width, bottom: top + height });
        let mut clip = RECT::default();
        let of = |r: &RECT| (r.left, r.top, r.right, r.bottom);
        if wm::GetClipCursor(&mut clip) == 0 || of(&clip) != of(&area) {
            wm::ClipCursor(&area);
        }
    }
}

/// Lets the pointer go where it will.
pub(super) fn free() {
    // SAFETY: a plain call.
    unsafe { wm::ClipCursor(std::ptr::null()) };
}

/// Hides or shows the pointer over the windows of this thread, whose count Windows keeps.
pub(crate) fn show(shown: bool) {
    thread_local!(static SHOWN: std::cell::Cell<bool> = const { std::cell::Cell::new(true) });
    if SHOWN.replace(shown) == shown {
        return;
    }
    // SAFETY: plain calls.
    unsafe {
        if shown {
            while wm::ShowCursor(1) < 0 {}
        } else {
            while wm::ShowCursor(0) >= 0 {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_keeps_taking_the_mouse_is_left_with_it() {
        use {Act::*, Seen::*};
        let mut book = Book::default();
        let mut steps = |seen: &[Seen]| seen.iter().map(|s| book.step(*s, false)).collect::<Vec<_>>();
        assert_eq!(steps(&[Ours, Unknown, Focus]), [Keep; 3]);
        // Lost now and then: always taken back.
        for _ in 0..5 {
            assert_eq!(steps(&[Other(7), Ours, Ours]), [Take, Keep, Keep]);
        }
        // Lost at each look, or at each second one: three times, then no more.
        assert_eq!(steps(&[Other(7), Ours, Other(7), Other(7), Other(7), Other(7)]), [Take, Keep, Take, Take, Leave, Leave]);
        // The taker has let it go: taken back.
        assert_eq!(steps(&[Nobody, Ours, Ours]), [Take, Keep, Keep]);
        // Let go again and again, by nobody that has it: three times too.
        assert_eq!(steps(&[Nobody, Nobody, Nobody, Nobody, Nobody]), [Take, Take, Take, Leave, Leave]);
        // The window left the front and came back.
        book.forget();
        assert_eq!(book.step(Nobody, false), Take);
        // By the focus it comes to us, but not where a click came without it.
        assert_eq!((Book::default().step(Focus, false), Book::default().step(Focus, true)), (Keep, Take));
    }

    /// A hand's way through the messages, of a window 1600 by 900 about (800, 450); `holds`: whether
    /// the pointer stays where it is put. Windows' own message of the put comes in either case.
    fn turned(way: &[(i32, i32)], holds: bool) -> (Vec<(i32, i32)>, u32) {
        let (middle, mut pointer, mut puts) = ((800, 450), Pointer::NEW, 0);
        let mut at = (700, 400);
        let mut by = vec![pointer.moved(at)];
        for step in way {
            at = (at.0 + step.0, at.1 + step.1);
            by.push(pointer.moved(at));
            if pointer.far(middle, (400, 225)) {
                puts += 1;
                pointer.put(middle);
                assert_eq!(pointer.moved(middle), (0, 0));
                if holds {
                    at = middle;
                }
            }
        }
        (by, puts)
    }

    #[test]
    fn the_view_turns_as_far_as_the_pointer_goes_whether_or_not_it_can_be_put_back() {
        // Right for long, then small steps where it is, then back.
        let way: Vec<_> = [(30, 0); 30].into_iter().chain([(2, -1); 20]).chain([(-25, 4); 30]).collect();
        for holds in [true, false] {
            let (by, puts) = turned(&way, holds);
            assert_eq!(by[0], (0, 0), "no motion to where it is found");
            assert_eq!(by[1..], way, "holds: {holds}");
            // (Twice at the right and once at the left; or three times in vain and no more.)
            assert_eq!(puts, 3, "holds: {holds}");
        }
        // One late message from before a put does not end the puts.
        let mut pointer = Pointer { last: Some((1300, 450)), ..Pointer::NEW };
        pointer.put((800, 450));
        assert_eq!((pointer.moved((1310, 450)), pointer.vain), ((10, 0), 1));
        pointer.put((800, 450));
        assert_eq!((pointer.moved((805, 450)), pointer.vain), ((5, 0), 0));
    }

    #[test]
    fn a_thread_of_its_own_reads_what_comes_to_its_window() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let window = read_on_a_thread(move |lparam| {
            let _ = sender.send((lparam, std::thread::current().name().map(str::to_owned)));
            assert_ne!(lparam, 7, "a panic does not end it");
        });
        assert_ne!(window, 0);
        for lparam in [7, 8] {
            // SAFETY: a message to a window of this process; no raw input has such a handle.
            assert_ne!(unsafe { wm::PostMessageW(window as HWND, wm::WM_INPUT, 1, lparam) }, 0);
            let (came, thread) = receiver.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
            assert_eq!((came, thread.as_deref()), (lparam, Some("larp-mouse")));
        }
        // SAFETY: as above; its loop ends.
        unsafe { wm::PostMessageW(window as HWND, wm::WM_QUIT, 0, 0) };
    }

    /// Windows' own registration, which is one for the process: all in one test.
    #[test]
    fn raw_input_taken_or_let_go_by_another_window_is_taken_back() {
        use windows_sys::Win32::UI::Input::{RAWINPUTDEVICE, RIDEV_REMOVE, RegisterRawInputDevices};
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let null = std::ptr::null_mut;
        // SAFETY: a window without a picture, of a class Windows has.
        let window = || unsafe {
            wm::CreateWindowExW(0, class.as_ptr(), std::ptr::null(), 0, 0, 0, 0, 0, wm::HWND_MESSAGE, null(), null(), std::ptr::null()) as usize
        };
        let remove = || {
            let mouse = RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x02, dwFlags: RIDEV_REMOVE, hwndTarget: null() };
            // SAFETY: one valid entry.
            assert_ne!(unsafe { RegisterRawInputDevices(&mouse, 1, size_of::<RAWINPUTDEVICE>() as u32) }, 0);
        };
        let (game, second, plugin) = (window(), window(), window());
        assert!(game != 0 && second != 0 && plugin != 0);
        let watch = Watch::new();
        let by_messages = || watch.messages.load(Relaxed);

        watch.give(game);
        assert_eq!((seen(game), by_messages()), (Seen::Ours, false));
        // Taken, then let go; looked at from another thread, as the poll does.
        assert!(register(plugin));
        assert_eq!(seen(game), Seen::Other(plugin));
        assert!(whose(plugin).contains("class \"Static\", of a thread of larp_hle"), "{}", whose(plugin));
        std::thread::scope(|s| s.spawn(|| watch.check(game, false)).join().unwrap());
        assert_eq!(seen(game), Seen::Ours);
        remove();
        assert_eq!(seen(game), Seen::Nobody);
        watch.check(game, false);
        assert_eq!(seen(game), Seen::Ours);
        // The mouse goes to another window of the game's.
        watch.check(second, false);
        assert_eq!(seen(second), Seen::Ours);
        watch.give(game);
        assert_eq!(seen(game), Seen::Ours);

        // One that takes it each time keeps it, and the pointer's messages are read.
        for n in 0..=TRIES {
            assert!(register(plugin));
            watch.check(game, false);
            assert_eq!(by_messages(), n == TRIES);
        }
        assert_eq!(seen(game), Seen::Other(plugin));
        // It closes its window: ours again, and no motion from where the pointer was meanwhile.
        watch.said.store(true, Relaxed);
        watch.pointer.lock().unwrap().moved((1500, 90));
        // SAFETY: a window of this thread.
        unsafe { wm::DestroyWindow(plugin as HWND) };
        watch.check(game, false);
        assert_eq!((seen(game), by_messages()), (Seen::Ours, false));
        assert!(!watch.said.load(Relaxed) && watch.pointer.lock().unwrap().last.is_none());

        // Ours, and still a click without a raw event: the messages, until a raw event comes.
        watch.raw(5 * EACH_US);
        assert!(!watch.suspect(6 * EACH_US - 1) && watch.suspect(6 * EACH_US));
        watch.check(game, true);
        assert!(by_messages() && !watch.suspect(7 * EACH_US));
        watch.check(game, false);
        assert!(by_messages());
        watch.raw(8 * EACH_US);
        assert!(!by_messages());

        remove();
        // SAFETY: windows of this thread.
        unsafe { assert!([game, second].map(|w| wm::DestroyWindow(w as HWND)).iter().all(|gone| *gone != 0)) };
    }

    #[test]
    fn a_window_partly_off_the_desktop_keeps_the_pointer_to_the_part_seen() {
        let rect = |left, top, right, bottom| RECT { left, top, right, bottom };
        let of = |r: RECT| (r.left, r.top, r.right, r.bottom);
        let desktop = rect(-1920, 0, 2560, 1440);
        assert_eq!(of(on_desktop(rect(-2000, 100, 500, 1500), desktop)), (-1920, 100, 500, 1440));
        assert_eq!(of(on_desktop(rect(0, 0, 2560, 1440), desktop)), (0, 0, 2560, 1440));
    }
}
