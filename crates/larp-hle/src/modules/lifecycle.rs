//! The title's life cycle. A console title is never told it is closing:
//! quitting it or launching a new game first suspends it (its suspend
//! routines run, and it has a second to save) and then ends the process.
//! Closing the title's window does the same here; a new launch then starts
//! `larp` again, which waits for this process to be gone.
//!
//! Before it suspends a title the console constrains it (another program has
//! the screen), and tells it so by a notification of its own
//! ([`RegisterAppConstrainedChangeNotification`]). The title's suspend routine
//! waits for that with no limit (title+0x2217DE0, for the state 8 that only its
//! constrained routine, +0x2217C90, starts the way to), so both are called here,
//! in that order.
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]
#![allow(clippy::too_many_arguments)]

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
use windows_sys::Win32::UI::WindowsAndMessaging::{self as wm, HMENU};
use windows_sys::core::{PCSTR, PCWSTR, w};

use super::windowthread;
use crate::{HleModule, hle_export};

type Routine = extern "system" fn(quiesced: u8, context: *mut c_void);

/// Registration id, routine and context of each routine for one notification.
type Routines = Mutex<Vec<(usize, Routine, usize)>>;

/// The suspend routines.
static ROUTINES: Routines = Mutex::new(Vec::new());
/// The routines told that the title is constrained.
static CONSTRAINED: Routines = Mutex::new(Vec::new());

fn locked(routines: &Routines) -> MutexGuard<'_, Vec<(usize, Routine, usize)>> {
    routines.lock().unwrap_or_else(|e| e.into_inner())
}

/// How long the title may take to be constrained: it is by a frame of its main
/// loop, so where that stands still (a blocking load) nothing would come.
const CONSTRAIN_DEADLINE: Duration = Duration::from_secs(1);
/// How long its suspend routines may run once it is. The console gives a second;
/// a PC's disk and card may take longer over what the title writes there.
const SUSPEND_DEADLINE: Duration = Duration::from_secs(4);
/// How long the end, and a restart from the menu, wait for a save being written.
const SAVE_DEADLINE: Duration = if cfg!(test) { Duration::from_millis(300) } else { Duration::from_secs(3) };
/// How long the title's own relaunch waits for one: no game goes on that the player could be kept from.
const RELAUNCH_SAVE_DEADLINE: Duration = if cfg!(test) { Duration::from_millis(1500) } else { Duration::from_secs(15) };

const ERROR_INVALID_PARAMETER: u32 = 87;

pub extern "system" fn RegisterAppStateChangeNotification(
    routine: Option<Routine>,
    context: *mut c_void,
    registration: *mut usize,
) -> u32 {
    register(&ROUTINES, routine, context, registration)
}

/// The routine is called with 1 as the title is constrained, 0 as it no longer is.
pub extern "system" fn RegisterAppConstrainedChangeNotification(
    routine: Option<Routine>,
    context: *mut c_void,
    registration: *mut usize,
) -> u32 {
    register(&CONSTRAINED, routine, context, registration)
}

fn register(routines: &Routines, routine: Option<Routine>, context: *mut c_void, registration: *mut usize) -> u32 {
    let Some(routine) = routine else {
        return ERROR_INVALID_PARAMETER;
    };
    if registration.is_null() {
        return ERROR_INVALID_PARAMETER;
    }
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    locked(routines).push((id, routine, context as usize));
    // SAFETY: checked non-null; the title passes room for its registration.
    unsafe { registration.write(id) };
    0
}

pub extern "system" fn UnregisterAppStateChangeNotification(registration: usize) {
    locked(&ROUTINES).retain(|&(id, ..)| id != registration);
}

pub extern "system" fn UnregisterAppConstrainedChangeNotification(registration: usize) {
    locked(&CONSTRAINED).retain(|&(id, ..)| id != registration);
}

/// The window procedure a title window had before ours.
const TITLE_PROC: PCWSTR = w!("larp.wndproc");

pub extern "system" fn CreateWindowExW(
    ex_style: u32,
    class: PCWSTR,
    name: PCWSTR,
    style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    parent: HWND,
    menu: HMENU,
    instance: HINSTANCE,
    param: *const c_void,
) -> HWND {
    let given = Given((ex_style, class, name, style, x, y, width, height, parent, menu, instance, param));
    let make = move || {
        let (ex_style, class, name, style, x, y, width, height, parent, menu, instance, param) = given.all();
        let (x, y, width, height) = fit(parent, x, y, width, height);
        // SAFETY: the title's own arguments, forwarded (the size fitted).
        let hwnd = unsafe {
            wm::CreateWindowExW(
                ex_style, class, name, style, x, y, width, height, parent, menu, instance, param,
            )
        };
        hook(hwnd);
        rename(hwnd, parent);
        if parent.is_null() {
            super::d3d12x::title_window(hwnd as usize);
        }
        hwnd
    };
    let procedure = || {
        // SAFETY: the title's own instance and class name, and room for the answer. (A class made
        // for no module is the program's.)
        unsafe {
            let of_module = if instance.is_null() { GetModuleHandleW(std::ptr::null()) } else { instance };
            let mut of: wm::WNDCLASSEXW = std::mem::zeroed();
            of.cbSize = size_of::<wm::WNDCLASSEXW>() as u32;
            (wm::GetClassInfoExW(of_module, class, &mut of) != 0).then_some(of.lpfnWndProc? as usize)
        }
    };
    if windowthread::takes(parent, param, false, procedure) { windowthread::make(&make) } else { make() }
}

