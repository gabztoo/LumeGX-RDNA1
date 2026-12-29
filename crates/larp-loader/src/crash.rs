//! Names the faulting code when title code crashes.
//!
//! A vectored handler sees every exception first, so it only prints the
//! kinds that end a process (access violations and the like, and
//! breakpoints: titles assert with `int3`, fatal without a debugger) as
//! first-chance, since a handler may still take them (ntdll's loader does
//! with its own probes). What nobody handles, of any kind (an uncaught C++
//! exception too), is reported from the unhandled-exception filter
//! (`report_unhandled`, which the runtime calls ahead of the title's own)
//! and appended to the crash log, with the title's last debug output, which
//! often states the reason. Panics of ours go to the crash log too.
//!
//! Two kinds never reach that filter and are recorded as the vectored handler
//! sees them: a stack overflow (what is left of the stack holds no report: a
//! thread kept for it writes that one) and a damaged heap (Windows ends the
//! process itself). The filter is one for the whole process, and a mod or an
//! overlay may have put its own in place of ours: it is ours again before it
//! is asked ([`own_filter`]). What ends the process with no exception at all
//! (`__fastfail`, an abort) the launcher takes from Windows' event log.

use crate::insn_counts::Kind;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use windows_sys::Win32::Foundation::{
    EXCEPTION_ACCESS_VIOLATION, EXCEPTION_BREAKPOINT, EXCEPTION_ILLEGAL_INSTRUCTION,
    EXCEPTION_INT_DIVIDE_BY_ZERO, EXCEPTION_PRIV_INSTRUCTION, EXCEPTION_STACK_OVERFLOW, HMODULE,
};

use windows_sys::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, CONTEXT, EXCEPTION_POINTERS, M128A, RtlLookupFunctionEntry,
    RtlVirtualUnwind, SetUnhandledExceptionFilter, UNW_FLAG_NHANDLER,
};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleFileNameW, GetModuleHandleExW,
};
use windows_sys::Win32::System::Threading::GetCurrentThreadStackLimits;

const EXCEPTION_CONTINUE_SEARCH: i32 = 0;
/// Frames listed per report.
pub(crate) const MAX_FRAMES: usize = 40;

/// The file crash reports are appended to, besides being printed.
static LOG: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// What every record's first line says after the process id: what LumeGX this
/// is and the run ([`crash_records_name`]), then the card and its driver
/// ([`crash_records_card`]). Made ahead, so that a crash handler only writes
/// them. The file is shared by every build run from its folder.
static NAMED: std::sync::OnceLock<String> = std::sync::OnceLock::new();
static CARD: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Every crash record from now on names `build` and the run, with its play
/// log where the launcher keeps one, how long Windows was up at the start, and Wine where it runs under it.
pub fn crash_records_name(build: &str) {
    let (run, launcher) = larp_core::runlog::this_run();
    let log = if *launcher { larp_core::runlog::kept_name(run) } else { "not kept".to_owned() };
    let wine = larp_core::wine::mark().map(|w| format!(", under {w}")).unwrap_or_default();
    let _ = NAMED.set(format!(", {build}, run {run}, play log {log}, {}{wine}", larp_core::boot::said()));
}

/// Every crash record from now on names the card and its driver, `card`.
pub fn crash_records_card(card: &str) {
    let _ = CARD.set(format!(", {card}"));
}

/// A record as the crash log keeps it. The first line starts with the time and
/// the process, and the second says what ended the run: the launcher and
/// `larp run` read both, other builds' too.
///
/// It goes out whole in one write: threads often fail together, each with the
/// file open at its end, and in pieces their records mixed. No lock instead,
/// since the thread that has it may be the one that failed.
fn write_record(to: &mut impl std::io::Write, now: u64, named: &str, card: &str, text: &str) -> std::io::Result<()> {
    let record = format!("unix time {now}, process {}{named}{card}\n{text}\n", std::process::id());
    to.write_all(record.as_bytes())
}

/// Also appends every unhandled-exception report and panic to `file`, so a
/// crash can be read after the console is gone.
pub fn log_crashes_to(file: std::path::PathBuf) {
    first::keep_open(&file);
    if LOG.set(file).is_ok() {
        let print = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            print(info);
            // (One that ends no more than the work it was in is said there.)
            if larp_core::caught::noted(&info) {
                return;
            }
            let first = larp_core::caught::first().map_or_else(String::new, |f| format!("larp: it came while this one was being caught: {f}\n"));
            append_to_log(&format!(
                "larp: panic on thread {:?}: {info}\n{first}{}{}",
                std::thread::current().name().unwrap_or("?"),
                larp_core::refused::memory_line().as_str(),
                title_output()
            ));
        }));
    }
}

/// Appends a failure that is not an exception (the host GPU's) to the crash
/// log, with the title's last debug output, and prints it.
pub fn log_crash(text: &str) {
    log_failure(text, false);
}

/// [`log_crash`] of the failure that [`log_crash_ahead`] told of: in the place of that record.
pub fn log_crash_whole(text: &str) {
    log_failure(text, true);
}

fn log_failure(text: &str, over_ahead: bool) {
    let text = format!("{text}
{}{}{}", larp_core::refused::memory_line().as_str(), damaged_files(), title_output());
    eprint!("{text}");
    write_to_log(&text, over_ahead);
}

/// Writes the record of a failure whose report is still being made: the next of these, or [`log_crash_whole`], takes its
/// place if nothing came behind it.
pub fn log_crash_ahead(text: &str) {
    let Some(file) = LOG.get() else { return };
    let text = format!("{text}\n{}{}", larp_core::refused::memory_line().as_str(), damaged_files());
    let lock = first::FileLock::take();
    if let Some(at) = put_record(file, first::ahead(file, &lock), &text) {
        first::ahead_is(at, &lock);
        // (Now, not with the whole one: the process may be ended before that, and is then known to have a record.)
        larp_core::runlog::record_written();
    }
}

/// The record of `text` in the crash log `file`: in the place of the one at `over`, else behind all. Where it lies
/// ([`first::append`]); `None`: it could not be written.
fn put_record(file: &std::path::Path, over: Option<(std::fs::File, [u64; 2])>, text: &str) -> Option<[u64; 2]> {
    let mut record = Vec::new();
    write_record(&mut record, seconds(), named(), card(), text).ok()?;
    let behind = std::fs::OpenOptions::new().create(true).append(true).open(file).ok()?;
    match over {
        Some((f, at)) => first::over(&f, &behind, at, &record),
        None => first::append(&behind, &record),
    }
}

fn seconds() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn named() -> &'static str {
    NAMED.get().map_or("", String::as_str)
}

fn card() -> &'static str {
    CARD.get().map_or(", no card opened yet", String::as_str)
}

/// The bit an address has that would else be an empty pointer plus a field's place: one bit from 32 on, and
/// nothing else above the first 64 KiB. No memory of the title's or ours lies there. A program seldom makes
/// such a number; a memory module with a bad cell or line does, and always with the same bit.
fn stray_bit(address: usize) -> Option<u32> {
    let high = address >> 32;
    (high.is_power_of_two() && address >> 47 == 0 && address & 0xffff_ffff < 0x1_0000).then(|| 32 + high.trailing_zeros())
}

/// Where in the code the records of `log` faulted whose address has this [`stray_bit`].
fn with_stray_bit(log: &[u8], bit: u32) -> Vec<String> {
    String::from_utf8_lossy(log)
        .lines()
        .filter_map(|l| l.strip_prefix("larp: unhandled exception 0xc0000005 at ")?.rsplit_once(" ("))
        .filter(|(_, fault)| {
            let at = fault.split_whitespace().nth(1).map(|at| at.trim_start_matches("0x").trim_end_matches(':'));
            at.and_then(|at| usize::from_str_radix(at, 16).ok()).and_then(stray_bit) == Some(bit)
        })
        .map(|(place, _)| place.to_owned())
        .collect()
}

/// `here`: where this one is, `before`: the earlier ones. (At one place it can be a fault of the code: two
/// numbers of 32 bits read as one pointer. The same bit at two places is hardly that.)
fn stray_bit_said(bit: u32, here: &str, before: &[String]) -> String {
    let what = format!("  that address is an empty pointer with bit {bit} set");
    if before.iter().all(|place| place == here) {
        return what;
    }
    format!("{what}, as in {} earlier records of this PC at other places: its memory (RAM) may be faulty, test it", before.len())
}

/// How long the end of the game waits for [`add_stacks`].
const STACKS_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Adds the stacks of the threads of these names to the record just written, each as it is there. By a
/// thread of its own, waited for [`STACKS_WAIT`] at most.
fn add_stacks(names: &'static [&'static str]) {
    let (done, wait) = std::sync::mpsc::channel::<()>();
    let started = std::thread::Builder::new().name("larp-crash-stacks".into()).spawn(move || {
        crate::stacks::stacks_of(names, add_to_record);
        let _ = done.send(());
    });
    if started.is_ok() && wait.recv_timeout(STACKS_WAIT).is_err() {
        add_to_record("  (a thread's stack could not be taken in 5 s: it stands in a call of Windows')\n");
    }
}

/// Lines behind the last record.
fn add_to_record(text: &str) {
    eprint!("{text}");
    if let Some(file) = LOG.get()
        && let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(file)
    {
        let _ = std::io::Write::write_all(&mut f, text.as_bytes());
    }
}

fn append_to_log(text: &str) {
    write_to_log(text, false);
}

fn write_to_log(text: &str, over_ahead: bool) {
    larp_core::logqueue::settle();
    let Some(file) = LOG.get() else { return };
    let lock = first::FileLock::take();
    // (In the place of its short form, where that is the file's end still.)
    let ahead = if over_ahead { first::ahead(file, &lock) } else { None };
    if put_record(file, ahead.or_else(|| first::to_replace(file, &lock)), text).is_some() {
        larp_core::runlog::record_written();
    }
}

/// The title's last lines of debug output, kept for crash reports.
static SAID: std::sync::Mutex<std::collections::VecDeque<String>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());
const SAID_LINES: usize = 8;

/// Keeps a line of the title's debug output for the next crash report.
pub fn note_title_output(line: &str) {
    if line.is_empty() {
        return;
    }
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.len() == SAID_LINES {
        said.pop_front();
    }
    said.push_back(line.to_owned());
}

/// The kept lines, one per report line; nothing if another thread holds
/// them (it may be the one that faulted).
fn title_output() -> String {
    let Ok(said) = SAID.try_lock() else {
        return String::new();
    };
    said.iter().map(|l| format!("  title said: {l}\n")).collect()
}

/// The places of the game's files found damaged in this run, for crash
/// records: the title stops at what it built from them, soon after or much
/// later, at an address that says nothing of the file. The one met last comes first, as it is the likeliest
/// to have ended the run; with no place left the one met longest ago goes.
static DAMAGED: std::sync::Mutex<Damaged> = std::sync::Mutex::new([const { None }; DAMAGED_KEPT]);
type Damaged = [Option<(String, u64)>; DAMAGED_KEPT];
const DAMAGED_KEPT: usize = 16;

/// What a record's line about a damaged game file starts with: the launcher
/// tells the player by it (`services::newest_in`).
const DAMAGED_LINE: &str = "  damaged game file: ";

/// `file` of the game (the title's path) is damaged at `offset`: every crash
/// record from now on says so.
pub fn note_damaged_file(file: &str, offset: u64) {
    let name = file.split_once(':').map_or(file, |(_, rest)| rest).replace('/', "\\").replace("\\.\\", "\\");
    let name = name.trim_start_matches('\\').to_owned();
    keep_damaged(&mut DAMAGED.lock().unwrap_or_else(|e| e.into_inner()), name, offset);
}

fn keep_damaged(damaged: &mut Damaged, name: String, offset: u64) {
    let known = damaged.iter().position(|kept| kept.as_ref().is_some_and(|(f, _)| *f == name));
    let place = known.unwrap_or(DAMAGED_KEPT - 1);
    // (0: the place is not known. The one known before stays.)
    let before = known.and_then(|i| damaged[i].as_ref()).map_or(0, |(_, at)| *at);
    damaged[place] = Some((name, if offset == 0 { before } else { offset }));
    damaged[..=place].rotate_right(1);
}

/// Those files, a line each; nothing if another thread holds them.
fn damaged_files() -> String {
    let Ok(damaged) = DAMAGED.try_lock() else {
        return String::new();
    };
    damaged_lines(&damaged)
}

fn damaged_lines(damaged: &Damaged) -> String {
    use std::fmt::Write;
    let kept = || damaged.iter().flatten();
    // (Room for all at once: this is asked for in a crash.)
    let mut lines = String::with_capacity(kept().map(|(f, _)| DAMAGED_LINE.len() + f.len() + 32).sum());
    for (f, at) in kept() {
        let _ = writeln!(lines, "{DAMAGED_LINE}{f} (at {at})");
    }
    lines
}

/// What a record's line about another program's file starts with: the
/// launcher tells the player by it, as by [`DAMAGED_LINE`].
const FOREIGN_LINE: &str = "  another program's file: ";

/// The files LumeGX brings or fetches, by their names' starts, and the title.
const OURS: &[&str] = &[
    "larp",
    "d3d12core",
    "d3d12sdklayers",
    "amd_fidelityfx",
    "nvngx",
    "_nvngx",
    "libxe",
    "helixsr",
    "dxcompiler",
    "dxil",
    "sdl3",
    "msvcp140",
    "vcruntime140",
    "gfsdk_aftermath",
];

/// The registers' names, by the numbers [`register`] takes.
const REGISTERS: [&str; 16] =
    ["rax", "rcx", "rdx", "rbx", "rsp", "rbp", "rsi", "rdi", "r8", "r9", "r10", "r11", "r12", "r13", "r14", "r15"];

