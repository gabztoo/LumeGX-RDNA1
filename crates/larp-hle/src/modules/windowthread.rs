//! The title's window on a thread of its own, as RDR2 on a PC has it (`LARP_MOUSE_THREAD=window`, off by default).
//!
//! The title makes its window on its render thread and takes the window's messages once a frame, at
//! the frame's end and before it waits for the card. What the mouse does in the meantime lies in
//! Windows' queue, up to a frame and that wait, and one turn of the camera finds two frames'
//! motion and the next none. RDR2's window belongs to a thread that does nothing else: it makes
//! the window, waits for messages and handles each as it comes. So here the title's call has this
//! thread make the window, with our procedure on it, and gets the handle back.
//!
//! - The title's own loop goes on once a frame. The queue it looks into is its thread's, and
//!   nothing comes there any more but what somebody else's window on that thread gets.
//! - The title keeps no handle of its window and calls nothing on it but `ShowWindow`, which
//!   [`show`] hands to the window's thread.
//! - Only for a window whose messages no code of the title's sees: its class has the system's own
//!   procedure ([`takes`]). Any other is made where the title makes it.
//! - The window's thread waits for no other: the present and the title may be in a call that sends
//!   the window a message while they hold what they hold. Our procedure takes short locks only.
//!
//! Not as RDR2: raw input is still asked for in the window's name and looked after
//! (`gameinput::rawmouse`), motion is added up without losing any, and a click between two reads is kept.

use std::sync::LazyLock;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use windows_sys::Win32::Foundation::{HWND, LRESULT, WPARAM};
use windows_sys::Win32::System::Threading::{GetCurrentThread, GetCurrentThreadId, SetThreadPriorityBoost};
use windows_sys::Win32::UI::WindowsAndMessaging as wm;

/// To the window, from [`show`]: `ShowWindow` with the command in `wparam`. (`WM_APP + 0x4C` is
/// `larp_gpu::host`'s.)
const SHOW: u32 = wm::WM_APP + 0x51;

/// The window made here and its thread; 0: none.
static WINDOW: AtomicUsize = AtomicUsize::new(0);
static THREAD: AtomicU32 = AtomicU32::new(0);

/// Who reads the mouse (`LARP_MOUSE_THREAD`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum By {
    /// `0`: the title's thread, once a frame, as up to 1.0.17.
    Title,
    /// `1`, the default: a thread with a message window of its own (`gameinput::rawmouse`).
    Reader,
    /// `window`: the thread the title's window is moved to, here.
    Window,
}

pub(super) fn by() -> By {
    static BY: LazyLock<By> = LazyLock::new(|| match std::env::var("LARP_MOUSE_THREAD") {
        Ok(v) if v.trim().eq_ignore_ascii_case("window") => By::Window,
        _ if larp_core::switch::on_or("LARP_MOUSE_THREAD", true) => By::Reader,
        _ => By::Title,
    });
    *BY
}

/// Whether the title's window is on a thread of ours.
pub(crate) fn on() -> bool {
    THREAD.load(Ordering::Relaxed) != 0
}

/// Whether the title's next window is made on a thread of ours: a top-level one, the first, given
/// nothing for its procedure, and of a class with the system's procedure. `ansi`: whose, by the call.
pub(super) fn takes(parent: HWND, param: *const std::ffi::c_void, ansi: bool, procedure: impl FnOnce() -> Option<usize>) -> bool {
    if by() != By::Window || !parent.is_null() {
        return false;
    }
    // SAFETY: a plain query, of a handle that may be gone.
    if unsafe { wm::IsWindow(WINDOW.load(Ordering::Acquire) as HWND) } != 0 {
        return false;
    }
    let (has, systems) = (procedure(), systems(ansi));
    let plain = param.is_null() && has.is_some() && has == systems;
    if !plain {
        tracing::warn!(?has, ?systems, "window: the title's has a procedure of its own, so it stays on the title's thread (LARP_MOUSE_THREAD): the mouse is read once a frame");
    }
    plain
}

/// The system's own window procedure, at the address the title's import of it has.
fn systems(ansi: bool) -> Option<usize> {
    let (dll, name) = if ansi {
        ("ext-ms-win-rtcore-ntuser-window-ansi-l1-1-0.dll", "DefWindowProcA")
    } else {
        ("ext-ms-win-rtcore-ntuser-window-l1-1-0.dll", "DefWindowProcW")
    };
    crate::host::function(dll, name).or_else(|| crate::host::function("user32.dll", name))
}