/// See [`CreateWindowExW`].
pub extern "system" fn CreateWindowExA(
    ex_style: u32,
    class: PCSTR,
    name: PCSTR,
    style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    parent: HWND,
    menu: HMENU,
    instance: HINSTANCE,
    param: *const c_void,
) -> HWND {
    let given = Given((ex_style, class, name, style, x, y, width, height, parent, menu, instance, param));
    let make = move || {
        let (ex_style, class, name, style, x, y, width, height, parent, menu, instance, param) = given.all();
        let (x, y, width, height) = fit(parent, x, y, width, height);
        // SAFETY: the title's own arguments, forwarded (the size fitted).
        let hwnd = unsafe {
            wm::CreateWindowExA(
                ex_style, class, name, style, x, y, width, height, parent, menu, instance, param,
            )
        };
        hook(hwnd);
        rename(hwnd, parent);
        if parent.is_null() {
            super::d3d12x::title_window(hwnd as usize);
        }
        hwnd
    };
    let procedure = || {
        // SAFETY: the title's own instance and class name, and room for the answer. (A class made
        // for no module is the program's.)
        unsafe {
            let of_module = if instance.is_null() { GetModuleHandleW(std::ptr::null()) } else { instance };
            let mut of: wm::WNDCLASSEXA = std::mem::zeroed();
            of.cbSize = size_of::<wm::WNDCLASSEXA>() as u32;
            (wm::GetClassInfoExA(of_module, class, &mut of) != 0).then_some(of.lpfnWndProc? as usize)
        }
    };
    if windowthread::takes(parent, param, true, procedure) { windowthread::make(&make) } else { make() }
}

/// The arguments of a call that makes a window, for the thread that makes it.
#[derive(Clone, Copy)]
struct Given<T>(T);

// SAFETY: the title's own arguments, all good until its call returns, which waits for the window.
unsafe impl<T> Send for Given<T> {}
// SAFETY: as above; they are only read.
unsafe impl<T> Sync for Given<T> {}

impl<T: Copy> Given<T> {
    fn all(&self) -> T {
        self.0
    }
}

pub extern "system" fn ShowWindow(hwnd: HWND, command: i32) -> i32 {
    windowthread::show(hwnd, command)
}

/// The name `larp_gpu::name_window` gave for the title's window, over the title's own, before
/// anything outside reads it.
fn rename(hwnd: HWND, parent: HWND) {
    if hwnd.is_null() || !parent.is_null() {
        return;
    }
    if let Some(name) = larp_gpu::window_name() {
        let name: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: a window this thread just created, and a NUL-terminated text.
        unsafe { wm::SetWindowTextW(hwnd, name.as_ptr()) };
    }
}

/// A console title sizes its window to its render target (
/// the title: 3840x2160 on a Series X), which can exceed the host's screen.
/// A top-level window larger than the work area is shrunk to fit, keeping
/// its proportions, and centred; what it shows is scaled to it (the swap
/// chain stretches).
fn fit(parent: HWND, x: i32, y: i32, width: i32, height: i32) -> (i32, i32, i32, i32) {
    let mut area = RECT::default();
    // SAFETY: `area` receives the primary monitor's work area.
    let known =
        unsafe { wm::SystemParametersInfoW(wm::SPI_GETWORKAREA, 0, (&raw mut area).cast(), 0) };
    let fitted = fit_into(&area, width, height);
    if !parent.is_null() || known == 0 || fitted == (width, height) {
        return (x, y, width, height);
    }
    tracing::debug!(width, height, to = ?fitted, "title window: fitted to the screen");
    let (w, h) = fitted;
    let left = area.left + (area.right - area.left - w) / 2;
    let top = area.top + (area.bottom - area.top - h) / 2;
    (left, top, w, h)
}

/// `width` x `height` scaled down to fit `area`, or unchanged if it fits
/// (or is `CW_USEDEFAULT`).
fn fit_into(area: &RECT, width: i32, height: i32) -> (i32, i32) {
    let (aw, ah) = (area.right - area.left, area.bottom - area.top);
    if width <= 0 || height <= 0 || aw <= 0 || ah <= 0 || (width <= aw && height <= ah) {
        return (width, height);
    }
    let scale = f64::min(
        f64::from(aw) / f64::from(width),
        f64::from(ah) / f64::from(height),
    );
    (
        (f64::from(width) * scale) as i32,
        (f64::from(height) * scale) as i32,
    )
}