/// What the registers of a crash point to, eight words each: the title's
/// objects say what they were by their first words, and a freed or
/// overwritten one looks like what is in its place. What looks like text is left out: a player's name may be in it.
fn pointed_to(context: &CONTEXT) -> String {
    let mut said: Vec<u64> = Vec::new();
    let mut out = String::new();
    for (n, name) in REGISTERS.iter().enumerate() {
        let at = register(context, n as u8) & !7;
        // Below 64 KiB is no memory.
        let mut bytes = [0; 64];
        if at < 0x1_0000 || said.contains(&at) || !crate::stacks::read_memory(at as usize, &mut bytes) {
            continue;
        }
        said.push(at);
        out.push_str(&format!("  at {name}:"));
        words::shown(&mut out, &bytes);
        out.push('\n');
    }
    out
}

/// Installs the handlers; call once before running title code.
pub fn report_crashes() {
    unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the system passes the exception being dispatched.
        unsafe { report_unhandled(info) };
        EXCEPTION_CONTINUE_SEARCH
    }
    crate::console_insn::configure();
    // SAFETY: registers handlers that only read the exception they are
    // given; the title's own filter, once it sets one, takes the place of
    // ours and calls `report_unhandled` first.
    unsafe {
        AddVectoredExceptionHandler(0, Some(handler));
        SetUnhandledExceptionFilter(Some(filter));
    }
    FILTER.store(filter as *const () as usize, Ordering::Release);
    start_reporter();
    crate::insn_counts::start();
    #[cfg(feature = "diagnostics")]
    crate::tls_watch::install();
}

/// The unhandled-exception filter this process is to have: ours, or the one
/// the runtime puts before the title's ([`set_filter`]).
static FILTER: AtomicUsize = AtomicUsize::new(0);
/// Another module's, found in its place; it is asked after ours.
static THEIRS: AtomicUsize = AtomicUsize::new(0);

type Filter = unsafe extern "system" fn(*const EXCEPTION_POINTERS) -> i32;

/// The runtime's filter in place of ours; it calls [`report_unhandled`].
///
/// # Safety
/// `filter` is a filter for the process's life.
pub unsafe fn set_filter(filter: Filter) {
    FILTER.store(filter as *const () as usize, Ordering::Release);
    // SAFETY: the caller's.
    unsafe { SetUnhandledExceptionFilter(Some(filter)) };
}

/// Ours, then the other module's that stood in its place.
unsafe extern "system" fn both(info: *const EXCEPTION_POINTERS) -> i32 {
    if !larp_core::tls::here() {
        // SAFETY: the system's exception; this thread waits in its filter meanwhile.
        unsafe { hand_over(info) };
        return EXCEPTION_CONTINUE_SEARCH;
    }
    let call = |filter: &AtomicUsize| match filter.load(Ordering::Acquire) {
        0 => EXCEPTION_CONTINUE_SEARCH,
        // SAFETY: only filters are stored; the system's exception.
        f => unsafe { std::mem::transmute::<usize, Filter>(f)(info) },
    };
    let ours = call(&FILTER);
    match call(&THEIRS) {
        EXCEPTION_CONTINUE_SEARCH => ours,
        theirs => theirs,
    }
}

/// Before an exception that may end the process goes on: the filter is ours,
/// whatever a mod or an overlay did since ([`both`]). A filter that was
/// replaced is a crash with no record.
fn own_filter() {
    if let Some(before) = take_filter() {
        eprintln!("larp: the filter for unhandled exceptions was another's ({}): ours is asked first again", first::bare(before));
    }
}

/// The filter is [`both`]; another's found there for the first time.
fn take_filter() -> Option<usize> {
    let ours = FILTER.load(Ordering::Acquire);
    if ours == 0 {
        return None;
    }
    let both = both as *const () as usize;
    // SAFETY: a filter of ours for the process's life.
    let before = unsafe { SetUnhandledExceptionFilter(Some(self::both)) }.map_or(0, |f| f as *const () as usize);
    (before != 0 && before != ours && before != both && THEIRS.swap(before, Ordering::AcqRel) != before).then_some(before)
}

/// A failure for the thread kept for it ([`start_reporter`]).
struct Handed {
    /// Signalled to it, and back.
    ask: usize,
    done: usize,
}
static REPORTER: std::sync::OnceLock<Handed> = std::sync::OnceLock::new();
static HANDED: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
/// A thread's overflow is under way there: another's is not recorded.
static HANDING: AtomicBool = AtomicBool::new(false);
/// A stack overflow was recorded there.
static OVERFLOWED: AtomicBool = AtomicBool::new(false);
/// How long an overflowing thread waits for its record.
const HANDED_MS: u32 = 10_000;

/// A thread that writes the record of a stack overflow, ready ahead: the
/// thread that overflowed has a few KB left, and starting one takes more. Waited for until it is ready, a moment: as it
/// begins it asks for memory, and in a damaged heap would fail by itself, with a record behind the one that matters.
fn start_reporter() {
    use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject};
    REPORTER.get_or_init(|| {
        // SAFETY: plain events of our own, never closed.
        let (ask, done) = unsafe {
            (CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) as usize, CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) as usize)
        };
        if ask == 0 || done == 0 {
            return Handed { ask: 0, done: 0 };
        }
        let (ready, is_ready) = std::sync::mpsc::channel::<()>();
        let started = std::thread::Builder::new().name("larp-crash-report".into()).spawn(move || {
            larp_core::stack::commit();
            drop(ready);
            loop {
                // SAFETY: our events; the pointers are of an exception whose
                // thread waits in its handler until `done`.
                unsafe {
                    // (Without it nothing was handed over, and there is nothing to report.)
                    if WaitForSingleObject(ask as _, INFINITE) != 0 {
                        return;
                    }
                    let [info, low, high, thread] = HANDED.each_ref().map(|v| v.load(Ordering::Acquire));
                    report("unhandled exception", info as *const EXCEPTION_POINTERS, true, Some((low, high, thread as u32)));
                    SetEvent(done as _);
                }
            }
        });
        if started.is_ok() {
            // (It ends as the thread lets go of its end.)
            let _ = is_ready.recv_timeout(std::time::Duration::from_secs(2));
        }
        Handed { ask: if started.is_ok() { ask } else { 0 }, done }
    });
}

/// The record of a stack overflow, or of a thread without thread-locals, written by the thread kept for it
/// while this one waits. Little of the stack is used.
unsafe fn hand_over(info: *const EXCEPTION_POINTERS) {
    use windows_sys::Win32::System::Threading::{SetEvent, WaitForSingleObject};
    let Some(reporter) = REPORTER.get().filter(|r| r.ask != 0) else { return };
    if HANDING.swap(true, Ordering::AcqRel) {
        return;
    }
    let (mut low, mut high) = (0, 0);
    // SAFETY: this thread's stack bounds; our events.
    unsafe {
        GetCurrentThreadStackLimits(&mut low, &mut high);
        for (to, value) in HANDED.iter().zip([info as usize, low, high, first::this_thread() as usize]) {
            to.store(value, Ordering::Release);
        }
        SetEvent(reporter.ask as _);
        if WaitForSingleObject(reporter.done as _, HANDED_MS) == 0 {
            OVERFLOWED.store(true, Ordering::Release);
        }
    }
    HANDING.store(false, Ordering::Release);
}

/// The stack a thread keeps for its handlers once it overflowed: they run at
/// all then (with the system's page alone, the frame of the exception does
/// not fit and the process is gone with no word).
const OVERFLOW_ROOM: u32 = 16 << 10;

/// For this thread: [`OVERFLOW_ROOM`].
pub(crate) fn keep_overflow_room() {
    let mut room = OVERFLOW_ROOM;
    // SAFETY: a number in and out; a stack too small for it stays as it is.
    unsafe { windows_sys::Win32::System::Threading::SetThreadStackGuarantee(&mut room) };
}

/// Windows found its heap damaged: it ends the process after the vectored
/// handlers, without the filter.
const HEAP_CORRUPTION: i32 = 0xC000_0374_u32 as i32;
/// What the C++ runtime raises where a DLL a program loads late, at its first call, is not there (Windows'
/// error 126), or lacks the function called (127): `VcppException` in Microsoft's `delayimp.h`.
const DELAY_LOAD: [i32; 2] = [0xC06D_007E_u32 as i32, 0xC06D_007F_u32 as i32];

/// What the vectored handler reports as it happens.
const FATAL: [i32; 5] = [
    EXCEPTION_ACCESS_VIOLATION,
    EXCEPTION_ILLEGAL_INSTRUCTION,
    EXCEPTION_PRIV_INSTRUCTION,
    EXCEPTION_INT_DIVIDE_BY_ZERO,
    EXCEPTION_BREAKPOINT,
];

/// Console CPUs are Zen 2: titles use AMD-only instructions Intel CPUs
/// lack. Does their job instead: `clzero` (`0f 01 fc`) zeroes the 64-byte
/// line at `rax`; `monitorx`/`mwaitx` (`0f 01 fa`/`fb`) are wait hints, so
/// a spin loop around them works with mwaitx as a yield.
unsafe fn emulate_amd_only(info: *mut EXCEPTION_POINTERS) -> bool {
    // SAFETY: the system passes valid exception pointers; the faulting
    // instruction's bytes are readable, as the CPU just fetched them.
    unsafe {
        let record = &*(*info).ExceptionRecord;
        let context = &mut *(*info).ContextRecord;
        if record.ExceptionCode != EXCEPTION_ILLEGAL_INSTRUCTION {
            return false;
        }
        let code = context.Rip as *const u8;
        match code.cast::<[u8; 3]>().read_unaligned() {
            [0x0f, 0x01, 0xfc] => {
                crate::insn_counts::note(Kind::AmdClzero, context.Rip);
                ((context.Rax & !63) as *mut u8).write_bytes(0, 64)
            }
            [0x0f, 0x01, 0xfa] => crate::insn_counts::note(Kind::AmdMonitorx, context.Rip),
            [0x0f, 0x01, 0xfb] => {
                crate::insn_counts::note(Kind::AmdMwaitx, context.Rip);
                std::thread::yield_now()
            }
            _ => {
                // Only bytes inside the faulting instruction's page are read: the next page may
                // not be mapped.
                let room = 0x1000 - (context.Rip as usize & 0xfff);
                let mut bytes = [0u8; 32];
                let n = room.min(bytes.len());
                std::ptr::copy_nonoverlapping(code, bytes.as_mut_ptr(), n);
                if let Some(pass) = clwb_loop(&bytes[..n]) {
                    // A whole write-back loop in one exception (see `clwb_loop`).
                    crate::insn_counts::note(Kind::AmdClwbLoop, context.Rip);
                    let limit = *gpr(context, pass.limit);
                    let base = gpr(context, pass.base);
                    *base = if *base <= limit {
                        base.wrapping_add(((limit - *base) / 64 + 1).wrapping_mul(64))
                    } else {
                        base.wrapping_add(64)
                    };
                    let flags = cmp_flags(*base, limit);
                    context.EFlags = context.EFlags & !CMP_FLAGS | flags;
                    context.Rip += pass.len as u64;
                    return true;
                }
                if n >= 15
                    && let Some(len) = clwb_len(bytes[..15].try_into().unwrap_or([0; 15]))
                {
                    // A write-back hint: the PC's memory is coherent, so it has nothing to do.
                    crate::insn_counts::note(Kind::AmdClwb, context.Rip);
                    context.Rip += len as u64;
                    return true;
                }
                let Some(len) = sse4a(code, &mut context.Anonymous.FltSave.XmmRegisters) else {
                    return false;
                };
                crate::insn_counts::note(Kind::AmdSse4a, context.Rip);
                context.Rip += len as u64;
                return true;
            }
        }
        context.Rip += 3;
    }
    true
}

/// `clwb m8` (`66 [rex] 0f ae /6`, a memory operand), which Intel CPUs before
/// Ice Lake lack: its length, or `None` for any other instruction.
fn clwb_len(code: [u8; 15]) -> Option<usize> {
    let at = if code[1] & 0xf0 == 0x40 { 2 } else { 1 };
    if code[0] != 0x66 || code[at] != 0x0f || code[at + 1] != 0xae {
        return None;
    }
    let modrm = code[at + 2];
    let (mode, rm) = (modrm >> 6, modrm & 7);
    if mode == 3 || (modrm >> 3) & 7 != 6 {
        return None;
    }
    let mut len = at + 3;
    let mut base = rm;
    if rm == 4 {
        base = code[len] & 7;
        len += 1;
    }
    len += match mode {
        0 if rm == 5 || (rm == 4 && base == 5) => 4,
        1 => 1,
        2 => 4,
        _ => 0,
    };
    Some(len)
}

/// A `clwb` write-back loop as the title's compilers build it, one cache line a
/// pass (`base` and `limit` any registers):
///
/// ```text
/// top: clwb [base]
///      add  base, 0x40
///      cmp  base, limit
///      jbe  top
/// ```
///
/// An exception costs about a microsecond and the title writes back whole
/// buffers this way while it loads, so the loop is done in one: `clwb` has
/// nothing to do on the PC, `base` ends past `limit` as the last pass leaves it.
struct ClwbLoop {
    base: u8,
    limit: u8,
    /// Bytes from `clwb` to the instruction after `jbe`.
    len: usize,
}