/// Has a new thread `make` the window and take its messages from then on. Comes back with the
/// window made; on this thread where no other could be started.
pub(super) fn make<F: Fn() -> HWND + Sync>(make: &F) -> HWND {
    fn call<F: Fn() -> HWND>(make: usize) -> usize {
        // SAFETY: the closure below, whose caller waits until this has returned.
        unsafe { (*(make as *const F))() as usize }
    }
    let (call, at): (fn(usize) -> usize, usize) = (call::<F>, std::ptr::from_ref(make) as usize);
    let (made, window) = std::sync::mpsc::sync_channel(1);
    let thread = std::thread::Builder::new().name("larp-window".into()).spawn(move || {
        larp_core::stack::commit();
        larp_gpu::threadpol::name("larp: the title's window");
        // RDR2's has priority 0, and Windows lifts a thread for a moment when input comes for it.
        // The title switches that off for the whole process (title+0x21b5ce0): on again for this one.
        // SAFETY: plain calls.
        let id = unsafe {
            SetThreadPriorityBoost(GetCurrentThread(), 0);
            GetCurrentThreadId()
        };
        let hwnd = call(at);
        if hwnd != 0 {
            WINDOW.store(hwnd, Ordering::Release);
            THREAD.store(id, Ordering::Release);
            larp_gpu::inputage::mouse_as_it_comes(true);
        }
        // (From here on the closure may be gone.)
        let _ = made.send(hwnd);
        if hwnd != 0 {
            pump(hwnd as HWND);
            let _ = THREAD.compare_exchange(id, 0, Ordering::AcqRel, Ordering::Relaxed);
        }
    });
    match thread.ok().and_then(|_| window.recv().ok()) {
        Some(0) => std::ptr::null_mut(),
        Some(hwnd) => {
            tracing::info!("window: the title's is on a thread of its own, which takes its messages as they come (LARP_MOUSE_THREAD)");
            hwnd as HWND
        }
        None => {
            tracing::warn!("window: no thread of its own could start; the title's thread has it, and the mouse is read once a frame");
            make()
        }
    }
}