/// Puts our procedure in front of the title's.
fn hook(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    // SAFETY: a window this thread just created. The title's procedure is
    // stored before ours can run.
    unsafe {
        let title = wm::GetWindowLongPtrW(hwnd, wm::GWLP_WNDPROC);
        wm::SetPropW(hwnd, TITLE_PROC, title as *mut c_void);
        wm::SetWindowLongPtrW(hwnd, wm::GWLP_WNDPROC, window_proc as *const () as isize);
    }
    super::theme::apply(hwnd);
    super::gameinput::mnk::window(hwnd);
}

/// Mouse and keyboard's share of the window's messages
/// (`super::gameinput::mnk`): `Some` answers the message, the title does not see it.
fn mouse_and_keyboard(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    use super::gameinput::mnk;
    if !mnk::enabled() {
        return None;
    }
    super::gameinput::rawmouse::came(hwnd, message, (!mnk::mouse_captured()).then_some(super::gameinput::mouse::Free::LetGo));
    match message {
        wm::WM_INPUT if mnk::mouse_captured() => {
            mnk::on_motion(hwnd, message, lparam);
            return Some(0);
        }
        wm::WM_MOUSEMOVE if mnk::mouse_captured() => mnk::on_motion(hwnd, message, lparam),
        wm::WM_SETCURSOR if mnk::native_mouse_enabled() && (lparam & 0xffff) == wm::HTCLIENT as isize => {
            let captured = mnk::mouse_captured();
            super::gameinput::rawmouse::show(!captured);
            if !captured {
                // SAFETY: plain calls on the window's thread.
                unsafe { wm::SetCursor(wm::LoadCursorW(std::ptr::null_mut(), wm::IDC_ARROW)) };
            }
            return Some(1);
        }
        wm::WM_LBUTTONDOWN | wm::WM_LBUTTONUP | wm::WM_RBUTTONDOWN | wm::WM_RBUTTONUP | wm::WM_MBUTTONDOWN
        | wm::WM_MBUTTONUP => {
            if mnk::on_button(message) {
                return Some(0);
            }
        }
        wm::WM_KILLFOCUS | wm::WM_NCDESTROY => mnk::on_focus_lost(),
        wm::WM_MOVE | wm::WM_SIZE => mnk::on_window_changed(hwnd),
        wm::WM_KEYDOWN if (lparam & (1 << 30)) == 0 => match wparam as u32 {
            mnk::VK_TOGGLE => {
                mnk::toggle_capture();
                return Some(0);
            }
            mnk::VK_SENS_DOWN if mnk::native_mouse_enabled() => {
                mnk::adjust_mouse_sensitivity(1.0 / 1.15);
            }
            mnk::VK_SENS_UP if mnk::native_mouse_enabled() => {
                mnk::adjust_mouse_sensitivity(1.15);
            }
            _ => {}
        },
        _ => {}
    }
    None
}