fn clwb_loop(code: &[u8]) -> Option<ClwbLoop> {
    // clwb [base]: 66 [40|41] 0f ae, ModRM mod 00, reg 6, no SIB or displacement.
    let (rex, at) = match code.get(1)? {
        0x40 | 0x41 => (code[1], 2),
        _ => (0, 1),
    };
    if *code.first()? != 0x66 || code.get(at..at + 2)? != [0x0f, 0xae] {
        return None;
    }
    let modrm = *code.get(at + 2)?;
    let rm = modrm & 7;
    if modrm >> 6 != 0 || (modrm >> 3) & 7 != 6 || rm == 4 || rm == 5 {
        return None;
    }
    let base = rm | (rex & 1) << 3;
    // add base, 0x40: REX.W(+B) 83 /0 ib.
    let add = at + 3;
    if *code.get(add..add + 4)? != [0x48 | base >> 3, 0x83, 0xc0 | (base & 7), 0x40] {
        return None;
    }
    // cmp base, limit: REX.W 39 /r with base in r/m.
    let cmp = add + 4;
    let &[cmp_rex @ 0x48..=0x4f, 0x39, cmp_modrm] = code.get(cmp..cmp + 3)? else {
        return None;
    };
    if cmp_modrm >> 6 != 3 || (cmp_modrm & 7 | (cmp_rex & 1) << 3) != base {
        return None;
    }
    let limit = (cmp_modrm >> 3) & 7 | (cmp_rex & 4) << 1;
    // jbe top.
    let jump = cmp + 3;
    let len = jump + 2;
    if *code.get(jump)? != 0x76 || i64::from(*code.get(jump + 1)? as i8) != -(len as i64) {
        return None;
    }
    (limit != base).then_some(ClwbLoop { base, limit, len })
}

/// The general register numbered `n` as instructions encode it.
fn gpr(context: &mut CONTEXT, n: u8) -> &mut u64 {
    match n & 15 {
        0 => &mut context.Rax,
        1 => &mut context.Rcx,
        2 => &mut context.Rdx,
        3 => &mut context.Rbx,
        4 => &mut context.Rsp,
        5 => &mut context.Rbp,
        6 => &mut context.Rsi,
        7 => &mut context.Rdi,
        8 => &mut context.R8,
        9 => &mut context.R9,
        10 => &mut context.R10,
        11 => &mut context.R11,
        12 => &mut context.R12,
        13 => &mut context.R13,
        14 => &mut context.R14,
        _ => &mut context.R15,
    }
}

/// The status flags `cmp a, b` leaves (CF, PF, AF, ZF, SF, OF) as `EFLAGS` bits.
fn cmp_flags(a: u64, b: u64) -> u32 {
    let r = a.wrapping_sub(b);
    u32::from(a < b)
        | u32::from((r as u8).count_ones().is_multiple_of(2)) << 2
        | (((a ^ b ^ r) >> 4) as u32 & 1) << 4
        | u32::from(r == 0) << 6
        | ((r >> 63) as u32) << 7
        | ((((a ^ b) & (a ^ r)) >> 63) as u32) << 11
}
const CMP_FLAGS: u32 = 0x8d5;

/// SSE4a's `extrq`/`insertq` (register forms, the only ones there are) on
/// the saved XMM registers; returns the instruction's length.
unsafe fn sse4a(code: *const u8, xmm: &mut [M128A; 16]) -> Option<usize> {
    // SAFETY: the caller's code bytes are readable up to the instruction's end.
    let b = |i: usize| unsafe { code.add(i).read() };
    let prefix = b(0);
    let (rex, at) = if b(1) & 0xf0 == 0x40 {
        (b(1), 2)
    } else {
        (0, 1)
    };
    if !matches!(prefix, 0x66 | 0xf2) || b(at) != 0x0f || !matches!(b(at + 1), 0x78 | 0x79) {
        return None;
    }
    let modrm = b(at + 2);
    if modrm >> 6 != 3 {
        return None;
    }
    let dst = usize::from((modrm >> 3) & 7 | (rex & 4) << 1);
    let src = usize::from(modrm & 7 | (rex & 1) << 3);
    let immediate = b(at + 1) == 0x78;
    let (fields, len) = if immediate {
        ((b(at + 3), b(at + 4)), at + 5)
    } else {
        // extrq reads its fields from src's low half, insertq from its high.
        let f = if prefix == 0x66 { xmm[src].Low } else { xmm[src].High as u64 };
        ((f as u8, (f >> 8) as u8), at + 3)
    };
    let (n, at_bit) = (u32::from(fields.0 & 63), u32::from(fields.1 & 63));
    let bits = if n == 0 { 64 } else { n };
    let mask = if bits == 64 { u64::MAX } else { (1u64 << bits) - 1 };
    if prefix == 0x66 {
        // extrq: register form takes its fields from src, works on dst.
        if immediate && (modrm >> 3) & 7 != 0 {
            return None;
        }
        let target = if immediate { src } else { dst };
        xmm[target].Low = (xmm[target].Low >> at_bit) & mask;
    } else {
        let value = (xmm[src].Low & mask) << at_bit;
        xmm[dst].Low = xmm[dst].Low & !(mask << at_bit) | value;
    }
    Some(len)
}

unsafe extern "system" fn handler(info: *mut EXCEPTION_POINTERS) -> i32 {
    // an instruction of the console's CPU this one lacks: emulated, the title goes on
    // SAFETY: the system passes valid exception pointers.
    if unsafe { (*(*info).ExceptionRecord).ExceptionCode } == EXCEPTION_ILLEGAL_INSTRUCTION {
        // SAFETY: the faulting thread's context, for the exception being dispatched.
        let r = unsafe { crate::console_insn::emulate(&mut *(*info).ContextRecord) };
        if r != 0 {
            return r;
        }
    }
    // SAFETY: the system passes valid exception pointers.
    if unsafe { emulate_amd_only(info) } {
        return -1; // EXCEPTION_CONTINUE_EXECUTION
    }
    // SAFETY: as above.
    let code = unsafe { (*(*info).ExceptionRecord).ExceptionCode };
    // Windows' own search for the last fault's handler faulted, as it did for the one before: not reported again, and
    // ended before the stack is gone.
    // SAFETY: as above.
    if FATAL.contains(&code) && unsafe { first::searching(info) } {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    // A fault of this thread's own report (its part of the heap is damaged, say): a report of that one would
    // fault the same way, again and again, until the stack is gone and the first fault with it.
    if (code == EXCEPTION_STACK_OVERFLOW || code == HEAP_CORRUPTION || FATAL.contains(&code))
        && let Some(under_way) = first::under_way()
    {
        if FATAL.contains(&code) {
            // (Whoever expects it may still take it; else the filter comes, and ends it.)
            // SAFETY: as above.
            unsafe { first::say_second(info) };
            take_filter();
            return EXCEPTION_CONTINUE_SEARCH;
        }
        // SAFETY: as above.
        unsafe { first::give_up(under_way, info) };
    }
    if code == EXCEPTION_STACK_OVERFLOW {
        // SAFETY: as above.
        unsafe { hand_over(info) };
        return EXCEPTION_CONTINUE_SEARCH;
    }
    if code == HEAP_CORRUPTION {
        // Once: the report asks for memory of that heap itself.
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Ordering::AcqRel) {
            // SAFETY: as above.
            unsafe { report("unhandled exception", info, true, None) };
        }
        return EXCEPTION_CONTINUE_SEARCH;
    }
    // A thread at its very start or end has no thread-locals, which the log and the console's output need: the
    // filter has its record written by another ([`hand_over`]).
    if code < 0 && !larp_core::tls::here() {
        take_filter();
        return EXCEPTION_CONTINUE_SEARCH;
    }
    // SAFETY: as above; the context is this thread's to change.
    if unsafe { crate::nullread::recover(&*(*info).ExceptionRecord, &mut *(*info).ContextRecord) } {
        return -1; // EXCEPTION_CONTINUE_EXECUTION
    }
    if code < 0 {
        own_filter();
    }
    if FATAL.contains(&code) {
        // SAFETY: as above.
        unsafe { report("first-chance exception", info, false, None) };
        // SAFETY: as above.
        if unsafe { writes_zero(&*(*info).ExceptionRecord) } && stacks_at_kill() {
            crate::stacks::dump_stacks();
        }
    }
    EXCEPTION_CONTINUE_SEARCH
}

/// A write to address 0: how the title kills itself on purpose. Its
/// watchdog (`hooks::HEARTBEAT`) writes there 30 s after the frame loop
/// stops (`+0x23cf683`).
fn writes_zero(record: &windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD) -> bool {
    record.ExceptionCode == EXCEPTION_ACCESS_VIOLATION
        && record.NumberParameters >= 2
        && record.ExceptionInformation[0] == 1
        && record.ExceptionInformation[1] == 0
}

/// `LARP_STACKS_AT_KILL=1`: on the first such write, every other thread's
/// stack, to name what the frame loop was stuck in.
fn stacks_at_kill() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    *ON.get_or_init(|| std::env::var_os("LARP_STACKS_AT_KILL").is_some_and(|v| v == "1"))
        && !DONE.swap(true, std::sync::atomic::Ordering::Relaxed)
}

/// For an unhandled-exception filter: reports the exception that is about
/// to end the process, and appends it to the crash log.
///
/// # Safety
/// `info` comes from the system, for an exception being dispatched.
pub unsafe fn report_unhandled(info: *const EXCEPTION_POINTERS) {
    if let Some(under_way) = first::under_way() {
        // SAFETY: the caller's.
        unsafe { first::give_up(under_way, info) };
    }
    // SAFETY: forwarded from the caller.
    if OVERFLOWED.load(Ordering::Acquire) && unsafe { (*(*info).ExceptionRecord).ExceptionCode } == EXCEPTION_STACK_OVERFLOW {
        return; // recorded as it happened
    }
    // SAFETY: as above.
    unsafe { report("unhandled exception", info, true, None) };
}

/// The bytes at `at` as hex, as many as the longest x86 instruction (15),
/// but none past the end of `at`'s page: the next page may not be mapped.
/// For an instruction the CPU refused, they name it (`0f 01 fd` is
/// `rdpru`), which the address alone does not.
///
/// # Safety
/// `at`'s page is readable.
unsafe fn instruction_bytes(at: usize) -> String {
    let n = (0x1000 - (at & 0xfff)).min(15);
    // SAFETY: `n` bytes from `at` stay inside its page, which the caller
    // says is readable.
    let bytes = unsafe { std::slice::from_raw_parts(at as *const u8, n) };
    let hex: Vec<_> = bytes.iter().map(|b| format!("{b:02x}")).collect();
    hex.join(" ")
}

/// MSVC's code for a C++ `throw`, and its magic first parameter.
const CPP_EXCEPTION: i32 = 0xE06D_7363_u32 as i32;
const CPP_MAGIC: usize = 0x1993_0520;

/// What a C++ throw threw: the decorated name of its type, then its value
/// where that names the cause (an integer, e.g. an HRESULT; a standard
/// exception's message).
///
/// # Safety
/// `p` are the parameters of a live MSVC throw (`p[0]` the magic).
unsafe fn thrown(p: &[usize]) -> String {
    // SAFETY: the throw's ThrowInfo, its RVAs relative to `p[3]`: catchable
    // type array at +12 (count, then type RVAs), each type's descriptor at
    // +4, whose decorated name starts at +16; the object is at `p[1]`.
    unsafe {
        let rva = |at: usize| (at as *const u32).read_unaligned() as usize;
        let types = p[3] + rva(p[2] + 12);
        let name = |i: usize| {
            let descriptor = p[3] + rva(p[3] + rva(types + 4 + 4 * i) + 4);
            std::ffi::CStr::from_ptr((descriptor + 16) as *const std::ffi::c_char)
                .to_string_lossy()
        };
        let first = name(0);
        let value = match &*first {
            // int, unsigned, long (HRESULT), unsigned long
            ".H" | ".I" | ".J" | ".K" if p[1] != 0 => {
                format!(" = {:#010x}", (p[1] as *const u32).read_unaligned())
            }
            // std::exception keeps its message after the table pointer.
            _ if (0..rva(types)).any(|i| name(i) == ".?AVexception@std@@") => {
                let message = (p[1] as *const *const std::ffi::c_char).add(1).read();
                if message.is_null() {
                    String::new()
                } else {
                    format!(": {}", std::ffi::CStr::from_ptr(message).to_string_lossy())
                }
            }
            _ => String::new(),
        };
        format!("{first}{value}")
    }
}

/// The DLL and the function of a [`DELAY_LOAD`] exception, from the record at `at` that comes with it
/// (`DelayLoadInfo` in `delayimp.h`). Read by the system: nothing of it is trusted.
fn loaded_late(at: usize) -> Option<String> {
    let mut words = [0u64; 9];
    let bytes = size_of_val(&words);
    // SAFETY: the bytes of plain integers.
    let to = unsafe { std::slice::from_raw_parts_mut(words.as_mut_ptr().cast::<u8>(), bytes) };
    // (Its first field is its own size.)
    if !crate::stacks::read_memory(at, to) || (words[0] as u32 as usize) < bytes {
        return None;
    }
    let name = |at: u64| {
        let mut name = String::new();
        for i in 0..128 {
            let mut byte = [0];
            if !crate::stacks::read_memory((at as usize).checked_add(i)?, &mut byte) {
                return None;
            }
            match byte[0] {
                0 => break,
                b @ b' '..=b'~' => name.push(b.into()),
                _ => return None,
            }
        }
        (!name.is_empty()).then_some(name)
    };
    let dll = name(words[3]).unwrap_or_else(|| "a DLL with no readable name".to_owned());
    // By name, or by its number.
    let function = if words[4] as u32 != 0 { name(words[5]) } else { Some(format!("number {}", words[5] as u32)) };
    let function = function.unwrap_or_else(|| "a function with no readable name".to_owned());
    Some(format!("{dll}, for {function}; Windows' error {}", words[8] as u32))
}

/// The lines of a full record on its thread and its kind, `named`: with modules' names, which may wait for ever. (These three by themselves: [`report`] would take the room of
/// their text before a word is written.)
///
/// # Safety
/// `info` is of an exception being dispatched.
#[inline(never)]
unsafe fn thread_and_kind(info: *const EXCEPTION_POINTERS, failed: u32, named: bool) -> String {
    let mut said = first::Line::new();
    first::thread_said(&mut said, failed, named);
    // SAFETY: the caller's.
    unsafe { words::kind(&mut said, info) };
    said.trim_end().to_owned()
}