/// The window's messages as they come, until it is gone.
fn pump(hwnd: HWND) {
    // SAFETY: the message loop of this thread's window.
    unsafe {
        let mut message: wm::MSG = std::mem::zeroed();
        while wm::IsWindow(hwnd) != 0 {
            while wm::PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, wm::PM_REMOVE) != 0 {
                // (A WM_QUIT says nothing here: the title's loop does not heed it either.)
                wm::TranslateMessage(&message);
                wm::DispatchMessageW(&message);
            }
            if wm::IsWindow(hwnd) != 0 && wm::WaitMessage() == 0 {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
    }
}

/// The title's `ShowWindow`: by the window's own thread where that is ours, so that the window
/// comes to the front as one shown by the thread that made it.
pub(super) fn show(hwnd: HWND, command: i32) -> i32 {
    // SAFETY: the title's own arguments; our thread always takes its messages.
    unsafe {
        let ours = !hwnd.is_null() && hwnd as usize == WINDOW.load(Ordering::Acquire) && on();
        if ours && GetCurrentThreadId() != THREAD.load(Ordering::Acquire) {
            wm::SendMessageW(hwnd, SHOW, command as WPARAM, 0) as i32
        } else {
            wm::ShowWindow(hwnd, command)
        }
    }
}

/// For the window's procedure: the answer to [`show`]'s message.
pub(super) fn shown(hwnd: HWND, message: u32, wparam: WPARAM) -> Option<LRESULT> {
    if message != SHOW || hwnd as usize != WINDOW.load(Ordering::Acquire) {
        return None;
    }
    // SAFETY: the window's own thread, with the command the title gave.
    Some(unsafe { wm::ShowWindow(hwnd, wparam as i32) } as LRESULT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::lifecycle::{CreateWindowExA, ShowWindow};
    use std::time::{Duration, Instant};
    use windows_sys::core::PCSTR;

    /// Set for a process that stands in for the title, with a file for what it found.
    const STAND_IN: &str = "LARP_TEST_WINDOW_STAND_IN";

    extern "system" fn own(hwnd: HWND, message: u32, wparam: WPARAM, lparam: isize) -> LRESULT {
        // SAFETY: the default handling.
        unsafe { wm::DefWindowProcA(hwnd, message, wparam, lparam) }
    }

    /// A window made as the title makes its own, but out of sight and never in front.
    fn made(class: PCSTR, procedure: usize) -> HWND {
        let null = std::ptr::null_mut;
        // SAFETY: a class of this process with a procedure of the right kind.
        unsafe {
            let of = wm::WNDCLASSEXA {
                cbSize: size_of::<wm::WNDCLASSEXA>() as u32,
                lpfnWndProc: std::mem::transmute::<usize, wm::WNDPROC>(procedure),
                lpszClassName: class,
                ..std::mem::zeroed()
            };
            assert_ne!(wm::RegisterClassExA(&of), 0);
            let ex = wm::WS_EX_NOACTIVATE | wm::WS_EX_TOOLWINDOW;
            CreateWindowExA(ex, class, c"test".as_ptr().cast(), wm::WS_OVERLAPPEDWINDOW, -3000, 0, 320, 200, null(), null(), null(), std::ptr::null())
        }
    }

    fn thread_of(hwnd: HWND) -> u32 {
        // SAFETY: a plain query.
        unsafe { wm::GetWindowThreadProcessId(hwnd, std::ptr::null_mut()) }
    }

    /// Whether the window's thread answers within `ms`.
    fn answers(hwnd: usize, ms: u32) -> bool {
        let mut answer = 0;
        // SAFETY: a plain message with a limit.
        unsafe { wm::SendMessageTimeoutW(hwnd as HWND, wm::WM_NULL, 0, 0, wm::SMTO_NORMAL, ms, &mut answer) != 0 }
    }

    /// The title's loop at a frame's end: how many messages it finds.
    fn titles_loop() -> u32 {
        let mut n = 0;
        // SAFETY: this thread's messages.
        unsafe {
            let mut message: wm::MSG = std::mem::zeroed();
            while wm::PeekMessageA(&mut message, std::ptr::null_mut(), 0, 0, wm::PM_REMOVE) != 0 {
                wm::TranslateMessage(&message);
                wm::DispatchMessageA(&message);
                n += 1;
            }
        }
        n
    }

    /// No test of its own: this thread is the title's render thread.
    #[test]
    fn stand_in() {
        let Some(file) = std::env::var_os(STAND_IN) else { return };
        // SAFETY: a plain query.
        let me = unsafe { GetCurrentThreadId() };
        let mut found = Vec::new();
        let hwnd = made(c"as the title's".as_ptr().cast(), systems(true).unwrap());
        assert!(!hwnd.is_null());
        found.push(format!("on its own thread {}", thread_of(hwnd) != me));
        assert_eq!(on(), thread_of(hwnd) != me);
        ShowWindow(hwnd, wm::SW_SHOWNOACTIVATE);
        // SAFETY: a plain query.
        found.push(format!("shown {}", unsafe { wm::IsWindowVisible(hwnd) } != 0));
        titles_loop();
        // The render thread stands in a wait, and the present's thread sizes and names the window.
        let at = hwnd as usize;
        let present = std::thread::spawn(move || {
            let answered = answers(at, 300);
            let start = Instant::now();
            if answered {
                // SAFETY: calls that send the window messages and wait for them.
                unsafe {
                    wm::SetWindowPos(at as HWND, std::ptr::null_mut(), -3000, 0, 400, 300, wm::SWP_NOACTIVATE | wm::SWP_NOZORDER);
                    wm::SetWindowTextW(at as HWND, windows_sys::core::w!("named"));
                    for _ in 0..200 {
                        wm::PostMessageW(at as HWND, wm::WM_NULL, 0, 0);
                    }
                }
                assert!(answers(at, 300) && start.elapsed() < Duration::from_millis(300));
            }
            answered
        });
        std::thread::sleep(Duration::from_millis(800));
        found.push(format!("answers while the title waits {}", present.join().unwrap()));
        found.push(format!("the title's loop finds {}", if titles_loop() == 0 { "nothing" } else { "messages" }));
        // A window with code of the title's behind it stays where the title makes it.
        let theirs = made(c"with its own".as_ptr().cast(), own as *const () as usize);
        assert_eq!(thread_of(theirs), me);
        let gone = |hwnd: HWND| {
            let start = Instant::now();
            // SAFETY: a message, and a plain query of a window that may be gone.
            unsafe {
                wm::PostMessageW(hwnd, wm::WM_CLOSE, 0, 0);
                while wm::IsWindow(hwnd) != 0 && start.elapsed() < Duration::from_secs(5) {
                    titles_loop();
                    std::thread::sleep(Duration::from_millis(5));
                }
                wm::IsWindow(hwnd) == 0
            }
        };
        assert!(gone(theirs) && gone(hwnd));
        let start = Instant::now();
        while on() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!on(), "the thread ends with its window");
        std::fs::write(file, found.join(", ")).unwrap();
    }

    #[test]
    fn the_titles_window_answers_while_the_title_waits() {
        for (switch, says) in [
            ("window", "on its own thread true, shown true, answers while the title waits true, the title's loop finds nothing"),
            ("0", "on its own thread false, shown true, answers while the title waits false, the title's loop finds nothing"),
            ("1", "on its own thread false, shown true, answers while the title waits false, the title's loop finds nothing"),
        ] {
            let file = std::env::temp_dir().join(format!("larp-window-{}-{switch}", std::process::id()));
            let ran = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "modules::windowthread::tests::stand_in", "--nocapture"])
                .env(STAND_IN, &file)
                .env("LARP_MOUSE_THREAD", switch)
                .output()
                .unwrap();
            let found = std::fs::read_to_string(&file).unwrap_or_default();
            let _ = std::fs::remove_file(&file);
            assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
            assert_eq!(found, says, "LARP_MOUSE_THREAD={switch}: {}", String::from_utf8_lossy(&ran.stdout));
        }
    }
}