pub(crate) extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if let Some(answer) = windowthread::shown(hwnd, message, wparam) {
        return answer;
    }
    say_window(message, wparam);
    crate::nativekeys::feed(message, wparam, lparam);
    // LGX borrows this window. The default WM_CLOSE procedure would destroy its surface
    // while the title and present queue were still running.
    if close_command(message, wparam) || (message == wm::WM_CLOSE && crate::lgx::on()) {
        end_title("window closed", Box::new(|| {}));
        return 0;
    }
    // Alt or F10 puts a window into menu mode: the system runs a modal menu
    // loop on the thread that owns the window, which is the title's. The
    // title then stops (no frames, no input) until a key ends the loop, and
    // nothing shows it, since the window has no menu bar;
    // the title aborts itself about half a minute later. A console has no window
    // menu. The mouse still opens it from the title bar.
    if message == wm::WM_SYSCOMMAND && wparam & 0xFFF0 == wm::SC_KEYMENU as usize {
        return 0;
    }
    // Alt+Enter is the layer's (a console title has no such key): the
    // window the picture is shown in becomes a borderless one over its
    // monitor, or goes back.
    if message == wm::WM_SETTINGCHANGE {
        super::theme::apply_for_setting(hwnd, lparam);
    }
    if larp_gpu::alt_enter(hwnd, message, wparam, lparam) {
        return 0;
    }
    // The name the layer gives the window, kept from the title's procedure: an ANSI one, which
    // makes a `?` of a character its code page lacks.
    if message == wm::WM_SETTEXT && larp_gpu::window_name().is_some() {
        // SAFETY: the window's own message, answered as the system does.
        return unsafe { wm::DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    // The settings menu's own, while it is open. The built-in mouse and keyboard first lets the
    // mouse go for it, which it does at any message.
    if crate::settings::is_open() {
        if !super::gameinput::mnk::enabled() {
            super::gameinput::mouse::handle_window_message(hwnd, wm::WM_NULL, 0, 0);
        }
        if let Some(answer) = crate::settings::menu_mouse(hwnd, message, wparam, lparam) {
            return answer;
        }
    }
    // Darner's mouse and keyboard (`LARP_MNK=1`) take the window's mouse and key messages
    // in place of the built-in mouse and keyboard, which then sees none of them.
    if let Some(answer) = mouse_and_keyboard(hwnd, message, wparam, lparam) {
        return answer;
    }
    if !super::gameinput::mnk::enabled() && super::gameinput::mouse::handle_window_message(hwnd, message, wparam, lparam) {
        return 0;
    }
    // SAFETY: the procedure `hook` stored, called the way the system would.
    unsafe {
        let title = wm::GetPropW(hwnd, TITLE_PROC);
        if message == wm::WM_NCDESTROY {
            wm::RemovePropW(hwnd, TITLE_PROC);
        }
        let title = std::mem::transmute::<*mut c_void, wm::WNDPROC>(title);
        wm::CallWindowProcW(title, hwnd, message, wparam, lparam)
    }
}

fn close_command(message: u32, wparam: usize) -> bool {
    message == wm::WM_SYSCOMMAND && wparam & 0xFFF0 == wm::SC_CLOSE as usize
}

/// The layer's own window (shown where the title's is not visible) closed: ends the title as
/// closing the title's window does. A WM_CLOSE from elsewhere (the task manager) counts too: the
/// default handling would destroy the window and leave the title running unseen. True for a
/// close, which goes no further: the window stays until the process ends.
pub(crate) fn own_window_closed(message: u32, wparam: usize) -> bool {
    say_window(message, wparam);
    let close = message == wm::WM_CLOSE || close_command(message, wparam);
    if close {
        end_title("window closed", Box::new(|| {}));
    }
    close
}

/// What the log says of the player and Windows at the window: a log that stops without an end is
/// then of a game left in the background, closed, or taken down with Windows.
#[derive(Default)]
struct Told {
    /// Since when another program has the focus.
    away: Option<Instant>,
    said: u32,
}

impl Told {
    /// More in one run would be a program that takes the focus over and over.
    const MOST: u32 = 200;

    fn line(&mut self, message: u32, wparam: usize, now: Instant) -> Option<String> {
        let line = match message {
            // (Both windows get it, the title's and the layer's: one line.)
            wm::WM_ACTIVATEAPP if wparam == 0 => {
                if self.away.is_some() {
                    return None;
                }
                self.away = Some(now);
                "window: lost the focus to another program".to_owned()
            }
            wm::WM_ACTIVATEAPP => {
                format!("window: has the focus again after {:.1} s", now.duration_since(self.away.take()?).as_secs_f32())
            }
            wm::WM_SYSCOMMAND if wparam & 0xFFF0 == wm::SC_CLOSE as usize => {
                "window: closed by the player (its button, Alt+F4 or its menu)".to_owned()
            }
            wm::WM_CLOSE => "window: asked to close by another program (the task manager, Windows)".to_owned(),
            wm::WM_ENDSESSION if wparam != 0 => larp_core::runlog::SESSION.to_owned(),
            _ => return None,
        };
        self.said += 1;
        (self.said <= Self::MOST).then_some(line)
    }
}

fn say_window(message: u32, wparam: usize) {
    if !matches!(message, wm::WM_ACTIVATEAPP | wm::WM_SYSCOMMAND | wm::WM_CLOSE | wm::WM_ENDSESSION) {
        return;
    }
    static TOLD: Mutex<Told> = Mutex::new(Told { away: None, said: 0 });
    let line = TOLD.lock().unwrap_or_else(|e| e.into_inner()).line(message, wparam, Instant::now());
    if let Some(line) = line {
        tracing::info!("{line}");
    }
}

/// The title is being suspended for its end ([`end_title`]).
static ENDING: AtomicBool = AtomicBool::new(false);

/// Whether the title is being suspended for its end: what it gives up now is no failure.
pub fn ending() -> bool {
    ENDING.load(Ordering::SeqCst)
}

/// Suspends the title as the console does when it ends it, runs `then`
/// (once), then ends the process. Returns at once; later calls do nothing.
pub(crate) fn end_title(why: &'static str, then: Box<dyn FnOnce() + Send>) {
    if ENDING.swap(true, Ordering::SeqCst) {
        return;
    }
    let constrain = locked(&CONSTRAINED).clone();
    let suspend = locked(&ROUTINES).clone();
    tracing::info!(routines = suspend.len(), constrained = constrain.len(), "title: suspending ({why})");
    // Whoever comes first (the routines or the deadline) runs `then`; the
    // other waits for it, so the process never ends halfway through.
    let then = std::sync::Arc::new(Mutex::new(Some(then)));
    let finish = move |how: &str| {
        let mut then = then.lock().unwrap_or_else(|e| e.into_inner());
        tracing::info!("title: ending ({how})");
        if let Some(then) = then.take() {
            then();
        }
        end();
    };
    let late = finish.clone();
    let (constrained, is_constrained) = std::sync::mpsc::channel::<()>();
    // Not on the calling thread: titles hand the suspend to their window
    // thread and wait for it inside the routine.
    std::thread::spawn(move || {
        larp_gpu::threadpol::name("larp: title suspend routines");
        super::placement::title_thread();
        let start = Instant::now();
        call(constrain);
        let _ = constrained.send(());
        let took = start.elapsed().as_millis() as u64;
        call(suspend);
        tracing::info!(constrain_ms = took, suspend_ms = start.elapsed().as_millis() as u64 - took, "title: suspended");
        finish("suspended");
    });
    std::thread::spawn(move || {
        larp_gpu::threadpol::name("larp: suspend deadline");
        if is_constrained.recv_timeout(CONSTRAIN_DEADLINE).is_err() {
            return late("did not get ready to suspend in time");
        }
        std::thread::sleep(SUSPEND_DEADLINE);
        late("did not finish suspending in time");
    });
}

fn call(routines: Vec<(usize, Routine, usize)>) {
    for (_, routine, context) in routines {
        routine(1, context as *mut c_void);
    }
}

/// Set in the environment of a relaunched `larp`: an inherited handle
/// of the process it replaces, a comma and the language that one spoke.
const RELAUNCHED_FROM: &str = "LARP_RELAUNCHED_FROM";

/// Starts `larp` again with `args` (after the title has suspended) and ends this process; the
/// new one waits for that.
pub(crate) fn relaunch(args: Vec<std::ffi::OsString>) -> ! {
    let exe = std::env::current_exe().unwrap_or_else(|_| "larp.exe".into());
    let mut command = std::process::Command::new(exe);
    command.args(&args);
    tracing::info!(?args, "relaunch");
    relaunch_as(command)
}

/// As [`restart`], for a title that is suspended and cannot go on: it ends in any case.
fn relaunch_as(command: std::process::Command) -> ! {
    // Held until the process is gone, as in [`restart`].
    settle_saves(RELAUNCH_SAVE_DEADLINE);
    match start_after_us(command) {
        Ok(id) => {
            tracing::info!(pid = id, "relaunch: started, it waits for this one to end");
            end_by(END_DEADLINE);
        }
        Err(e) => {
            let _ = std::io::Write::write_all(&mut std::io::stderr(), format!("Error: the game was not started again: {e}\n").as_bytes());
            tell_not_restarted(&e.to_string());
        }
    }
    finish()
}

/// Starts `command`, a `larp run`, to take this process's place: it waits until this one has ended
/// ([`wait_for_previous`]). Its process id.
fn start_after_us(mut command: std::process::Command) -> std::io::Result<u32> {
    use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE};
    let mut me: HANDLE = std::ptr::null_mut();
    // SAFETY: an inheritable duplicate of our own process handle.
    unsafe {
        if DuplicateHandle(
            GetCurrentProcess(),
            GetCurrentProcess(),
            GetCurrentProcess(),
            &mut me,
            0,
            1,
            DUPLICATE_SAME_ACCESS,
        ) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
    }
    let spawned = command.env(RELAUNCHED_FROM, format!("{},{}", me as usize, larp_core::i18n::language())).spawn();
    if spawned.is_err() {
        // SAFETY: our own duplicate, which nobody got.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(me) };
    }
    Ok(spawned?.id())
}