/// Those on another program's file, if one had a part in it.
#[inline(never)]
fn other_file(frames: &[u64], failed: u32, code: i32) -> Option<String> {
    let file = first::foreign(frames, first::begun(failed))?;
    let mut said = first::Line::new();
    first::foreign_said(&mut said, &file, code);
    Some(said.trim_end().to_owned())
}

/// Those on our allocator's blocks, if the registers lead to some.
#[inline(never)]
fn blocks_said(context: &CONTEXT) -> Option<String> {
    let mut said = first::Line::<4096>::empty();
    words::blocks(&mut said, context);
    (!said.is_empty()).then(|| said.trim_end().to_owned())
}

/// `stack`: the bounds of the failing thread's and its number, where it is not this one.
///
/// # Safety
/// See [`report_unhandled`].
unsafe fn report(what: &str, info: *const EXCEPTION_POINTERS, to_file: bool, stack: Option<(usize, usize, u32)>) {
    // Before anything that asks for memory or a lock.
    let failed = stack.map_or_else(first::this_thread, |(.., thread)| thread);
    let _under_way = first::enter(info, failed, std::ptr::from_ref(&failed) as usize);
    // SAFETY: the system passes valid exception pointers.
    unsafe {
        if to_file { first::record(info, failed) } else { first::say(info, failed) }
    }
    // SAFETY: the system passes valid exception pointers.
    let (record, context) = unsafe { (&*(*info).ExceptionRecord, &*(*info).ContextRecord) };
    let code = record.ExceptionCode;
    let at = record.ExceptionAddress as usize;
    let p = record.ExceptionInformation;
    // A module's name is asked of Windows' loader, which may never answer: only once the record is in the file. Of a
    // fault that may still be handled nothing is there yet, so its addresses stay bare, but for our own program's.
    let place = |at: usize| if to_file { locate(at) } else { first::bare(at) };
    let detail = if code == EXCEPTION_ACCESS_VIOLATION {
        let kind = match p[0] {
            0 => "read",
            1 => "write",
            _ => "execute",
        };
        format!(" ({kind} {:#x}: {})", p[1], memory_at(p[1], to_file))
    } else if code == CPP_EXCEPTION && record.NumberParameters >= 4 && p[0] == CPP_MAGIC {
        // SAFETY: a live MSVC throw.
        format!(" (C++ {} thrown)", unsafe { thrown(&p) })
    } else if code == EXCEPTION_ILLEGAL_INSTRUCTION || code == EXCEPTION_PRIV_INSTRUCTION {
        // SAFETY: the CPU refused the instruction at `at`, so it fetched it.
        format!(" (code {})", unsafe { instruction_bytes(at) })
    } else if code == HEAP_CORRUPTION {
        " (memory of the heap was written over: by whom, the frames below need not say)".to_owned()
    } else if code == EXCEPTION_STACK_OVERFLOW {
        " (stack overflow)".to_owned()
    } else if DELAY_LOAD.contains(&code) && record.NumberParameters >= 1 {
        let what = if code == DELAY_LOAD[0] { "a DLL loaded at its first use could not be loaded" } else { "a DLL loaded at its first use lacks the function called" };
        loaded_late(p[0]).map_or_else(|| format!(" ({what})"), |which| format!(" ({what}: {which})"))
    } else {
        String::new()
    };
    larp_core::logqueue::settle();
    // Printed line by line (a fault while unwinding must not lose the
    // lines before it), and kept for the file.
    let mut text = String::new();
    let mut line = |l: String| {
        eprintln!("{l}");
        text.push_str(&l);
        text.push('\n');
    };
    line(format!(
        "larp: {what} {:#010x} at {}{detail}",
        code as u32,
        place(at)
    ));
    line(format!(
        "  rax {:#x} rbx {:#x} rcx {:#x} rdx {:#x} rsi {:#x} rdi {:#x} rsp {:#x} rbp {:#x}",
        context.Rax,
        context.Rbx,
        context.Rcx,
        context.Rdx,
        context.Rsi,
        context.Rdi,
        context.Rsp,
        context.Rbp
    ));
    line(format!(
        "  r8 {:#x} r9 {:#x} r10 {:#x} r11 {:#x} r12 {:#x} r13 {:#x} r14 {:#x} r15 {:#x}",
        context.R8,
        context.R9,
        context.R10,
        context.R11,
        context.R12,
        context.R13,
        context.R14,
        context.R15
    ));
    // SAFETY: the system passes valid exception pointers.
    line(unsafe { thread_and_kind(info, failed, to_file) });
    let frames = match stack {
        None => unwind(*context),
        Some((low, high, _)) => {
            let mut frames = Vec::with_capacity(MAX_FRAMES);
            unwind_into(*context, low, high, &mut frames);
            frames
        }
    };
    for (i, &pc) in frames.iter().enumerate() {
        line(format!("  #{i:<2} {}", place(pc as usize)));
    }
    if to_file {
        for said in [other_file(&frames, failed, code), blocks_said(context)].into_iter().flatten() {
            line(said);
        }
        if let Some((file, offset)) = crate::nullread::file_of(at, context) {
            note_damaged_file(&file, offset);
        }
    }
    // A breakpoint is a title assertion. One of them fires on a pointer
    // read from the thread's static block (the texture-request job's lists
    // at +0x188 to +0x1C8): the words
    // there say how wide the write that spoiled it was.
    if code as u32 == 0x8000_0003 {
        if let Some(index) = crate::tls::title_tls_index() {
            let array: usize;
            // SAFETY: the thread's TLS array pointer, a plain load.
            unsafe { std::arch::asm!("mov {}, gs:[0x58]", out(reg) array, options(nostack, readonly, preserves_flags)) };
            // SAFETY: the array has the title's slot; its block, if the
            // thread has one, is larger than the words read.
            let block = if array == 0 { 0 } else { unsafe { ((array + index as usize * 8) as *const usize).read() } };
            if block != 0 {
                // SAFETY: as above.
                let words: Vec<String> =
                    (0x180..0x1D0).step_by(8).map(|at| format!("{:#x}", unsafe { ((block + at) as *const u64).read() })).collect();
                line(format!("  the title's thread-local block at {block:#x}, +0x180 to +0x1c8: {}", words.join(" ")));
                #[cfg(feature = "diagnostics")]
                line(crate::tls_watch::at_assertion(block));
            }
        }
    }
    if to_file && code == EXCEPTION_ACCESS_VIOLATION
        && let Some(bit) = stray_bit(p[1])
    {
        let log = LOG.get().and_then(|file| std::fs::read(file).ok()).unwrap_or_default();
        line(stray_bit_said(bit, &locate(at), &with_stray_bit(&log, bit)));
    }
    if to_file {
        let said = pointed_to(context) + &larp_core::refused::line() + larp_core::refused::memory_line().as_str() + &damaged_files() + &title_output();
        eprint!("{said}");
        text.push_str(&said);
        append_to_log(&text);
        // The title's watchdog ends it as no frame begins: what the frame waits for is in these two. (Behind the
        // record: a thread in a call of Windows' that lasts cannot be stopped until that is over.)
        if writes_zero(record) {
            add_stacks(&["title render", "title submit"]);
        }
    }
}

/// Return addresses of the faulting thread's frames, from the faulting
/// instruction up, by the unwind data of each image (the Windows loader
/// registered it for title images too). Code without unwind data (our
/// thunks, leaf functions) is taken to have its return address at `rsp`.
pub(crate) fn unwind(context: CONTEXT) -> Vec<u64> {
    let (mut low, mut high) = (0, 0);
    // SAFETY: writes the current thread's stack bounds.
    unsafe { GetCurrentThreadStackLimits(&mut low, &mut high) };
    let mut frames = Vec::with_capacity(MAX_FRAMES);
    unwind_into(context, low, high, &mut frames);
    frames
}

/// A `CONTEXT` at the 16-byte alignment the unwind and capture functions need.
#[repr(C, align(16))]
pub(crate) struct Aligned16(pub(crate) CONTEXT);

/// [`unwind`] for any thread of the process, its stack being `low..high`;
/// pushes no more than `MAX_FRAMES`, so it does not allocate when `frames`
/// has that capacity (another thread may be suspended holding the heap).
pub(crate) fn unwind_into(context: CONTEXT, low: usize, high: usize, frames: &mut Vec<u64>) {
    // `RtlVirtualUnwind` writes the context with 16-byte aligned stores, and
    // windows-sys declares `CONTEXT` without that alignment: a by-value copy on
    // the stack can land 8 bytes off and fault (seen in a debug build).
    let mut aligned = Aligned16(context);
    let context = &mut aligned.0;
    frames.push(context.Rip);
    while frames.len() < MAX_FRAMES {
        if !step(context, low, high) || context.Rip == 0 {
            break;
        }
        frames.push(context.Rip);
    }
}

/// One frame up from `context`, of a thread whose stack is `low..high`; it must be 16-byte aligned ([`Aligned16`]).
/// False where the way up is lost.
fn step(context: &mut CONTEXT, low: usize, high: usize) -> bool {
    // Stop where reading the stack would fault inside this handler.
    let rsp = context.Rsp as usize;
    if rsp < low || rsp + 8 > high {
        return false;
    }
    let mut image = 0;
    // SAFETY: looks up the function table entry covering `Rip`, if any.
    let entry = unsafe { RtlLookupFunctionEntry(context.Rip, &mut image, null_mut()) };
    if entry.is_null() {
        // SAFETY: `rsp` is inside this thread's stack.
        context.Rip = unsafe { (rsp as *const u64).read() };
        context.Rsp += 8;
    } else {
        // A function that keeps a frame register is unwound through it:
        // RtlVirtualUnwind reads the stack at that register. Walking a
        // thread that was stopped anywhere (`stacks::dump_stacks`), the
        // register can hold anything, and the read faulted inside ntdll.
        // Stop where it does not point into this thread's stack.
        // SAFETY: `entry` is the table entry the lookup gave for `image`;
        // its unwind information lies in that image, the frame register
        // in the low four bits of its fourth byte.
        let frame_register = unsafe {
            let info = image as usize + (*entry).Anonymous.UnwindInfoAddress as usize;
            (info as *const u8).add(3).read() & 0x0F
        };
        if frame_register != 0 {
            let value = register(context, frame_register) as usize;
            if value < low || value >= high {
                return false;
            }
        }
        let (mut data, mut frame) = (null_mut(), 0);
        // SAFETY: `entry` belongs to `image`; the context is our copy.
        unsafe {
            RtlVirtualUnwind(
                UNW_FLAG_NHANDLER,
                image,
                context.Rip,
                entry,
                context,
                &mut data,
                &mut frame,
                null_mut(),
            )
        };
    }
    true
}

/// The general register an unwind code numbers `n` (0 rax .. 15 r15).
fn register(context: &CONTEXT, n: u8) -> u64 {
    match n {
        1 => context.Rcx,
        2 => context.Rdx,
        3 => context.Rbx,
        4 => context.Rsp,
        5 => context.Rbp,
        6 => context.Rsi,
        7 => context.Rdi,
        8 => context.R8,
        9 => context.R9,
        10 => context.R10,
        11 => context.R11,
        12 => context.R12,
        13 => context.R13,
        14 => context.R14,
        15 => context.R15,
        _ => context.Rax,
    }
}

/// [`unwind_into`] over a copy of a thread's stack: `copy` holds the bytes
/// from `context.Rsp` up (`len` of them, then zeros), taken while the
/// thread was suspended. Every address the unwind data makes it read is
/// then in the copy, never in a live stack the thread may have grown or
/// left (walking live threads read reserved stack pages and faulted).
/// Registers that point into the copied range are moved into the copy; a
/// frame register that points elsewhere ends the walk.
pub(crate) fn unwind_copy(context: CONTEXT, copy: &[u8], len: usize, frames: &mut Vec<u64>) {
    let mut aligned = Aligned16(context);
    let context = &mut aligned.0;
    frames.push(context.Rip);
    let (real_lo, buf_lo) = (context.Rsp as usize, copy.as_ptr() as usize);
    let (real_hi, buf_hi) = (real_lo + len, buf_lo + len);
    let moved = |x: u64| -> u64 {
        let x = x as usize;
        (if x >= real_lo && x < real_hi { x - real_lo + buf_lo } else { x }) as u64
    };
    let move_all = |c: &mut CONTEXT| {
        for r in [
            &mut c.Rbx, &mut c.Rbp, &mut c.Rsi, &mut c.Rdi, &mut c.R12, &mut c.R13, &mut c.R14,
            &mut c.R15,
        ] {
            *r = moved(*r);
        }
    };
    context.Rsp = buf_lo as u64;
    move_all(context);
    while frames.len() < MAX_FRAMES {
        let rsp = context.Rsp as usize;
        if rsp < buf_lo || rsp + 8 > buf_hi {
            break;
        }
        let mut image = 0;
        // SAFETY: looks up the function table entry covering `Rip`, if any.
        let entry = unsafe { RtlLookupFunctionEntry(context.Rip, &mut image, null_mut()) };
        if entry.is_null() {
            // SAFETY: `rsp` is inside the copy.
            context.Rip = unsafe { (rsp as *const u64).read_unaligned() };
            context.Rsp += 8;
        } else {
            // SAFETY: as in `unwind_into`.
            let frame_register = unsafe {
                let info = image as usize + (*entry).Anonymous.UnwindInfoAddress as usize;
                (info as *const u8).add(3).read() & 0x0F
            };
            if frame_register != 0 {
                let register = match frame_register {
                    1 => &mut context.Rcx,
                    2 => &mut context.Rdx,
                    3 => &mut context.Rbx,
                    5 => &mut context.Rbp,
                    6 => &mut context.Rsi,
                    7 => &mut context.Rdi,
                    8 => &mut context.R8,
                    9 => &mut context.R9,
                    10 => &mut context.R10,
                    11 => &mut context.R11,
                    12 => &mut context.R12,
                    13 => &mut context.R13,
                    14 => &mut context.R14,
                    15 => &mut context.R15,
                    _ => break,
                };
                *register = moved(*register);
                let at = *register as usize;
                if at < buf_lo || at >= buf_hi {
                    break;
                }
            }
            let (mut data, mut frame) = (null_mut(), 0);
            // SAFETY: `entry` belongs to `image`; the context is our copy and
            // its stack registers point into `copy`, whose zeros after `len`
            // take reads past the frames copied.
            unsafe {
                RtlVirtualUnwind(
                    UNW_FLAG_NHANDLER,
                    image,
                    context.Rip,
                    entry,
                    context,
                    &mut data,
                    &mut frame,
                    null_mut(),
                )
            };
            move_all(context);
        }
        if context.Rip == 0 {
            break;
        }
        frames.push(context.Rip);
    }
}

