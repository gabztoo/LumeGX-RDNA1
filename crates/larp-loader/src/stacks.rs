//! Where every thread is: `LARP_STACKS=<seconds>[,<seconds>...]` prints
//! each thread's unwound stack as `module+rva` that many seconds after
//! [`dump_stacks_on_schedule`], to find what a title waits on.

use std::ffi::c_void;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Wdk::System::Threading::{
    NtQueryInformationThread, ThreadBasicInformation, ThreadQuerySetWin32StartAddress,
};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, LocalFree};
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT, CONTEXT_FULL_AMD64, GetThreadContext, ReadProcessMemory,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, GetThreadDescription, OpenThread, ResumeThread,
    SuspendThread, THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION, THREAD_SUSPEND_RESUME,
};

use crate::crash::{MAX_FRAMES, locate, unwind_copy};

/// The most of a stack copied for a walk ([`frames_of`]), and the zeros after.
const COPY_BYTES: usize = 512 << 10;
const COPY_SLACK: usize = 64 << 10;

thread_local! {
    /// A walking thread's copy of the stack it walks, made before any suspend.
    static COPY: std::cell::RefCell<Vec<u8>> = std::cell::RefCell::new(vec![0; COPY_BYTES + COPY_SLACK]);
}

/// Reads `LARP_STACKS` and, if set, starts a thread that prints every
/// thread's stack at each listed time (seconds from now).
pub fn dump_stacks_on_schedule() {
    let Ok(list) = std::env::var("LARP_STACKS") else {
        return;
    };
    let mut times: Vec<f64> = list
        .split(',')
        .filter_map(|t| t.trim().parse().ok())
        .collect();
    times.sort_by(f64::total_cmp);
    let start = std::time::Instant::now();
    std::thread::spawn(move || {
        for t in times {
            let at = std::time::Duration::from_secs_f64(t.max(0.0));
            std::thread::sleep(at.saturating_sub(start.elapsed()));
            dump_stacks();
        }
    });
}

/// `THREAD_BASIC_INFORMATION` (ntddk).
#[repr(C)]
struct BasicInfo {
    exit_status: i32,
    teb: *const usize,
    client_id: [usize; 2],
    affinity: usize,
    priority: i32,
    base_priority: i32,
}

/// `GetThreadContext` wants a 16-byte aligned context.
#[repr(C, align(16))]
struct Aligned(CONTEXT);