/// Why a restart was not made.
#[derive(Debug)]
pub(crate) enum NotRestarted {
    /// A save was still being written after [`SAVE_DEADLINE`].
    Saving,
    Failed(std::io::Error),
}

/// Starts `command` in this process's place and ends this one, once no save is being written. Returns
/// only where nothing was started: the game then goes on, and saves as before.
pub(crate) fn restart(command: std::process::Command) -> NotRestarted {
    // First, and held until the process is gone: it never ends with a save half written.
    let Some(saves) = super::xgamesave::hold(SAVE_DEADLINE) else {
        tracing::warn!("restart: a save is still being written; the game goes on");
        return NotRestarted::Saving;
    };
    match start_after_us(command) {
        Ok(id) => tracing::info!(pid = id, "restart: the new game is started, it waits for this one to end"),
        Err(e) => return NotRestarted::Failed(e),
    }
    std::mem::forget(saves);
    end_by(END_DEADLINE);
    super::gameinput::shutdown();
    finish()
}

/// Ends this process as [`restart`] does, with nothing started after it. Returns only where a save
/// was still being written after [`SAVE_DEADLINE`]: the game then goes on.
pub(crate) fn quit() {
    let Some(saves) = super::xgamesave::hold(SAVE_DEADLINE) else {
        tracing::warn!("quit: a save is still being written; the game goes on");
        return;
    };
    std::mem::forget(saves);
    end_by(END_DEADLINE);
    super::gameinput::shutdown();
    finish()
}