/// `module+rva`, or the bare address.
pub fn locate(address: usize) -> String {
    module_of(address).unwrap_or_else(|| format!("{address:#x}"))
}

fn module_of(address: usize) -> Option<String> {
    let (path, base) = module_path(address)?;
    let name = path.rsplit('\\').next().unwrap_or(&path);
    Some(format!("{name}+{:#x}", address - base))
}

/// The file of the module with `address`, and where it is loaded.
fn module_path(address: usize) -> Option<(String, usize)> {
    #[cfg(test)]
    tests_heap::wait_for_names();
    let mut module: HMODULE = std::ptr::null_mut();
    // SAFETY: looks up the module containing `address`; no reference taken.
    let found = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            address as *const u16,
            &mut module,
        )
    };
    if found == 0 {
        return None;
    }
    let mut path = [0u16; 260];
    // SAFETY: `module` is a loaded module; the buffer length is passed.
    let len = unsafe { GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) };
    Some((String::from_utf16_lossy(&path[..len as usize]), module as usize))
}

/// What is at `address`, for an access violation there: nothing, memory
/// reserved but never committed, a guard page, or the protection the access
/// broke (with the module, for an image's pages). Each points at a different
/// cause: a wild pointer, an allocation whose commit failed, a stack
/// overrun, a write to code or constants.
fn memory_at(address: usize, named: bool) -> String {
    use windows_sys::Win32::System::Memory::{
        MEM_FREE, MEM_IMAGE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE,
        PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY, PAGE_GUARD,
        PAGE_NOACCESS, PAGE_READONLY, PAGE_READWRITE, PAGE_WRITECOPY, VirtualQuery,
    };
    // SAFETY: a zeroed MEMORY_BASIC_INFORMATION is valid.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: reads the address space's bookkeeping, not `address` itself.
    let n = unsafe { VirtualQuery(address as *const _, &mut info, size_of_val(&info)) };
    if n == 0 {
        // Above the process's address space: Windows reports a
        // non-canonical address as all ones.
        return "outside the address space".into();
    }
    let protect = match info.State {
        MEM_FREE => return "nothing mapped there".into(),
        MEM_RESERVE => return "reserved, never committed".into(),
        _ if info.Protect & PAGE_GUARD != 0 => return "a guard page".into(),
        _ => match info.Protect & 0xff {
            PAGE_NOACCESS => "no access".into(),
            PAGE_READONLY => "read-only".into(),
            PAGE_READWRITE => "read-write".into(),
            PAGE_WRITECOPY => "copy-on-write".into(),
            PAGE_EXECUTE => "execute-only".into(),
            PAGE_EXECUTE_READ => "read-execute".into(),
            PAGE_EXECUTE_READWRITE => "read-write-execute".into(),
            PAGE_EXECUTE_WRITECOPY => "copy-on-write, executable".into(),
            _ => format!("protection {:#x}", info.Protect),
        },
    };
    match (named && info.Type == MEM_IMAGE).then(|| module_of(address)).flatten() {
        Some(module) => format!("{protect}, in {module}"),
        None => protect,
    }
}

#[path = "crash/first.rs"]
mod first;
#[path = "crash/words.rs"]
mod words;

/// Ends that left no record, each made in a process of its own (this test
/// program started again for that one test).
#[cfg(test)]
mod end_tests {
    use super::*;

    const CHILD: &str = "LARP_TEST_ENDS";

    /// Runs `how` in a child that writes its records to a file: what it wrote.
    fn record_of(test: &str, how: impl FnOnce()) -> Option<String> {
        if let Some(file) = std::env::var_os(CHILD) {
            log_crashes_to(file.into());
            report_crashes();
            how();
            return None;
        }
        let file = std::env::temp_dir().join(format!("larp-end-{}-{test}.log", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("crash::end_tests::{test}"), "--nocapture", "--test-threads=1"])
            .env(CHILD, &file)
            .output()
            .unwrap();
        assert!(!out.status.success(), "it was to end badly");
        let text = std::fs::read_to_string(&file)
            .unwrap_or_else(|_| panic!("no record: {:?}\n{}", out.status, String::from_utf8_lossy(&out.stderr)));
        let _ = std::fs::remove_file(&file);
        Some(text)
    }

    #[inline(never)]
    fn deeper(n: u64) -> u64 {
        let here = std::hint::black_box([n; 64]);
        if n == u64::MAX { 0 } else { deeper(n + 1) + std::hint::black_box(here[(n % 64) as usize]) }
    }

    /// A fault, and another as its report asks for memory, as with a damaged heap: 1.0.14 reported that one, faulted in the
    /// same way, and so on until the stack was gone. `also`: the thread kept for reports fails as well.
    fn twice(test: &str, also: bool) -> Option<String> {
        record_of(test, || {
            tests_heap::FAILS.store(if also { 2 } else { 1 }, Ordering::SeqCst);
            let t = std::thread::Builder::new().name("fails".into()).spawn(|| {
                // (The test program's own thread asks for memory too, until it waits.)
                std::thread::sleep(std::time::Duration::from_millis(200));
                tests_heap::HERE.store(first::this_thread(), Ordering::SeqCst);
                // SAFETY: none: on purpose.
                unsafe { std::ptr::without_provenance::<u32>(0x18).read_volatile() }
            });
            let _ = t.unwrap().join();
        })
    }

    #[test]
    fn a_fault_in_its_own_report_keeps_the_first() {
        if let Some(text) = twice("a_fault_in_its_own_report_keeps_the_first", false) {
            // The whole record, by the thread kept for it, in the place of the short one.
            assert_eq!(text.matches("unix time ").count(), 1, "{text}");
            let line = text.lines().nth(1).unwrap();
            assert!(line.starts_with("larp: unhandled exception 0xc0000005 at ") && line.contains("(read 0x18"), "{text}");
            assert!(text.contains("  rax ") && text.contains("  #1 "), "{text}");
            assert!(text.contains("report") && text.contains("0x28"), "the second is named: {text}");
        }
    }

    #[test]
    fn with_no_report_at_all_the_short_record_stays() {
        if let Some(text) = twice("with_no_report_at_all_the_short_record_stays", true) {
            assert_eq!(text.matches("unix time ").count(), 1, "{text}");
            let lines: Vec<&str> = text.lines().collect();
            assert!(lines[0].starts_with("unix time ") && lines[0].contains(&", process "), "{text}");
            assert!(lines[1].starts_with("larp: unhandled exception 0xc0000005 at ") && lines[1].contains("(read 0x18: thread "), "{text}");
            // What needs no memory is there all the same: the thread, the registers, the way up. The rest is not.
            assert!(lines[2].starts_with("  thread ") && lines[2].contains(" \"fails\", begun in "), "{text}");
            assert!(text.contains("\n  rax ") && text.contains("\n  r8 ") && text.contains("\n  #0 ") && text.contains("\n  #1 "), "{text}");
            assert!(!text.contains("  at rsp: ") && !text.contains("another program"), "{text}");
        }
    }