/// A flag one thread holds at a time, until this is dropped.
pub(crate) struct Held(&'static AtomicBool);

impl Held {
    /// Without waiting: `None` where another thread holds it.
    fn try_take(flag: &'static AtomicBool) -> Option<Held> {
        flag.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).ok().map(|_| Held(flag))
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Held by whoever has a thread suspended.
static SUSPENDS: AtomicBool = AtomicBool::new(false);

/// To be held from before a thread is suspended until it is resumed, by everyone here who suspends one:
/// two threads that suspend each other at the same moment both stand for good. Whoever holds it is
/// suspended by nobody, so it is free again after one read of a stack; a thread that is suspended
/// while it waits for it holds nothing. `None` after some 200 ms: that thread is then left out.
pub(crate) fn may_suspend() -> Option<Held> {
    taken(&SUSPENDS, 100)
}

/// `flag`, after `tries` waits of 1 ms or more at the most.
fn taken(flag: &'static AtomicBool, tries: u32) -> Option<Held> {
    for _ in 0..tries {
        if let Some(held) = Held::try_take(flag) {
            return Some(held);
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    Held::try_take(flag)
}

/// Prints every other thread's stack to stderr, unless another thread does so now: one line then. Each thread is suspended
/// only while its context is read and unwound into a buffer allocated
/// beforehand (it may hold the heap lock).
pub fn dump_stacks() {
    static DUMPS: AtomicBool = AtomicBool::new(false);
    let Some(_one) = Held::try_take(&DUMPS) else {
        eprintln!("larp: stacks: another thread writes them now, not written twice");
        return;
    };
    let ids = other_threads();
    eprintln!("larp: stacks of {} threads", ids.len());
    each(ids, |_| true, |text| eprint!("{text}"));
}

/// The stacks of the other threads of these names, each given to `said` as [`dump_stacks`] writes it.
pub(crate) fn stacks_of(names: &[&str], said: impl FnMut(&str)) {
    each(other_threads(), |name| names.contains(&name), said);
}

fn each(ids: Vec<u32>, wanted: impl Fn(&str) -> bool, mut said: impl FnMut(&str)) {
    for id in ids {
        // SAFETY: opens a thread of our own process.
        let thread = unsafe {
            OpenThread(
                THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION,
                0,
                id,
            )
        };
        if thread.is_null() {
            continue;
        }
        let name = name_of(thread);
        if !wanted(&name) {
            // SAFETY: we opened it.
            unsafe { CloseHandle(thread) };
            continue;
        }
        let (frames, (priority, base)) = frames_of(thread);
        // (One write a thread: the log is a pipe or a file without a buffer, and every piece of a
        // line would be a write of its own, with the title's threads waiting for the same lock.)
        let mut text = format!(
            "  thread {id} \"{name}\" start {} priority {priority} (base {base})\n",
            locate(start_of(thread))
        );
        for (i, pc) in frames.into_iter().enumerate() {
            let _ = writeln!(text, "    #{i:<2} {}", locate(pc as usize));
        }
        said(&text);
        // SAFETY: we opened it.
        unsafe { CloseHandle(thread) };
    }
}

/// This process's threads but the calling one.
fn other_threads() -> Vec<u32> {
    // SAFETY: plain queries and a snapshot of this process's threads.
    let (me, process, snapshot) = unsafe {
        (
            GetCurrentThreadId(),
            GetCurrentProcessId(),
            CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0),
        )
    };
    if snapshot == INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    let mut ids = Vec::new();
    // SAFETY: zeroed is a valid THREADENTRY32; its size is set before use.
    let mut entry: THREADENTRY32 = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<THREADENTRY32>() as u32;
    // SAFETY: `snapshot` is open; `entry` is sized.
    let mut more = unsafe { Thread32First(snapshot, &mut entry) } != 0;
    while more {
        if entry.th32OwnerProcessID == process && entry.th32ThreadID != me {
            ids.push(entry.th32ThreadID);
        }
        // SAFETY: as above.
        more = unsafe { Thread32Next(snapshot, &mut entry) } != 0;
    }
    // SAFETY: we opened it.
    unsafe { CloseHandle(snapshot) };
    ids
}

/// A thread that waits below one of the places asked for ([`waiting_in`]).
pub struct Waiting {
    pub thread: u32,
    pub name: String,
    /// The return address found.
    pub at: usize,
    /// What the caller's registers may have held as it called: the registers a call keeps, and
    /// what lies on the stack below the return address, where the called functions saved them.
    pub held: Vec<u64>,
}

/// How much of a thread's stack [`waiting_in`] looks at: a wait is a few calls deep.
const NEAR: usize = 16 << 10;

/// The threads with one of the return addresses `at` in the last 16 KB of their stacks. Each is
/// suspended only while its registers and those bytes are read; nothing is written.
pub fn waiting_in(at: &[usize]) -> Vec<Waiting> {
    let mut found = Vec::new();
    let mut near = [0u64; NEAR / 8];
    for id in other_threads() {
        // SAFETY: opens a thread of our own process.
        let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION, 0, id) };
        if thread.is_null() {
            continue;
        }
        // SAFETY: zeroed is a valid CONTEXT.
        let mut context = Aligned(unsafe { std::mem::zeroed() });
        context.0.ContextFlags = CONTEXT_FULL_AMD64;
        let mut read = 0;
        // SAFETY: as in `frames_of`: nothing between suspend and resume allocates or takes a lock;
        // the kernel reads no further than there is memory.
        unsafe {
            if let Some(_held) = may_suspend()
                && SuspendThread(thread) != u32::MAX
            {
                if GetThreadContext(thread, &mut context.0) != 0 {
                    // (What is left of the stack may be less: at the least up to the page's end.)
                    let rsp = context.0.Rsp as usize;
                    for size in [NEAR, NEAR / 2, 4096, 4096 - rsp % 4096] {
                        let ok = ReadProcessMemory(GetCurrentProcess(), rsp as _, near.as_mut_ptr().cast(), size, &mut read);
                        if ok != 0 {
                            break;
                        }
                        read = 0;
                    }
                }
                ResumeThread(thread);
            }
        }
        if let Some(n) = near[..read / 8].iter().position(|&word| at.contains(&(word as usize))) {
            let c = &context.0;
            let mut held = vec![c.Rsi, c.Rdi, c.Rbx, c.Rbp, c.R12, c.R13, c.R14, c.R15];
            held.extend(near[..n].iter().rev());
            found.push(Waiting { thread: id, name: name_of(thread), at: near[n] as usize, held });
        }
        // SAFETY: we opened it.
        unsafe { CloseHandle(thread) };
    }
    found
}

/// This process's memory at `at` into `to`, read by the system: `false` where there is none, and no
/// fault.
pub fn read_memory(at: usize, to: &mut [u8]) -> bool {
    let mut read = 0;
    // SAFETY: the kernel checks the address; the output is ours.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const c_void, to.as_mut_ptr().cast(), to.len(), &mut read) };
    ok != 0 && read == to.len()
}

/// The thread's frames and its current and base scheduling priority (0-31).
pub(crate) fn frames_of(thread: HANDLE) -> (Vec<u64>, (i32, i32)) {
    let mut frames = Vec::with_capacity(MAX_FRAMES);
    // The copy's buffer is made now, before the suspend below (a suspended
    // thread may hold the heap's lock).
    COPY.with(|_| ());
    let mut info: BasicInfo = BasicInfo {
        exit_status: 0,
        teb: std::ptr::null(),
        client_id: [0; 2],
        affinity: 0,
        priority: 0,
        base_priority: 0,
    };
    // SAFETY: writes `info`, whose layout and size are the system's.
    let status = unsafe {
        NtQueryInformationThread(
            thread,
            ThreadBasicInformation,
            (&raw mut info).cast(),
            size_of::<BasicInfo>() as u32,
            std::ptr::null_mut(),
        )
    };
    if status != 0 || info.teb.is_null() {
        return (frames, (0, 0));
    }
    // SAFETY: the TEB of a live thread of this process: its NT_TIB holds
    // the stack base at +8 and the stack limit at +0x10.
    let (high, low) = unsafe { (info.teb.add(1).read(), info.teb.add(2).read()) };
    // SAFETY: zeroed is a valid CONTEXT.
    let mut context = Aligned(unsafe { std::mem::zeroed() });
    context.0.ContextFlags = CONTEXT_FULL_AMD64;
    // The stack is copied while the thread is suspended and unwound after
    // the resume, in the copy (`unwind_copy`): unwinding the live stack can
    // read pages the thread never committed and fault. The read goes through
    // the kernel, which fails where memory is missing instead of faulting;
    // the buffer was made before the suspend.
    COPY.with(|copy| {
        let mut copy = copy.borrow_mut();
        let mut got = None;
        let Some(held) = may_suspend() else { return };
        // SAFETY: suspends, reads and resumes a thread that is not this one;
        // nothing between suspend and resume allocates or takes a lock the
        // thread could hold.
        unsafe {
            if SuspendThread(thread) == u32::MAX {
                return;
            }
            if GetThreadContext(thread, &mut context.0) != 0 {
                let rsp = context.0.Rsp as usize;
                let want = high.saturating_sub(rsp).min(COPY_BYTES);
                let mut read = 0usize;
                let ok = rsp >= low
                    && want > 0
                    && ReadProcessMemory(
                        GetCurrentProcess(),
                        rsp as *const c_void,
                        copy.as_mut_ptr().cast(),
                        want,
                        &mut read,
                    ) != 0;
                got = Some(if ok { want } else { read });
            }
            ResumeThread(thread);
        }
        drop(held);
        if let Some(len) = got {
            copy[len..].fill(0);
            unwind_copy(context.0, &copy, len, &mut frames);
        }
    });
    (frames, (info.priority, info.base_priority))
}

pub(crate) fn start_of(thread: HANDLE) -> usize {
    let mut start = 0usize;
    // SAFETY: writes one pointer-sized start address.
    unsafe {
        NtQueryInformationThread(
            thread,
            ThreadQuerySetWin32StartAddress,
            (&raw mut start).cast(),
            size_of::<usize>() as u32,
            std::ptr::null_mut(),
        )
    };
    start
}

pub(crate) fn name_of(thread: HANDLE) -> String {
    let mut name = std::ptr::null_mut();
    // SAFETY: the system allocates the string; we free it with LocalFree.
    unsafe {
        if GetThreadDescription(thread, &mut name) < 0 || name.is_null() {
            return String::new();
        }
        let len = (0..).take_while(|&i| *name.add(i) != 0).count();
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(name, len));
        LocalFree(name.cast::<c_void>());
        text
    }
}