/// How long this process may take over its last work, with a new one waiting for it.
const END_DEADLINE: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 20 });

/// Ends the process after `most` whatever its last work does. Only once the saves are held, or were waited for.
fn end_by(most: Duration) {
    std::thread::spawn(move || {
        std::thread::sleep(most);
        tracing::warn!(s = most.as_secs(), "restart: the last work of the run took too long and is left");
        // SAFETY: ends this process.
        unsafe { TerminateProcess(GetCurrentProcess(), 0) };
    });
}

/// How long a new process waits for the one it replaces: longer than that one gives itself.
const PREVIOUS_DEADLINE: Duration = Duration::from_secs(if cfg!(test) { 6 } else { 60 });

/// Whether this process was started to take another one's place.
static TOOK_OVER: AtomicBool = AtomicBool::new(false);

/// In a relaunched `larp`: waits for the process it replaces to be gone, so the two never share
/// the title's files. An error where that one still runs after [`PREVIOUS_DEADLINE`]: this one is
/// not to start then.
pub fn wait_for_previous() -> Result<(), String> {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    let Ok(from) = std::env::var(RELAUNCHED_FROM) else { return Ok(()) };
    let (handle, language) = from.split_once(',').unwrap_or((&from, ""));
    let Ok(handle) = handle.parse::<usize>() else { return Ok(()) };
    TOOK_OVER.store(true, Ordering::SeqCst);
    // (The settings, which have the language, are read later than this may fail.)
    if !language.is_empty() {
        larp_core::i18n::set_language(Some(language));
    }
    // SAFETY: removing our own variable before any other thread reads it.
    unsafe { std::env::remove_var(RELAUNCHED_FROM) };
    let handle = handle as HANDLE;
    let gone = gone_within(handle, PREVIOUS_DEADLINE);
    // SAFETY: the inherited process handle the previous process gave us.
    unsafe { CloseHandle(handle) };
    if gone {
        return Ok(());
    }
    tracing::warn!(s = PREVIOUS_DEADLINE.as_secs(), "restart: the game that was running has not ended, so none is started beside it");
    Err(larp_core::i18n::format("look.restart.old_runs", &[&PREVIOUS_DEADLINE.as_secs()]))
}

/// The run was not started, for `why`: the player is told where the game was to come back by itself
/// ([`wait_for_previous`]). Nobody looks at the log then, and the window that was there is gone.
pub fn not_started(why: &str) {
    if TOOK_OVER.load(Ordering::SeqCst) {
        tell_not_restarted(why);
    }
}

/// Shows that the game is not started again, and why, until the player closes it.
fn tell_not_restarted(why: &str) {
    let text = larp_core::i18n::format("look.restart.not_started", &[&why]);
    #[cfg(test)]
    tests::told(&text);
    #[cfg(not(test))]
    {
        let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
        // SAFETY: two terminated texts, and no owner.
        unsafe { wm::MessageBoxW(std::ptr::null_mut(), text.as_ptr(), w!("LumeGX"), wm::MB_ICONERROR | wm::MB_SETFOREGROUND | wm::MB_TOPMOST) };
    }
}

/// Whether the process of `handle` has ended, waited for up to `most`. One that cannot be waited
/// for is taken as ended.
fn gone_within(handle: windows_sys::Win32::Foundation::HANDLE, most: Duration) -> bool {
    use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
    use windows_sys::Win32::System::Threading::WaitForSingleObject;
    // SAFETY: a plain wait; a handle that is none makes it fail.
    unsafe { WaitForSingleObject(handle, most.as_millis() as u32) != WAIT_TIMEOUT }
}

fn end() {
    settle_saves(SAVE_DEADLINE);
    finish()
}

/// The title ends with its last save whole on the disk, not only the one before; none begins after this.
fn settle_saves(most: Duration) {
    if !super::xgamesave::settle(most) {
        tracing::warn!("title: a save was still being written as the game ended: the one before it is kept");
    }
}