    /// The lock of the crash log is never let go: the first lines, the registers and the way up are there, each with the
    /// thread, then the full record behind them.
    #[test]
    fn a_fault_without_the_lock_is_recorded_all_the_same() {
        let text = record_of("a_fault_without_the_lock_is_recorded_all_the_same", || {
            let (has, had) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let lock = first::FileLock::take();
                has.send(lock.held()).unwrap();
                loop {
                    std::thread::park();
                }
            });
            assert!(had.recv().unwrap());
            // SAFETY: none: on purpose.
            let _ = unsafe { std::ptr::without_provenance::<u32>(0x18).read_volatile() };
        });
        if let Some(text) = text {
            let records: Vec<&str> = text.split("unix time ").collect();
            assert!(records.len() == 3 && records[0].is_empty(), "{text}");
            for record in &records[1..] {
                let line = record.lines().nth(1).unwrap();
                assert!(line.starts_with("larp: unhandled exception 0xc0000005 at ") && line.contains("(read 0x18"), "{text}");
                assert!(record.contains("\n  rax ") && record.contains("\n  #0 "), "{text}");
            }
            let thread = records[1].split_once(": thread ").unwrap().1.split(')').next().unwrap();
            assert!(records[1].contains(&format!("\n  thread {thread}")) && records[1].contains(&format!("\n  the way up of thread {thread}:\n  #0 ")), "{text}");
        }
    }

    /// A report was left without its end (somebody further out took a fault that came inside it), and its stack was used
    /// again. The next fault, deeper in it, is no second one of that report.
    #[test]
    fn a_report_left_without_its_end_does_not_hide_the_next_fault() {
        #[inline(never)]
        fn left(info: &EXCEPTION_POINTERS) {
            let here = 0u8;
            std::mem::forget(first::enter(info, first::this_thread(), std::ptr::from_ref(&here) as usize));
            assert!(under(info), "under it still");
        }
        #[inline(never)]
        fn under(_: &EXCEPTION_POINTERS) -> bool {
            std::hint::black_box([0u8; 256]);
            first::under_way().is_some()
        }
        let text = record_of("a_report_left_without_its_end_does_not_hide_the_next_fault", || {
            // SAFETY: plain data.
            let (mut record, mut context): (windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD, CONTEXT) = unsafe { std::mem::zeroed() };
            record.ExceptionCode = FATAL[0];
            let mut info = EXCEPTION_POINTERS { ExceptionRecord: &mut record, ContextRecord: &mut context };
            left(&info);
            info.ExceptionRecord = std::ptr::without_provenance_mut(0x10);
            std::hint::black_box(&mut info);
            #[inline(never)]
            fn fails(n: u32) -> u32 {
                // SAFETY: none: on purpose.
                if n == 0 { unsafe { std::ptr::without_provenance::<u32>(0x18).read_volatile() } } else { std::hint::black_box(fails(n - 1)) + 1 }
            }
            std::hint::black_box(fails(100));
        });
        if let Some(text) = text {
            assert_eq!(text.matches("unix time ").count(), 1, "{text}");
            assert!(text.contains("(read 0x18") && text.contains("  rax ") && !text.contains("failed itself"), "{text}");
        }
    }

    /// A fault in a function whose unwind data has its caller by a register that is lost: Windows' search for a handler
    /// reads there and faults, and so does the search for that one's.
    fn fault_with_no_way_out() {
        use windows_sys::Win32::System::Diagnostics::Debug::{IMAGE_RUNTIME_FUNCTION_ENTRY, RtlAddFunctionTable};
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};
        const CODE: [u8; 14] = [
            0x55, // push rbp
            0x48, 0x89, 0xE5, // mov rbp, rsp
            0x31, 0xED, // xor ebp, ebp
            0x8B, 0x04, 0x25, 0x18, 0, 0, 0,    // mov eax, [0x18]
            0xC3, // ret
        ];
        // Version 1, a prologue of 4 bytes, 2 codes, the frame in rbp: set at 4, rbp pushed at 1.
        const UNWIND: [u8; 8] = [1, 4, 2, 5, 4, 3, 1, 5 << 4];
        // SAFETY: a page of our own that stays, the code and its unwind data in it; the fault is on purpose.
        unsafe {
            let at = VirtualAlloc(std::ptr::null(), 0x1000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE).cast::<u8>();
            at.copy_from_nonoverlapping(CODE.as_ptr(), CODE.len());
            at.add(0x100).copy_from_nonoverlapping(UNWIND.as_ptr(), UNWIND.len());
            let entry = at.add(0x200).cast::<IMAGE_RUNTIME_FUNCTION_ENTRY>();
            entry.cast::<[u32; 3]>().write([0, CODE.len() as u32, 0x100]);
            assert!(RtlAddFunctionTable(entry, 1, at as u64));
            std::mem::transmute::<*mut u8, extern "system" fn()>(at)();
        }
    }

    #[test]
    fn a_search_for_a_handler_that_faults_itself_keeps_the_first_fault() {
        let text = record_of("a_search_for_a_handler_that_faults_itself_keeps_the_first_fault", || {
            let _ = std::thread::spawn(fault_with_no_way_out).join();
        });
        if let Some(text) = text {
            assert_eq!(text.matches("unix time ").count(), 1, "{text}");
            let line = text.lines().nth(1).unwrap();
            assert!(line.starts_with("larp: unhandled exception 0xc0000005 at ") && line.contains("(read 0x18"), "{text}");
            assert!(text.contains("  the search for its handler failed itself: 0xc0000005 at ") && !text.contains("0xc00000fd"), "{text}");
        }
    }

    /// A fault that was handled, whose record stands further out in the stack still, is not the one that is named: neither
    /// one of any code nor one in Windows' own.
    #[test]
    fn a_fault_handled_before_is_not_named_for_a_later_one() {
        let text = record_of("a_fault_handled_before_is_not_named_for_a_later_one", || {
            let _ = std::thread::spawn(|| {
                // SAFETY: plain data.
                let (mut record, mut context): (windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD, CONTEXT) = unsafe { std::mem::zeroed() };
                record.ExceptionCode = FATAL[0];
                // SAFETY: a module always there.
                record.ExceptionAddress = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(windows_sys::core::w!("ntdll.dll")) }.wrapping_byte_add(0x1000);
                record.ExceptionInformation[1] = 0x77;
                let info = EXCEPTION_POINTERS { ExceptionRecord: &mut record, ContextRecord: &mut context };
                // SAFETY: as an exception's.
                assert!(!unsafe { first::searching(std::hint::black_box(&info)) });
                fault_with_no_way_out();
                std::hint::black_box(&info);
            })
            .join();
        });
        if let Some(text) = text {
            assert_eq!(text.matches("unix time ").count(), 1, "{text}");
            let line = text.lines().nth(1).unwrap();
            assert!(line.contains("(read 0x18") && !text.contains("(read 0x77") && text.contains("  the search for its handler failed itself: "), "{text}");
        }
    }

    /// Faults that are handled, one in the call of the other, are no loop.
    #[test]
    fn faults_that_are_handled_deeper_and_deeper_go_on() {
        #[inline(never)]
        fn again(n: usize) -> usize {
            // SAFETY: plain data.
            let (mut record, mut context): (windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD, CONTEXT) = unsafe { std::mem::zeroed() };
            record.ExceptionCode = FATAL[0];
            record.ExceptionAddress = std::ptr::without_provenance_mut(0x1000);
            let info = EXCEPTION_POINTERS { ExceptionRecord: &mut record, ContextRecord: &mut context };
            // SAFETY: as an exception's.
            assert!(!unsafe { first::searching(&info) }, "{n}");
            if n == 0 { 0 } else { std::hint::black_box(again(n - 1)) + 1 }
        }
        assert_eq!(again(30), 30);
    }

    /// A fault in a module of Windows' own, as it writes to `at`.
    fn faults_in_windows(at: usize) {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
        // SAFETY: a module always there, and the C function of that name; the fault is on purpose.
        unsafe {
            let fill: unsafe extern "C" fn(usize, i32, usize) -> usize =
                std::mem::transmute(GetProcAddress(GetModuleHandleW(windows_sys::core::w!("ntdll.dll")), c"memset".as_ptr().cast()).unwrap());
            fill(at, 1, 4);
        }
    }

    /// The name takes the bare address's place in the short record, which stays here as no report can be made.
    #[test]
    fn the_name_is_put_in_the_short_record() {
        let text = record_of("the_name_is_put_in_the_short_record", || {
            let t = std::thread::spawn(|| {
                // (The test program's own thread asks for memory too, until it waits.)
                std::thread::sleep(std::time::Duration::from_millis(200));
                tests_heap::HERE.store(first::this_thread(), Ordering::SeqCst);
                tests_heap::FAILS.store(2, Ordering::SeqCst);
                faults_in_windows(0x18);
            });
            let _ = t.join();
        });
        if let Some(text) = text {
            let lines: Vec<&str> = text.lines().collect();
            assert!(text.matches("unix time ").count() == 1 && lines[0].starts_with("unix time "), "{text}");
            assert!(lines[1].starts_with("larp: unhandled exception 0xc0000005 at ntdll.dll+0x") && lines[1].ends_with(')'), "{text}");
            assert!(lines[lines.len() - 1].contains("failed itself"), "{text}");
            assert!(lines.iter().any(|l| l.starts_with("  #0  ntdll.dll+0x")), "{text}");
        }
    }

    /// Windows' loader never answers (its lock is held by a thread that is gone, say): the short record is there all the
    /// same, with the bare address of a fault in a module of Windows'. The report before it, of a fault that may still be
    /// handled, asks for no name either: not of the place, the way up, the page written to (an image's, here), nor of
    /// another program's filter.
    #[test]
    fn the_first_words_do_not_wait_for_a_name() {
        let text = record_of("the_first_words_do_not_wait_for_a_name", || {
            unsafe extern "system" fn others(_: *const EXCEPTION_POINTERS) -> i32 {
                EXCEPTION_CONTINUE_SEARCH
            }
            // SAFETY: a filter that does nothing; a module always there.
            let image = unsafe {
                SetUnhandledExceptionFilter(Some(others));
                windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(windows_sys::core::w!("ntdll.dll")) as usize
            };
            tests_heap::NO_NAMES.store(true, Ordering::SeqCst);
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_secs(2));
                // SAFETY: the end of this test's own process.
                unsafe {
                    use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
                    TerminateProcess(GetCurrentProcess(), 7);
                }
            });
            faults_in_windows(image);
        });
        if let Some(text) = text {
            assert_eq!(text.matches("unix time ").count(), 1, "{text}");
            assert!(text.contains("\n  rax ") && text.contains("\n  #0  0x7ff") && !text.contains("ntdll.dll"), "{text}");
            let line = text.lines().nth(1).unwrap();
            assert!(line.starts_with("larp: unhandled exception 0xc0000005 at 0x7ff") && line.contains(" (write 0x"), "{text}");
        }
    }

    /// On a thread as the title makes its own, with no room of its own kept.
    #[test]
    fn a_stack_overflow_leaves_a_record() {
        unsafe extern "system" fn run(_: *mut std::ffi::c_void) -> u32 {
            keep_overflow_room();
            deeper(0) as u32
        }
        let text = record_of("a_stack_overflow_leaves_a_record", || {
            use windows_sys::Win32::System::Threading::{CreateThread, WaitForSingleObject};
            // SAFETY: a plain thread, waited for.
            unsafe {
                let t = CreateThread(std::ptr::null(), 256 << 10, Some(run), std::ptr::null(), 0, null_mut());
                WaitForSingleObject(t, 30_000);
            }
        });
        if let Some(text) = text {
            assert!(text.contains("0xc00000fd") && text.contains("stack overflow"), "{text}");
            assert_eq!(text.matches("unix time ").count(), 1, "{text}");
        }
    }

    /// A fault with little of the stack left: its first lines are there, however little it is. (Each in a process of its own,
    /// which is told how much by the environment.)
    #[test]
    fn a_crash_near_the_end_of_the_stack_leaves_its_first_lines() {
        const LEFT: &str = "LARP_TEST_STACK_LEFT_KB";
        #[inline(never)]
        fn down(until: usize) -> u32 {
            let here = std::hint::black_box([0u8; 256]);
            if here.as_ptr() as usize > until {
                return down(until) + u32::from(std::hint::black_box(here[7]));
            }
            // SAFETY: none: on purpose.
            unsafe { std::ptr::without_provenance::<u32>(0x18).read_volatile() }
        }
        unsafe extern "system" fn run(left: *mut std::ffi::c_void) -> u32 {
            keep_overflow_room();
            let (mut low, mut high) = (0, 0);
            // SAFETY: this thread's stack bounds.
            unsafe { GetCurrentThreadStackLimits(&mut low, &mut high) };
            // (Below the room kept lies the page that is never given, above it the one that tells.)
            down(low + OVERFLOW_ROOM as usize + 0x2000 + left.addr())
        }
        for kb in ["2", "4", "8", "12", "16", "24", "40"] {
            if std::env::var_os(CHILD).is_none() {
                // SAFETY: read by this test's own children alone; Windows guards the environment itself.
                unsafe { std::env::set_var(LEFT, kb) };
            }
            let text = record_of("a_crash_near_the_end_of_the_stack_leaves_its_first_lines", || {
                use windows_sys::Win32::System::Threading::{CreateThread, WaitForSingleObject};
                let left = std::env::var(LEFT).unwrap().parse::<usize>().unwrap() << 10;
                // SAFETY: a plain thread, waited for.
                unsafe {
                    let t = CreateThread(std::ptr::null(), 256 << 10, Some(run), std::ptr::without_provenance(left), 0, null_mut());
                    WaitForSingleObject(t, 30_000);
                }
            });
            let Some(text) = text else { return };
            // (With next to nothing left Windows itself may run out as it hands over the fault, and says that. With the most
            // left it has room, and it is the fault's own record that is to be there.)
            let line = text.lines().nth(1).unwrap_or_default();
            assert!(text.starts_with("unix time "), "{kb} KB: {text}");
            assert!(["0xc0000005", "0xc00000fd"].iter().any(|code| line.starts_with(&format!("larp: unhandled exception {code} at "))), "{kb} KB: {text}");
            assert!(kb != "40" || line.contains(" 0xc0000005 at "), "{kb} KB: {text}");
            if kb == "24" {
                // (Past the test's capture, so that a run that passes shows it.)
                let _ = std::io::Write::write_all(&mut std::io::stderr(), format!("with {kb} KB of the stack left: {line}\n").as_bytes());
            }
        }
    }

    #[test]
    fn an_empty_pointer_with_one_bit_set_is_told() {
        assert_eq!([0x8_0000_0000, 0x8_0000_00b0, 0x2_0000_000c].map(stray_bit), [Some(35), Some(35), Some(33)]);
        assert_eq!([0, 0x18, 0x5be_c05d_9600, 0xd_0000_00aa, 0x8_0002_0000, 0x8000_0000_0000].map(stray_bit), [None; 6]);
        let log = "unix time 1, process 2\nlarp: unhandled exception 0xc0000005 at title.dll+0x1 (read 0x800000008: reserved, never committed)\n  rax 0x0\n\
            larp: unhandled exception 0xc0000005 at title.dll+0x2 (write 0x800000000: reserved, never committed)\n\
            larp: unhandled exception 0xc0000005 at title.dll+0x3 (read 0x0: nothing mapped there)\n\
            larp: unhandled exception 0xc0000374 at ntdll.dll+0x4 (memory of the heap was written over: by whom, the frames below need not say)\n";
        let before = with_stray_bit(log.as_bytes(), 35);
        assert_eq!(before, ["title.dll+0x1", "title.dll+0x2"]);
        assert!(with_stray_bit(log.as_bytes(), 33).is_empty());
        assert!(stray_bit_said(35, "title.dll+0x1", &before).contains("2 earlier"));
        // At one place alone, once or more: not said.
        assert!(!stray_bit_said(35, "title.dll+0x1", &[]).contains("faulty"));
        assert!(!stray_bit_said(35, "title.dll+0x1", &[before[0].clone(), before[0].clone()]).contains("faulty"));
    }

    /// The title's watchdog writes to nothing: the record has the threads the frame waits for.
    #[test]
    fn a_watchdogs_record_has_the_frames_threads() {
        let text = record_of("a_watchdogs_record_has_the_frames_threads", || {
            for name in ["title render", "title other"] {
                std::thread::Builder::new().name(name.into()).spawn(|| std::thread::sleep(std::time::Duration::from_secs(60))).unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
            // SAFETY: none: on purpose.
            unsafe { std::ptr::without_provenance_mut::<u32>(0).write_volatile(1) };
        });
        if let Some(text) = text {
            assert!(text.contains("\"title render\"") && !text.contains("\"title other\""), "{text}");
            // The launcher reads a record's first two lines.
            let mut lines = text.lines();
            assert!(lines.next().is_some_and(|l| l.starts_with("unix time ")), "{text}");
            assert!(lines.next().is_some_and(|l| l.starts_with("larp: unhandled exception 0xc0000005 at ")), "{text}");
            assert!(text.find("  rax ") < text.find("\"title render\""), "the stacks come behind the record: {text}");
        }
    }

    /// As a thread at its very end, whose thread-locals are taken away: a handler that touched one faulted
    /// in itself, again and again, and Windows named the handler, not the place.
    #[test]
    fn a_fault_without_thread_locals_leaves_a_record() {
        #[inline(never)]
        unsafe extern "system" fn run(_: *mut std::ffi::c_void) -> u32 {
            // SAFETY: none: this thread's array is taken away, then nothing is read, on purpose.
            unsafe {
                std::arch::asm!("mov gs:[0x58], {}", in(reg) 0usize);
                std::ptr::without_provenance::<u32>(0x18).read_volatile()
            }
        }
        let text = record_of("a_fault_without_thread_locals_leaves_a_record", || {
            use windows_sys::Win32::System::Threading::{CreateThread, WaitForSingleObject};
            // SAFETY: a plain thread, waited for.
            unsafe {
                let t = CreateThread(std::ptr::null(), 0, Some(run), std::ptr::null(), 0, null_mut());
                WaitForSingleObject(t, 30_000);
            }
        });
        if let Some(text) = text {
            assert!(text.contains("unhandled exception 0xc0000005") && text.contains("read 0x18"), "{text}");
            assert_eq!(text.matches("unix time ").count(), 1, "{text}");
        }
    }

    #[test]
    fn a_damaged_heap_leaves_a_record() {
        let text = record_of("a_damaged_heap_leaves_a_record", || {
            use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapAlloc, HeapFree};
            // SAFETY: none: the same memory is given back twice, on purpose.
            unsafe {
                let at = HeapAlloc(GetProcessHeap(), 0, 4000);
                HeapFree(GetProcessHeap(), 0, at);
                HeapFree(GetProcessHeap(), 0, at);
            }
        });
        if let Some(text) = text {
            assert!(text.contains("0xc0000374") && text.contains("\n  the damage: "), "{text}");
            assert_eq!(text.matches("unix time ").count(), 1, "{text}");
        }
    }

    /// From here on no thread gets memory once this one asked for some.
    fn no_report() {
        tests_heap::HERE.store(first::this_thread(), Ordering::SeqCst);
        tests_heap::FAILS.store(2, Ordering::SeqCst);
    }

    #[test]
    fn a_damaged_heap_is_told_where_no_report_can_be_made() {
        let text = record_of("a_damaged_heap_is_told_where_no_report_can_be_made", || {
            use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapAlloc, HeapFree};
            // SAFETY: none: the same memory is given back twice, on purpose.
            unsafe {
                let at = HeapAlloc(GetProcessHeap(), 0, 4000);
                HeapFree(GetProcessHeap(), 0, at);
                no_report();
                HeapFree(GetProcessHeap(), 0, at);
            }
        });
        if let Some(text) = text {
            assert!(text.lines().nth(1).unwrap().contains("0xc0000374") && !text.contains("  at rsp: "), "{text}");
            assert!(text.contains("\n  the damage: ") && text.contains("\n  #1 "), "{text}");
        }
    }

    #[test]
    fn a_failed_division_is_told_where_no_report_can_be_made() {
        let text = record_of("a_failed_division_is_told_where_no_report_can_be_made", || {
            no_report();
            // SAFETY: none: 2 to the 65th by 2, whose result has no room, on purpose.
            unsafe { std::arch::asm!("div {}", in(reg) 2u64, inout("rax") 0u64 => _, inout("rdx") 2u64 => _) };
        });
        if let Some(text) = text {
            assert!(text.lines().nth(1).unwrap().contains("unhandled exception 0xc000009") && !text.contains("  at rsp: "), "{text}");
            assert!(text.contains("\n  the division: 36893488147419103232 by 2: the result does not fit 64 bits"), "{text}");
        }
    }

    /// The list of free blocks of our allocator is written over, and the next to ask for one fails: its page is told, and
    /// that the list is wrong.
    #[test]
    fn a_damaged_list_of_our_allocators_is_told_where_no_report_can_be_made() {
        let text = record_of("a_damaged_list_of_our_allocators_is_told_where_no_report_can_be_made", || {
            use std::alloc::{GlobalAlloc, Layout};
            let layout = Layout::from_size_align(768, 8).unwrap();
            // SAFETY: none: blocks are written to after they were given back, on purpose. (Every second one, so that
            // their pages stay.)
            unsafe {
                let all: Vec<*mut u8> = (0..4000).map(|_| mimalloc::MiMalloc.alloc(layout)).collect();
                for at in all.iter().step_by(2) {
                    mimalloc::MiMalloc.dealloc(*at, layout);
                    at.cast::<u64>().write(0x0003_87FF_FBE4_0000);
                }
                no_report();
                for _ in 0..4000 {
                    std::hint::black_box(mimalloc::MiMalloc.alloc(layout));
                }
            }
        });
        if let Some(text) = text {
            assert!(text.lines().nth(1).unwrap().contains("0xc0000005") && !text.contains("  at rsp: "), "{text}");
            // (Another register may lead to a block of another page.)
            let mut pages = text.lines().filter(|l| l.starts_with("  our allocator, by "));
            assert!(pages.any(|page| page.contains(", blocks of 0x300 bytes from 0x") && page.contains("0x387fffbe40000, which is no block of it")), "{text}");
        }
    }

    /// The part of a mod that failed is a thread of its own: its file is named in both ways.
    #[test]
    fn a_crash_in_a_part_of_a_mod_says_so_in_words() {
        use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
        use windows_sys::Win32::System::Threading::{CreateThread, WaitForSingleObject};
        let test = "a_crash_in_a_part_of_a_mod_says_so_in_words";
        let part = || {
            let log = std::path::PathBuf::from(std::env::var_os(CHILD).unwrap());
            let dll = std::env::temp_dir().join(format!("a-mod-{}.dll", log.file_stem().unwrap().to_str().unwrap()));
            std::fs::copy(r"C:\Windows\System32\msvcrt.dll", &dll).unwrap();
            let wide: Vec<u16> = dll.to_str().unwrap().encode_utf16().chain([0]).collect();
            // SAFETY: a Windows DLL under another name; its `strlen` as a thread, of a place where nothing is.
            unsafe {
                let start = GetProcAddress(LoadLibraryW(wide.as_ptr()), c"strlen".as_ptr().cast()).unwrap();
                let start = std::mem::transmute::<_, unsafe extern "system" fn(*mut std::ffi::c_void) -> u32>(start);
                let t = CreateThread(std::ptr::null(), 0, Some(start), std::ptr::without_provenance(0x18), 0, null_mut());
                WaitForSingleObject(t, 30_000);
            }
        };
        if let Some(text) = record_of(test, part) {
            let name = format!("a-mod-larp-end-{}-{test}.dll", std::process::id());
            let _ = std::fs::remove_file(std::env::temp_dir().join(&name));
            assert!(text.lines().any(|l| l.starts_with("  thread ") && l.contains(", begun in a-mod-larp-end-")), "{text}");
            assert!(text.contains(&format!("\n  another program's file: {name}\n  the crash happened in {name}; that file is not part of LumeGX\n")), "{text}");
        }
    }

    #[test]
    fn a_crash_is_recorded_though_a_mod_took_the_filter() {
        unsafe extern "system" fn quiet(_: *const EXCEPTION_POINTERS) -> i32 {
            std::process::exit(7)
        }
        let text = record_of("a_crash_is_recorded_though_a_mod_took_the_filter", || {
            // SAFETY: a filter that ends the process with no word, as some
            // mods' and overlays' do; then a read of nothing.
            unsafe {
                SetUnhandledExceptionFilter(Some(quiet));
                std::ptr::without_provenance::<u8>(8).read_volatile();
            }
        });
        if let Some(text) = text {
            assert!(text.contains("unhandled exception 0xc0000005"), "{text}");
        }
    }

    #[test]
    fn a_record_names_another_programs_file() {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, LoadLibraryW};
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let mod_file = std::env::temp_dir().join(format!("a-mod-{}.dll", std::process::id()));
        std::fs::copy(r"C:\Windows\System32\version.dll", &mod_file).unwrap();
        // SAFETY: a Windows DLL under another name, and one always loaded.
        let (other, windows) = unsafe { (LoadLibraryW(wide(mod_file.to_str().unwrap()).as_ptr()), GetModuleHandleW(wide("kernel32.dll").as_ptr())) };
        assert!(!other.is_null());
        let (other, windows) = (other as u64 + 0x1000, windows as u64 + 0x1000);
        let ours = first::begun as *const () as u64;
        let name = mod_file.file_name().unwrap().to_str().unwrap();
        // What is said of it in words, with the name as `X`.
        let said = |frames: &[u64], begun: u64, code: i32| {
            let file = first::foreign(frames, begun as usize)?;
            let mut said = String::new();
            first::foreign_said(&mut said, &file, code);
            let words = said.strip_prefix(&format!("  another program's file: {name}\n  ")).unwrap_or_else(|| panic!("{said}"));
            Some(words.strip_suffix("; that file is not part of LumeGX\n").unwrap_or_else(|| panic!("{said}")).replace(name, "X"))
        };
        let fault = EXCEPTION_ACCESS_VIOLATION;
        assert_eq!(said(&[other, ours], ours, fault).as_deref(), Some("the crash happened in X"));
        // An overlay around a present is on every way up: no more is said than that it called.
        assert_eq!(said(&[windows, other, ours], ours, fault).as_deref(), Some("the crash happened in code that X had called: Windows', a driver's or another's"));
        assert_eq!(said(&[windows, ours, other], other, fault), None);
        assert_eq!(said(&[windows], 0, fault), None);
        // Windows alone on the way up: whose thread it is.
        assert_eq!(said(&[windows], other, fault).as_deref(), Some("the crash happened in Windows' code or a driver's, on a thread that X began"));
        assert_eq!(said(&[windows], ours, fault), None);
        // Whoever notices a damaged heap need not have damaged it.
        assert_eq!(said(&[windows, other], ours, HEAP_CORRUPTION).as_deref(), Some("the damaged heap was noticed at a call of X; who damaged it is not known"));
        assert_eq!(said(&[windows], other, HEAP_CORRUPTION).as_deref(), Some("the damaged heap was noticed on a thread that X began; who damaged it is not known"));
    }

    #[test]
    fn a_record_names_the_dll_that_was_not_there() {
        use windows_sys::Win32::System::Diagnostics::Debug::RaiseException;
        // `DelayLoadInfo`: its size, two pointers, the DLL's name, by name or not, the function, two handles, the error.
        let (dll, function) = (c"missing-one.dll", c"MakeSomething");
        let mut info = [72u64, 0, 0, dll.as_ptr() as u64, 1, function.as_ptr() as u64, 0, 0, 126];
        let at = info.as_ptr() as usize;
        let text = record_of("a_record_names_the_dll_that_was_not_there", || {
            // SAFETY: one parameter, as the C++ runtime passes it.
            unsafe { RaiseException(DELAY_LOAD[0] as u32, 0, 1, &at) };
        });
        if let Some(text) = text {
            let said = "(a DLL loaded at its first use could not be loaded: missing-one.dll, for MakeSomething; Windows' error 126)";
            assert!(text.lines().any(|l| l.starts_with("larp: unhandled exception 0xc06d007e at ") && l.ends_with(said)), "{text}");
        }
        info[4] = 0;
        info[5] = 17;
        assert_eq!(loaded_late(info.as_ptr() as usize).as_deref(), Some("missing-one.dll, for number 17; Windows' error 126"));
        // Pointers that lead nowhere, and a record that is none.
        (info[3], info[4], info[5]) = (8, 1, u64::MAX);
        assert_eq!(
            loaded_late(info.as_ptr() as usize).as_deref(),
            Some("a DLL with no readable name, for a function with no readable name; Windows' error 126")
        );
        info[0] = 0;
        assert_eq!(loaded_late(info.as_ptr() as usize), None);
        assert_eq!((loaded_late(0), loaded_late(usize::MAX - 8)), (None, None));
    }

    #[test]
    fn a_record_shows_what_the_registers_point_to() {
        let words = [1u64, 2, 3, 4, 5, 6, 7, 0xABC];
        // SAFETY: a zeroed context is valid.
        let mut context: CONTEXT = unsafe { std::mem::zeroed() };
        context.Rcx = words.as_ptr() as u64;
        context.R12 = 0x300;
        assert_eq!(pointed_to(&context), "  at rcx: 0x1 0x2 0x3 0x4 0x5 0x6 0x7 0xabc\n");
        // A path is not shown, nor a place that is not there read.
        let mut path = [0u64; 8];
        for (to, from) in path.iter_mut().zip(br"C:\Users\somebody\a file.txt".chunks_exact(8)) {
            *to = u64::from_le_bytes(from.try_into().unwrap());
        }
        (context.Rcx, context.Rdx) = (path.as_ptr() as u64, 0x7FFF_FFFF_0000);
        assert_eq!(pointed_to(&context), "  at rcx: left out, as it looks like text\n");
    }

    #[test]
    fn a_record_names_the_damaged_game_files() {
        note_damaged_file(r"g:\.\data\ttdb\x.ttpf", 342_048);
        note_damaged_file(r"g:\levels.rpf", 5);
        note_damaged_file(r"g:\levels.rpf", 9);
        assert_eq!(damaged_files(), "  damaged game file: levels.rpf (at 9)\n  damaged game file: data\\ttdb\\x.ttpf (at 342048)\n");
    }

    #[test]
    fn the_damaged_file_met_last_comes_first_and_the_oldest_goes() {
        let mut damaged: Damaged = [const { None }; DAMAGED_KEPT];
        let names = |damaged: &Damaged| -> Vec<String> { damaged.iter().flatten().map(|(f, at)| format!("{f} {at}")).collect() };
        assert_eq!(damaged_lines(&damaged), "");
        for i in 1..=5 {
            keep_damaged(&mut damaged, format!("f{i}"), i);
        }
        // (A player's record had four files, and not the fifth, which ended the run.)
        assert_eq!(names(&damaged), ["f5 5", "f4 4", "f3 3", "f2 2", "f1 1"]);
        // One met again comes to the front, once; with no place in it the one before stays.
        keep_damaged(&mut damaged, "f2".into(), 0);
        keep_damaged(&mut damaged, "f4".into(), 44);
        assert_eq!(names(&damaged), ["f4 44", "f2 2", "f5 5", "f3 3", "f1 1"]);
        for i in 6..=30 {
            keep_damaged(&mut damaged, format!("f{i}"), i);
        }
        let kept = names(&damaged);
        assert_eq!((kept.len(), kept[0].as_str(), kept[DAMAGED_KEPT - 1].as_str()), (DAMAGED_KEPT, "f30 30", "f15 15"));
        assert_eq!(damaged_lines(&damaged).lines().count(), DAMAGED_KEPT);
    }
}