#[cfg(test)]
mod held_tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_flag_is_one_threads_at_a_time_and_not_waited_for_for_ever() {
        static FLAG: AtomicBool = AtomicBool::new(false);
        let first = Held::try_take(&FLAG).expect("free");
        assert!(Held::try_take(&FLAG).is_none(), "a second dump is left out");
        assert!(std::thread::spawn(|| taken(&FLAG, 3).is_none()).join().unwrap(), "an end to the wait");
        let waits = std::thread::spawn(|| taken(&FLAG, 5000).is_some());
        std::thread::sleep(Duration::from_millis(20));
        drop(first);
        assert!(waits.join().unwrap(), "free again");
        assert!(Held::try_take(&FLAG).is_some());
    }

    /// Two threads that read each other's stacks as fast as they can: without [`may_suspend`] they can
    /// stop each other for good.
    #[test]
    fn two_threads_that_read_each_others_stacks_go_on() {
        let (done, both) = std::sync::mpsc::channel();
        let (to_a, a_hears) = std::sync::mpsc::channel::<u32>();
        let (to_b, b_hears) = std::sync::mpsc::channel::<u32>();
        for (to, hears) in [(to_b, a_hears), (to_a, b_hears)] {
            let done = done.clone();
            std::thread::spawn(move || {
                // SAFETY: no arguments.
                to.send(unsafe { GetCurrentThreadId() }).unwrap();
                let id = hears.recv().unwrap();
                // SAFETY: a thread of this process.
                let other = unsafe { OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION, 0, id) };
                let read = (0..2000).filter(|_| !frames_of(other).0.is_empty()).count();
                // SAFETY: we opened it.
                unsafe { CloseHandle(other) };
                done.send(read).unwrap();
                // (The other may still read this one.)
                std::thread::sleep(Duration::from_secs(20));
            });
        }
        for _ in 0..2 {
            assert!(both.recv_timeout(Duration::from_secs(20)).expect("they stand") > 0, "none was read");
        }
    }
}