/// The last work of a run, the saves done, and its end.
fn finish() -> ! {
    #[cfg(test)]
    tests::last_work();
    larp_gpu::pager::pressure::at_end();
    // Compiled host pipelines kept for the next run.
    super::d3d12x::save_pipeline_cache();
    larp_core::runlog::ended();
    // SAFETY: ends this process, as the console ends a suspended title.
    unsafe { TerminateProcess(GetCurrentProcess(), 0) };
    // (It does not come back from ending itself.)
    std::process::abort()
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "lifecycle",
        dlls: &[
            "api-ms-win-core-psm-appnotify-*",
            "ext-ms-win-rtcore-ntuser-window-*",
        ],
        exports: vec![
            hle_export!(RegisterAppStateChangeNotification),
            hle_export!(UnregisterAppStateChangeNotification),
            hle_export!(RegisterAppConstrainedChangeNotification),
            hle_export!(UnregisterAppConstrainedChangeNotification),
            hle_export!(CreateWindowExW),
            hle_export!(CreateWindowExA),
            hle_export!(ShowWindow),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_is_waited_for_until_it_is_gone_and_not_longer() {
        use std::os::windows::io::AsRawHandle;
        let start = Instant::now();
        // SAFETY: this process's own pseudo-handle.
        assert!(!gone_within(unsafe { GetCurrentProcess() }, Duration::from_millis(30)), "it runs");
        assert!(start.elapsed() >= Duration::from_millis(25));
        let mut child = std::process::Command::new("cmd").args(["/c", "exit"]).spawn().unwrap();
        assert!(gone_within(child.as_raw_handle().cast(), Duration::from_secs(30)));
        let _ = child.wait();
    }

    /// Set for a process standing in for a game that restarts: what it is to do, and the folder it writes to.
    const STAND_IN: &str = "LARP_TEST_STAND_IN";
    const STAND_IN_DIR: &str = "LARP_TEST_STAND_IN_DIR";

    fn note(name: &str, text: &str) {
        if let Some(dir) = std::env::var_os(STAND_IN_DIR) {
            std::fs::write(std::path::Path::new(&dir).join(name), text).unwrap();
        }
    }

    pub(super) fn told(text: &str) {
        note("told", text);
    }

    /// The run's last work, which hangs where the stand-in is told so.
    pub(super) fn last_work() {
        if std::env::var(STAND_IN).is_ok_and(|role| role.contains("hangs")) {
            loop {
                std::thread::park();
            }
        }
    }

    const AS_STAND_IN: [&str; 3] = ["--exact", "modules::lifecycle::tests::stand_in", "--nocapture"];

    /// No test of its own: the game before a restart and the one after it, each a process of its own.
    #[test]
    fn stand_in() {
        let Ok(role) = std::env::var(STAND_IN) else { return };
        if std::env::var_os(RELAUNCHED_FROM).is_some() {
            let waited = wait_for_previous();
            if let Err(why) = &waited {
                not_started(why);
            }
            return note("new", &waited.err().unwrap_or_else(|| "went on".to_owned()));
        }
        larp_core::i18n::set_language(Some("de"));
        let again = || {
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command.args(AS_STAND_IN);
            command
        };
        let nowhere = || std::process::Command::new("no such program");
        if role.contains("saves") {
            super::super::xgamesave::one_unwritten();
        }
        match role.as_str() {
            "restart" | "restart hangs" | "restart saves" => {
                note("old", &format!("{:?}", restart(again())));
            }
            "quit" | "quit hangs" | "quit saves" => {
                quit();
                note("old", "goes on");
            }
            "restart nowhere" => {
                let failed = matches!(restart(nowhere()), NotRestarted::Failed(_));
                let goes_on = super::super::xgamesave::hold(SAVE_DEADLINE).is_some();
                note("old", &format!("failed {failed}, saves go on {goes_on}"));
            }
            "relaunch" | "relaunch hangs" | "relaunch saves" => relaunch(AS_STAND_IN.map(Into::into).into()),
            "relaunch nowhere" => relaunch_as(nowhere()),
            "never ends" => {
                start_after_us(again()).unwrap();
                std::thread::sleep(PREVIOUS_DEADLINE * 2);
            }
            _ => panic!("{role}"),
        }
    }

    /// What the old game, the new one and the message box said, and how long the old one ran.
    fn played(role: &str) -> ([Option<String>; 3], Duration) {
        let dir = std::env::temp_dir().join(format!("larp-restart-{}-{}", std::process::id(), role.replace(' ', "-")));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let start = Instant::now();
        let mut old = std::process::Command::new(std::env::current_exe().unwrap())
            .args(AS_STAND_IN)
            .env(STAND_IN, role)
            .env(STAND_IN_DIR, &dir)
            .env_remove(RELAUNCHED_FROM)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        assert!(old.wait().unwrap().success(), "{role}");
        let ran = start.elapsed();
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).ok().filter(|t| !t.is_empty());
        // The new one is no child of ours: it is waited for by what it leaves, where one is to come.
        let comes = !role.contains("nowhere") && role != "restart saves" && !role.starts_with("quit");
        let until = Instant::now() + Duration::from_secs(if comes { 30 } else { 1 });
        while read("new").is_none() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        let said = ["old", "new", "told"].map(read);
        let _ = std::fs::remove_dir_all(&dir);
        (said, ran)
    }

    /// Both ways of starting again: the new game goes on once the old one is gone, which ends in time
    /// though its last work hangs.
    #[test]
    fn a_restarted_game_goes_on_once_the_old_one_is_gone_even_one_that_hangs() {
        for way in ["restart", "relaunch"] {
            let went_on = [None, Some("went on".to_owned()), None];
            assert_eq!(played(way).0, went_on, "{way}");
            let (said, ran) = played(&format!("{way} hangs"));
            assert_eq!(said, went_on, "{way} hangs");
            assert!(ran >= END_DEADLINE, "{way}: it did hang");
        }
    }

    #[test]
    fn a_save_not_written_stops_a_restart_but_not_a_title_that_has_ended() {
        assert_eq!(played("restart saves").0, [Some("Saving".to_owned()), None, None]);
        let (said, ran) = played("relaunch saves");
        assert_eq!(said, [None, Some("went on".to_owned()), None]);
        assert!(ran >= RELAUNCH_SAVE_DEADLINE, "the title's own waits longer for the save: {ran:?}");
    }

    #[test]
    fn a_game_that_is_quit_ends_with_none_after_it_and_not_with_a_save_half_written() {
        assert_eq!(played("quit").0, [None, None, None]);
        let (said, ran) = played("quit hangs");
        assert_eq!(said, [None, None, None]);
        assert!(ran >= END_DEADLINE, "its last work had its time: {ran:?}");
        assert_eq!(played("quit saves").0, [Some("goes on".to_owned()), None, None]);
    }

    /// F10's goes on in the old game, which has a note for it; the title's own has no game left.
    #[test]
    fn a_new_game_that_does_not_start_is_told() {
        assert_eq!(played("restart nowhere").0, [Some("failed true, saves go on true".to_owned()), None, None]);
        let ([old, new, told], _) = played("relaunch nowhere");
        assert!(old.is_none() && new.is_none());
        assert!(told.unwrap().starts_with("Das Spiel "), "in the player's language");
        let ([_, new, told], _) = played("never ends");
        let (new, told) = (new.unwrap(), told.unwrap());
        assert!(new.contains("larp.exe") && told.starts_with("Das Spiel ") && told.contains(&new), "{told}");
    }

    #[test]
    fn the_log_says_what_became_of_the_window() {
        let mut told = Told::default();
        let start = Instant::now();
        let mut at = |message, wparam: u32, s: u64| told.line(message, wparam as usize, start + Duration::from_secs(s));
        assert_eq!(at(wm::WM_ACTIVATEAPP, 1, 0), None, "its first focus");
        assert!(at(wm::WM_ACTIVATEAPP, 0, 1).is_some_and(|l| l.contains("lost the focus")));
        assert_eq!(at(wm::WM_ACTIVATEAPP, 0, 1), None, "the second window's");
        assert!(at(wm::WM_ACTIVATEAPP, 1, 4).is_some_and(|l| l.ends_with("after 3.0 s")));
        assert_eq!(at(wm::WM_ACTIVATEAPP, 1, 4), None);
        assert_eq!(at(wm::WM_SYSCOMMAND, wm::SC_KEYMENU, 5), None);
        // (Windows uses the four low bits itself.)
        assert!(at(wm::WM_SYSCOMMAND, wm::SC_CLOSE | 3, 5).is_some_and(|l| l.contains("by the player")));
        assert!(at(wm::WM_CLOSE, 0, 5).is_some_and(|l| l.contains("another program")));
        assert_eq!(at(wm::WM_ENDSESSION, 0, 5), None, "called off");
        assert!(at(wm::WM_ENDSESSION, 1, 5).is_some());
        for _ in 0..Told::MOST {
            at(wm::WM_CLOSE, 0, 6);
        }
        assert_eq!(at(wm::WM_CLOSE, 0, 6), None);
    }

    /// A title as this one: its suspend waits, with no limit, for what only its
    /// constrained routine does.
    #[test]
    fn a_title_is_constrained_before_it_is_suspended() {
        static STATE: AtomicUsize = AtomicUsize::new(2);
        extern "system" fn constrained(on: u8, _: *mut c_void) {
            assert_eq!((on, STATE.swap(8, Ordering::SeqCst)), (1, 2));
        }
        extern "system" fn suspend(on: u8, _: *mut c_void) {
            assert_eq!((on, STATE.swap(0x20, Ordering::SeqCst)), (1, 8), "it would wait here");
        }
        let (mut a, mut b) = (0usize, 0usize);
        let null = std::ptr::null_mut();
        assert_eq!(RegisterAppStateChangeNotification(Some(suspend), null, &mut a), 0);
        assert_eq!(RegisterAppConstrainedChangeNotification(Some(constrained), null, &mut b), 0);
        assert_eq!(RegisterAppConstrainedChangeNotification(None, null, &mut b), ERROR_INVALID_PARAMETER);
        assert_ne!(a, b);
        call(locked(&CONSTRAINED).clone());
        call(locked(&ROUTINES).clone());
        assert_eq!(STATE.load(Ordering::SeqCst), 0x20);
        // Each registration takes away its own only.
        UnregisterAppConstrainedChangeNotification(a);
        assert_eq!((locked(&CONSTRAINED).len(), locked(&ROUTINES).len()), (1, 1));
        UnregisterAppConstrainedChangeNotification(b);
        UnregisterAppStateChangeNotification(a);
        assert!(locked(&CONSTRAINED).is_empty() && locked(&ROUTINES).is_empty());
    }
}