/// The tests' heap: Windows', but for the threads that are to fail in it.
#[cfg(test)]
mod tests_heap {
    use super::*;
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::AtomicU32;

    /// 1: the thread [`HERE`] faults as it asks for memory; 2: any does, once that one has.
    pub(super) static FAILS: AtomicU32 = AtomicU32::new(0);
    pub(super) static HERE: AtomicU32 = AtomicU32::new(0);
    static FAILED: AtomicBool = AtomicBool::new(false);
    /// Asking for a module's name never returns.
    pub(super) static NO_NAMES: AtomicBool = AtomicBool::new(false);

    /// In every way here that asks Windows' loader for a module.
    pub(super) fn wait_for_names() {
        while NO_NAMES.load(Ordering::SeqCst) {
            std::thread::park();
        }
    }

    struct Heap;
    // SAFETY: Windows' heap.
    unsafe impl GlobalAlloc for Heap {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let fails = FAILS.load(Ordering::Relaxed);
            if fails != 0 {
                let here = HERE.load(Ordering::Relaxed);
                if here != 0 && (here == first::this_thread() || fails == 2 && FAILED.load(Ordering::Relaxed)) {
                    FAILED.store(true, Ordering::Relaxed);
                    // SAFETY: none: on purpose, as a damaged list of free memory.
                    unsafe { std::ptr::without_provenance::<u32>(0x28).read_volatile() };
                }
            }
            // SAFETY: the caller's.
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
            // SAFETY: the caller's.
            unsafe { System.dealloc(at, layout) }
        }
    }
    #[global_allocator]
    static HEAP: Heap = Heap;
}

#[cfg(test)]
mod record_tests {
    /// The launcher and `larp run` (other builds' too) find a record by its first
    /// line's start and take what ended the run from the line after it.
    #[test]
    fn a_record_names_its_run_on_the_line_the_readers_know() {
        let mut out = Vec::new();
        super::write_record(&mut out, 100, ", LumeGX 1.0.12 (commit 0123456789ab), run r", ", card, driver 1.2", "larp: x\n  #0 y").unwrap();
        let text = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        let process = std::process::id();
        assert_eq!(lines[0], format!("unix time 100, process {process}, LumeGX 1.0.12 (commit 0123456789ab), run r, card, driver 1.2"));
        assert_eq!(lines[1..], ["larp: x", "  #0 y"]);
    }

    /// What is written ahead of a report's end stands alone until the whole one is there, and stays where anything else
    /// came behind it. (In a process of its own: the crash log is set once.)
    #[test]
    fn a_record_ahead_gives_way_to_the_whole_one_alone() {
        const FILE: &str = "LARP_TEST_RECORD_AHEAD";
        if let Some(file) = std::env::var_os(FILE) {
            let file = std::path::PathBuf::from(file);
            super::log_crashes_to(file.clone());
            let said = || {
                let text = std::fs::read_to_string(&file).unwrap();
                assert!(text.lines().next().unwrap().starts_with("unix time "), "{text}");
                text.lines().filter(|l| l.starts_with("larp: ")).map(str::to_owned).collect::<Vec<_>>()
            };
            super::log_crash_ahead("larp: loss, a long one at first");
            assert_eq!(said(), ["larp: loss, a long one at first"]);
            super::log_crash_ahead("larp: loss 2");
            assert_eq!(said(), ["larp: loss 2"]);
            super::log_crash_whole("larp: whole");
            assert_eq!(said(), ["larp: whole"]);
            super::log_crash_ahead("larp: loss 3");
            super::log_crash("larp: another");
            assert_eq!(said(), ["larp: whole", "larp: loss 3", "larp: another"]);
            super::log_crash_whole("larp: whole 3");
            assert_eq!(said(), ["larp: whole", "larp: loss 3", "larp: another", "larp: whole 3"]);
            return;
        }
        let file = std::env::temp_dir().join(format!("larp-ahead-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let ran = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["a_record_ahead_gives_way_to_the_whole_one_alone", "--nocapture"])
            .env(FILE, &file)
            .output()
            .unwrap();
        let _ = std::fs::remove_file(&file);
        assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
    }

    /// A crash log of this test's own, and the text in it.
    fn log_of(name: &str) -> (std::path::PathBuf, impl Fn() -> String) {
        let file = std::env::temp_dir().join(format!("larp-{name}-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let of = file.clone();
        (file, move || std::fs::read_to_string(&of).unwrap())
    }

    /// Two write at once, one of them without the lock, and each is stopped where the other can do the most harm: what
    /// either wrote stays whole.
    #[test]
    fn a_record_written_without_the_lock_is_never_lost() {
        use super::first::{append, over};
        let (file, text) = log_of("both");
        let behind = std::fs::OpenOptions::new().create(true).append(true).open(&file).unwrap();
        let f = std::fs::OpenOptions::new().write(true).open(&file).unwrap();
        let tail = b"unix time 2\nlarp: tail\n";
        let new = |n: usize| format!("unix time 3\nlarp: new {}\n", "n".repeat(n));
        for n in [0, 5_000] {
            // Whoever has the lock saw the record as the file's end, and stops; then the other appends.
            f.set_len(0).unwrap();
            append(&behind, b"unix time 0\n").unwrap();
            let at = append(&behind, format!("unix time 1\nlarp: old {}\n", "o".repeat(100)).as_bytes()).unwrap();
            append(&behind, tail).unwrap();
            let new = new(n);
            let now = over(&f, &behind, at, new.as_bytes()).unwrap();
            let all = text();
            assert!(all.starts_with("unix time 0\n") && all.contains("\nunix time 2\nlarp: tail\n") && all.contains(&format!("\n{new}")), "{all}");
            assert_eq!(&all.as_bytes()[now[0] as usize..][..new.len()], new.as_bytes());
            // The other way round: the one without it has the file open, and stops; the record is written over, then it appends.
            f.set_len(0).unwrap();
            let at = append(&behind, format!("unix time 1\nlarp: old {}\n", "o".repeat(100)).as_bytes()).unwrap();
            let waits = std::fs::OpenOptions::new().append(true).open(&file).unwrap();
            let now = over(&f, &behind, at, new.as_bytes()).unwrap();
            let end = append(&waits, tail).unwrap();
            let all = text();
            assert!(now[0] == 0 && now[1] == end[0] && end[1] == all.len() as u64, "{now:?} {end:?} {all}");
            assert!(all.starts_with(&new) && all.ends_with("\nunix time 2\nlarp: tail\n") && !all.contains("old"), "{all}");
            assert!(all[new.len()..now[1] as usize].trim().is_empty(), "{all}");
        }
        let _ = std::fs::remove_file(&file);
    }

    /// A record that comes behind any part of the blank lines is found as the launcher finds one: by the start of its line.
    #[test]
    fn a_record_behind_a_part_of_the_blank_lines_is_found() {
        use super::first::{append, blanks};
        let (file, text) = log_of("blank");
        let behind = std::fs::OpenOptions::new().create(true).append(true).open(&file).unwrap();
        for n in [1u64, 2, 1023, 1024, 1025, 5_000] {
            std::fs::OpenOptions::new().write(true).open(&file).unwrap().set_len(0).unwrap();
            append(&behind, b"unix time 0, process 1\nlarp: old\n").unwrap();
            let (mut parts, mut bytes) = (0u64, 0u64);
            blanks(n, |b| {
                (parts, bytes) = (parts + 1, bytes + b.len() as u64);
                append(&behind, b).is_some() && append(&behind, format!("unix time {parts}, process 1\nlarp: tail {parts}\n").as_bytes()).is_some()
            })
            .unwrap();
            let all = text();
            let lines: Vec<&str> = all.lines().collect();
            // (`services::newest_in` of the launcher: such a line, and what ended the run in the next.)
            let found: Vec<&str> = (0..lines.len()).filter(|&i| lines[i].strip_prefix("unix time ").is_some_and(|l| l.contains(','))).map(|i| lines[i + 1]).collect();
            let want: Vec<String> = std::iter::once("larp: old".to_owned()).chain((1..=parts).map(|p| format!("larp: tail {p}"))).collect();
            assert_eq!(found, want, "{n}");
            assert_eq!((bytes, parts), (n, n.div_ceil(1024)));
        }
        let _ = std::fs::remove_file(&file);
    }

    /// The lock is not to be had: the record is there all the same, behind the others, and nothing that was there is
    /// written over, neither then nor by the next that has it. (In a process of its own: the crash log is set once.)
    #[test]
    fn without_the_lock_a_record_goes_behind_and_none_is_lost() {
        const FILE: &str = "LARP_TEST_NO_LOCK";
        if let Some(file) = std::env::var_os(FILE) {
            let file = std::path::PathBuf::from(file);
            super::log_crashes_to(file.clone());
            let said = || {
                let text = std::fs::read_to_string(&file).unwrap();
                text.lines().filter(|l| l.starts_with("larp: ")).map(str::to_owned).collect::<Vec<_>>()
            };
            // Another thread has it as `f` runs.
            let without = |f: &dyn Fn()| {
                let (has, had) = std::sync::mpsc::channel();
                let (go, gone) = std::sync::mpsc::channel::<()>();
                std::thread::scope(|s| {
                    s.spawn(move || {
                        let lock = super::first::FileLock::take();
                        has.send(lock.held()).unwrap();
                        let _ = gone.recv();
                    });
                    assert!(had.recv().unwrap());
                    let began = std::time::Instant::now();
                    f();
                    assert!(began.elapsed() < std::time::Duration::from_secs(10), "{:?}", began.elapsed());
                    drop(go);
                });
            };
            // The thread that has it does not wait for itself.
            {
                let lock = super::first::FileLock::take();
                let began = std::time::Instant::now();
                assert!(lock.held() && !super::first::FileLock::take().held());
                assert!(began.elapsed() < std::time::Duration::from_millis(150), "{:?}", began.elapsed());
            }
            // None ahead.
            without(&|| super::log_crash_ahead("larp: a"));
            assert_eq!(said(), ["larp: a"]);
            super::log_crash_whole("larp: b");
            assert_eq!(said(), ["larp: a", "larp: b"], "that one was not said to be ahead");
            // One ahead, and another early one, then the whole one.
            super::log_crash_ahead("larp: c");
            without(&|| super::log_crash_ahead("larp: d"));
            super::log_crash_whole("larp: e");
            assert_eq!(said(), ["larp: a", "larp: b", "larp: c", "larp: d", "larp: e"]);
            // One ahead, and the whole one without the lock. What is ahead stays known, but is the end no more.
            super::log_crash_ahead("larp: f");
            without(&|| super::log_crash_whole("larp: g"));
            super::log_crash_whole("larp: h");
            assert_eq!(said()[5..], ["larp: f", "larp: g", "larp: h"]);
            // With it again, all is as before.
            super::log_crash_ahead("larp: i");
            super::log_crash_whole("larp: j");
            assert_eq!(said()[8..], ["larp: j"]);
            return;
        }
        let (file, _) = log_of("no-lock");
        let ran = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["without_the_lock_a_record_goes_behind_and_none_is_lost", "--nocapture"])
            .env(FILE, &file)
            .output()
            .unwrap();
        let _ = std::fs::remove_file(&file);
        assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
    }

    /// A process stopped at once behind the early record, as a driver does it: the record is there, and the play log says so.
    #[test]
    fn a_record_ahead_is_noted_though_the_process_is_stopped() {
        const FILE: &str = "LARP_TEST_STOPPED_AHEAD";
        if let Some(file) = std::env::var_os(FILE) {
            super::log_crashes_to(file.into());
            super::log_crash_ahead("larp: loss");
            std::process::abort();
        }
        let file = std::env::temp_dir().join(format!("larp-stopped-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let ran = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["a_record_ahead_is_noted_though_the_process_is_stopped", "--nocapture"])
            .env(FILE, &file)
            .output()
            .unwrap();
        let record = std::fs::read_to_string(&file).unwrap_or_default();
        let _ = std::fs::remove_file(&file);
        let play = String::from_utf8_lossy(&ran.stderr);
        assert!(!ran.status.success() && record.contains("\nlarp: loss\n"), "{record}");
        assert!(play.lines().any(|l| l == larp_core::runlog::record_noted().trim_end()), "{play}");
    }

    /// A panic that ends only the work it was in is told to whoever asked for that work, with its place, and leaves no record;
    /// any other does.
    #[test]
    fn a_caught_panic_leaves_no_record() {
        let file = std::env::temp_dir().join(format!("larp-caught-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&file);
        super::log_crashes_to(file.clone());
        let records = |of: &str| std::fs::read_to_string(&file).unwrap_or_default().matches(of).count();
        let said = std::thread::spawn(|| larp_core::caught::run(|| -> () { panic!("in work of its own") })).join().unwrap().unwrap_err();
        assert!(said.contains("crash.rs:") && said.contains("in work of its own"), "{said}");
        assert_eq!(records("in work of its own"), 0);
        assert!(std::thread::spawn(|| panic!("caught by nobody")).join().is_err());
        assert_eq!(records("caught by nobody"), 1);
        let _ = std::fs::remove_file(&file);
    }

    /// A second panic while the first is on its way to who catches it ends the program: both are in the record. (In a process of
    /// its own, which it ends.)
    #[test]
    fn a_second_panic_while_one_is_caught_leaves_a_record() {
        const FILE: &str = "LARP_TEST_SECOND_PANIC";
        struct Second;
        impl Drop for Second {
            fn drop(&mut self) {
                panic!("the second, in a drop");
            }
        }
        if let Some(file) = std::env::var_os(FILE) {
            super::log_crashes_to(file.into());
            let _ = larp_core::caught::run(|| {
                let _second = Second;
                panic!("the first, to be caught")
            });
            return;
        }
        let file = std::env::temp_dir().join(format!("larp-second-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let ended = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "crash::record_tests::a_second_panic_while_one_is_caught_leaves_a_record", "--nocapture"])
            .env(FILE, &file)
            .output()
            .unwrap();
        let record = std::fs::read_to_string(&file).unwrap_or_default();
        let _ = std::fs::remove_file(&file);
        assert!(!ended.status.success(), "the program ends");
        assert!(record.contains("the second, in a drop") && record.contains("the first, to be caught"), "{record}");
    }

    /// Threads that fail together each open the file and append their record.
    #[test]
    fn records_written_at_once_stay_whole() {
        const THREADS: usize = 8;
        const EACH: usize = 40;
        let file = std::env::temp_dir().join(format!("larp-records-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let text = |thread: usize| format!("larp: thread {thread}{}", format!("\n  #0 frame of {thread}").repeat(40));
        let start = std::sync::Barrier::new(THREADS);
        std::thread::scope(|s| {
            for thread in 0..THREADS {
                let (file, start) = (&file, &start);
                s.spawn(move || {
                    let text = text(thread);
                    start.wait();
                    for _ in 0..EACH {
                        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(file).unwrap();
                        super::write_record(&mut f, 100, ", LumeGX", ", card", &text).unwrap();
                    }
                });
            }
        });
        let all = std::fs::read_to_string(&file).unwrap();
        let _ = std::fs::remove_file(&file);
        let first = format!("unix time 100, process {}, LumeGX, card\n", std::process::id());
        let mut count = [0; THREADS];
        for record in all.split_inclusive(&first).skip(1) {
            let body = record.strip_suffix(&first).unwrap_or(record);
            let thread = (0..THREADS).find(|&t| body == format!("{}\n", text(t)));
            count[thread.unwrap_or_else(|| panic!("a mixed record: {body}"))] += 1;
        }
        assert_eq!(count, [EACH; THREADS]);
    }
}
