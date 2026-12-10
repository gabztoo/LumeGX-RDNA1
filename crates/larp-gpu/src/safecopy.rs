//! Reads of title memory in place, without a call into the system (x86_64
//! builds), where we know the pages are readable before touching them.
//!
//! A refresh reads title memory through the kernel
//! (`crate::host::copy_mapped`, `ReadProcessMemory` of our own process) so
//! that a page that is not there (the runtime remapping it, a streamed
//! texture's missing mips) makes the read fail instead of faulting. That is
//! a system call per range: 19,592 a frame in the refresh phase of one run,
//! 75.9 ms with their bytes, and under Wine each one also takes the lock
//! over the process's memory map.
//!
//! Here the bytes are copied by one `rep movsb`, only where the source is
//! known readable from our own notes, decided before the copy
//! (`crate::watch::read_only_why`): every 64 KiB block of the range is
//! view memory we made read-only ourselves and the runtime has not remapped
//! since, and the copy runs while the runtime cannot remap it
//! (`crate::watch::title_memory_reading_now`). Only into memory of ours
//! (`crate::host::read_to`). Anything else (write-watched heaps, whose
//! protection is the title's; blocks open for writing; memory that is no
//! title memory, such as the thread stack beside title memory that one run
//! read through its guard page) goes through the kernel, as before.
//!
//! Two kinds of memory are read in place with the guards not asked:
//! - a range that lies whole in one of the title's heaps committed at their
//!   reservation, the write-combined heap and the coherent heaps
//!   (`crate::regions::in_committed_heap`), with nothing asked at all: the
//!   title makes each with one call that reserves and commits it readable
//!   and writable, the runtime answers the call with plain committed memory
//!   and maps no view into it (`larp_hle`, `XMemVirtualAlloc`), the
//!   title has no call that changes a protection, and it frees them only as
//!   it ends. Buffer objects' and taken buffers' bytes are read from them
//!   at every close of a lock;
//! - a range that views the runtime mapped show whole
//!   (`crate::titleviews::shown`), asked while the mapping holds still, for
//!   every reader ([`read`] says why such a view is readable).
//!
//! A vectored handler stays as a backstop: an access violation or in-page
//! error at the routine's one copy instruction sends the thread to the
//! failure return, and the kernel then reads the range. The reads above
//! expect none; one reader relies on it ([`copy_known`] of memory that
//! may be gone). Guard pages and stack overflows are not taken.

#[cfg(target_arch = "x86_64")]
std::arch::global_asm!(
    ".section .text,\"xr\"",
    ".p2align 4",
    ".globl larp_read_in_place",
    ".def larp_read_in_place; .scl 2; .type 32; .endef",
    ".seh_proc larp_read_in_place",
    "larp_read_in_place:",
    "push rdi",
    ".seh_pushreg rdi",
    "push rsi",
    ".seh_pushreg rsi",
    ".seh_endprologue",
    "mov rdi, rcx",
    "mov rsi, rdx",
    "mov rcx, r8",
    ".globl larp_read_in_place_at",
    "larp_read_in_place_at:",
    "rep movsb",
    "xor eax, eax",
    "pop rsi",
    "pop rdi",
    "ret",
    ".globl larp_read_in_place_fault",
    "larp_read_in_place_fault:",
    "mov eax, 1",
    "pop rsi",
    "pop rdi",
    "ret",
    ".seh_endproc",
);

#[cfg(target_arch = "x86_64")]
unsafe extern "C" {
    /// Copies `len` bytes from `src` to `dst`; 0 if done, 1 if a page
    /// faulted (part of `dst` may be written).
    fn larp_read_in_place(dst: *mut u8, src: *const u8, len: usize) -> u32;
    /// The copy instruction, and where a fault in it goes on.
    static larp_read_in_place_at: u8;
    static larp_read_in_place_fault: u8;
}

#[cfg(target_arch = "x86_64")]
fn install() {
    use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, EXCEPTION_IN_PAGE_ERROR, NTSTATUS};
    use windows_sys::Win32::System::Diagnostics::Debug::{
        AddVectoredExceptionHandler, EXCEPTION_CONTINUE_EXECUTION, EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS,
    };
    unsafe extern "system" fn on_fault(info: *mut EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the system passes the exception being dispatched and the
        // faulting thread's context.
        unsafe {
            let r = &*(*info).ExceptionRecord;
            let code = r.ExceptionCode;
            if code != EXCEPTION_ACCESS_VIOLATION as NTSTATUS && code != EXCEPTION_IN_PAGE_ERROR as NTSTATUS {
                return EXCEPTION_CONTINUE_SEARCH;
            }
            let context = &mut *(*info).ContextRecord;
            if context.Rip as usize != std::ptr::addr_of!(larp_read_in_place_at) as usize {
                return EXCEPTION_CONTINUE_SEARCH;
            }
            // Not expected (the source is known readable, the destination
            // is ours): the kernel reads the range, as it would have.
            context.Rip = std::ptr::addr_of!(larp_read_in_place_fault) as u64;
            EXCEPTION_CONTINUE_EXECUTION
        }
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: the handler reads the exception and moves only a thread that
    // faulted on our copy instruction to that routine's failure return.
    ONCE.call_once(|| unsafe {
        AddVectoredExceptionHandler(1, Some(on_fault));
    });
}

/// Since the last frame-rate line, reads of title memory that went through
/// the kernel, by why, as (reads, bytes): 0 into title memory (a title
/// buffer copy), 1 unused, 2 the runtime was changing the
/// range's mapping, 3 the guards' lock was held, 4 view memory the guards
/// know but do not hold read-only now, 5 memory the guards do not keep.
pub(crate) static NOT_IN_PLACE: [[std::sync::atomic::AtomicU64; 2]; 6] =
    [const { [const { std::sync::atomic::AtomicU64::new(0) }; 2] }; 6];

/// Counts a read the kernel does, `why` as in [`NOT_IN_PLACE`].
pub(crate) fn not_in_place(why: usize, len: usize) {
    NOT_IN_PLACE[why][0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    NOT_IN_PLACE[why][1].fetch_add(len as u64, std::sync::atomic::Ordering::Relaxed);
}

/// How a copy or fill step's first read of title memory went
/// ([`step`]); the index of a row of [`STEPS`].
pub(crate) mod how {
    /// In place: views the runtime mapped show every byte ([`super::read`]).
    pub(crate) const VIEWS: u8 = 0;
    /// In place by the guards' rule (blocks read-only by our hand).
    pub(crate) const GUARDS: u8 = 1;
    /// Done on the card (`host::copy_late`, `host::fill_late`): no
    /// read on the CPU.
    #[cfg(feature = "diagnostics")]
    pub(crate) const CARD: u8 = 2;
    /// Through the kernel: the destination is title memory (a title buffer
    /// copy on the CPU), which is only written through it.
    pub(crate) const TITLE_DST: u8 = 3;
    /// Through the kernel: views do not show every byte and the guards'
    /// rule says no.
    pub(crate) const NOT_SHOWN: u8 = 4;
    /// Through the kernel: the runtime was changing the range's mapping.
    pub(crate) const CHANGING: u8 = 5;
    /// Through the kernel: the copy in place faulted (expected never).
    pub(crate) const FAULTED: u8 = 6;
    /// In place: the source lies whole in a heap of the title's committed
    /// at its reservation, for the run ([`super::read`]).
    pub(crate) const HEAPS: u8 = 7;
    /// No read of title memory (nothing to copy, or a diagnostics copy
    /// mode).
    pub(crate) const NONE: u8 = 8;
    #[cfg(feature = "diagnostics")]
    pub(crate) const N: usize = 9;
}

/// Outside a step.
const NOT_STEP: u8 = u8::MAX;

thread_local! {
    /// In a copy or fill step: [`how::NONE`] until its first read says how
    /// it went; [`NOT_STEP`] outside one.
    static STEP: std::cell::Cell<u8> = const { std::cell::Cell::new(NOT_STEP) };
}

/// While it lives, reads of title memory on this thread are a copy or
/// fill step's ([`step`]).
pub(crate) struct Step(());

impl Step {
    /// How the step's first read went ([`how`]).
    #[cfg(feature = "diagnostics")]
    pub(crate) fn how(&self) -> u8 {
        STEP.with(|s| s.get())
    }
}

impl Drop for Step {
    fn drop(&mut self) {
        STEP.with(|s| s.set(NOT_STEP));
    }
}

/// Reads of title memory on this thread are a copy or fill step's until
/// what it returns is dropped.
pub(crate) fn step() -> Step {
    STEP.with(|s| s.set(how::NONE));
    Step(())
}

/// Notes how a read went, if it is a step's first.
pub(crate) fn step_read(how: u8) {
    STEP.with(|s| {
        if s.get() == how::NONE {
            s.set(how);
        }
    });
}

/// Diagnostics: copy and fill steps since the last line, by producer
/// (`crate::host::StepFrom`) and [`how`] their first read went, as
/// (steps, bytes).
#[cfg(feature = "diagnostics")]
static STEPS: [[[std::sync::atomic::AtomicU64; 2]; how::N]; crate::host::StepFrom::N] =
    [const { [const { [const { std::sync::atomic::AtomicU64::new(0) }; 2] }; how::N] }; crate::host::StepFrom::N];

/// Diagnostics: counts a step of `from` of `len` bytes that went `how`.
#[cfg(feature = "diagnostics")]
pub(crate) fn count_step(from: crate::host::StepFrom, how: u8, len: usize) {
    use std::sync::atomic::Ordering::Relaxed;
    let row = &STEPS[from as usize][usize::from(how).min(how::N - 1)];
    row[0].fetch_add(1, Relaxed);
    row[1].fetch_add(len as u64, Relaxed);
}

/// Diagnostics: the steps' lines, one per producer that made steps, per
/// frame.
#[cfg(feature = "diagnostics")]
pub(crate) fn steps_line(frames: f64) {
    use std::sync::atomic::Ordering::Relaxed;
    for from in crate::host::StepFrom::ALL {
        let r: Vec<[f64; 2]> = STEPS[from as usize]
            .iter()
            .map(|r| [r[0].swap(0, Relaxed) as f64 / frames, r[1].swap(0, Relaxed) as f64 / 1e6 / frames])
            .collect();
        let (steps, mb) = r.iter().fold((0.0, 0.0), |(n, b), r| (n + r[0], b + r[1]));
        if steps == 0.0 {
            continue;
        }
        let kernel: f64 = [how::TITLE_DST, how::NOT_SHOWN, how::CHANGING, how::FAULTED]
            .iter()
            .map(|&h| r[usize::from(h)][0])
            .sum();
        let f = |h: u8| {
            let r = r[usize::from(h)];
            format!("{:.0} ({:.2} MB)", r[0], r[1])
        };
        tracing::debug!(
            "  copy and fill steps per frame, {}: {steps:.0} steps, {mb:.2} MB; in place by the runtime's views {}, \
             by the guards' rule {}, in a heap committed at its reservation {}; on the card {}; through the kernel {kernel:.0}: the destination title memory {}, \
             views not showing every byte {}, the runtime changing the mapping {}, the copy in place faulted {}; \
             no read {}",
            from.name(),
            f(how::VIEWS),
            f(how::GUARDS),
            f(how::HEAPS),
            f(how::CARD),
            f(how::TITLE_DST),
            f(how::NOT_SHOWN),
            f(how::CHANGING),
            f(how::FAULTED),
            f(how::NONE),
        );
    }
}

/// `LARP_COPY_SIZES=1`: the reads in place counted by caller and size (calls, bytes, time),
/// said with each frame-rate line. For deciding what the copy routine should be good at.
pub(crate) mod sizes {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

    /// The size classes' upper bounds; one more class for what is larger.
    const BOUNDS: [usize; 8] = [16, 64, 256, 1024, 4096, 16384, 65536, 262_144];
    const CALLERS: usize = 12;
    /// By caller (its line in the source, 0 while free) and size class: calls, bytes, nanoseconds.
    static LINES: [AtomicU32; CALLERS] = [const { AtomicU32::new(0) }; CALLERS];
    static FILES: [std::sync::Mutex<&'static str>; CALLERS] = [const { std::sync::Mutex::new("") }; CALLERS];
    static COUNTS: [[[AtomicU64; 4]; BOUNDS.len() + 1]; CALLERS] =
        [const { [const { [const { AtomicU64::new(0) }; 4] }; BOUNDS.len() + 1] }; CALLERS];

    pub(crate) fn on() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| {
            let on = std::env::var("LARP_COPY_SIZES").is_ok_and(|v| v.trim() == "1");
            if on {
                tracing::info!("copy sizes: reads of title memory in place by caller and size, with each frame-rate line (LARP_COPY_SIZES)");
            }
            on
        })
    }

    /// `source`: of the time, the nanoseconds reading the source into cached memory (large reads, split in two).
    pub(crate) fn count(at: &'static std::panic::Location<'static>, len: usize, started: std::time::Instant, source: u64) {
        let nanos = started.elapsed().as_nanos() as u64;
        let line = at.line();
        let Some(row) = (0..CALLERS).find(|&i| {
            let had = LINES[i].load(Relaxed);
            had == line || (had == 0 && LINES[i].compare_exchange(0, line, Relaxed, Relaxed).map_or_else(|now| now == line, |_| {
                *FILES[i].lock().unwrap_or_else(|e| e.into_inner()) = at.file();
                true
            }))
        }) else {
            return;
        };
        let class = BOUNDS.iter().position(|&b| len <= b).unwrap_or(BOUNDS.len());
        let c = &COUNTS[row][class];
        c[0].fetch_add(1, Relaxed);
        c[1].fetch_add(len as u64, Relaxed);
        c[2].fetch_add(nanos, Relaxed);
        c[3].fetch_add(source, Relaxed);
    }

    pub(crate) fn report(frames: f64) {
        if !on() || frames < 1.0 {
            return;
        }
        for row in 0..CALLERS {
            let line = LINES[row].load(Relaxed);
            if line == 0 {
                continue;
            }
            let file = *FILES[row].lock().unwrap_or_else(|e| e.into_inner());
            let mut text = String::new();
            let (mut calls, mut bytes, mut nanos) = (0.0, 0.0, 0.0);
            for (class, c) in COUNTS[row].iter().enumerate() {
                let (n, b, t) = (c[0].swap(0, Relaxed) as f64, c[1].swap(0, Relaxed) as f64, c[2].swap(0, Relaxed) as f64);
                let source = c[3].swap(0, Relaxed) as f64;
                if n == 0.0 {
                    continue;
                }
                calls += n;
                bytes += b;
                nanos += t;
                let bound = BOUNDS.get(class).map_or("more".to_owned(), |b| format!("<={b}"));
                text += &format!("; {bound}: {:.0} a frame, {:.1} KB, {:.3} ms ({:.0} ns each, source {:.3} ms)", n / frames, b / 1024.0 / frames, t / 1e6 / frames, t / n, source / 1e6 / frames);
            }
            if calls > 0.0 {
                tracing::info!(
                    "copy sizes: {file}:{line}: {:.0} reads a frame, {:.1} KB, {:.3} ms{text}",
                    calls / frames,
                    bytes / 1024.0 / frames,
                    nanos / 1e6 / frames
                );
            }
        }
    }
}

/// A large read in place split over threads: one core copies at some 4.5 GB a second here
/// (title memory not in the cache, card or upload memory written), and the frame heaps' flip
/// alone reads some 14 MB a frame in four ranges, buffer objects' closes as much.
/// `LARP_COPY_WIDE`: the threads that share a read of [`wide::LEAST`] bytes or more, the
/// caller's among them (1: the caller's alone, as before).
#[cfg(target_arch = "x86_64")]
mod wide {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::mpsc::{Sender, channel};

    /// Reads shorter than this are the caller's alone.
    pub(super) const LEAST: usize = 512 * 1024;

    /// A part of a read, and where its end is told: parts left, and whether one faulted.
    struct Part {
        dst: usize,
        src: usize,
        len: usize,
        left: *const AtomicU32,
        faulted: *const AtomicU32,
    }
    // SAFETY: the pointers are of the caller's read, which waits for every part.
    unsafe impl Send for Part {}

    fn helpers() -> &'static [std::sync::Mutex<Sender<Part>>] {
        static HELPERS: OnceLock<Vec<std::sync::Mutex<Sender<Part>>>> = OnceLock::new();
        HELPERS.get_or_init(|| {
            let threads = std::env::var("LARP_COPY_WIDE").ok().and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1).clamp(1, 8);
            tracing::info!("reads in place of {LEAST} bytes or more are shared by {threads} threads (LARP_COPY_WIDE)");
            (1..threads)
                .filter_map(|i| {
                    let (to, from) = channel::<Part>();
                    std::thread::Builder::new()
                        .name(format!("larp copy {i}"))
                        .spawn(move || {
                            for part in from {
                                // SAFETY: the part is of a read whose caller waits for it: its
                                // memory and its counters live until `left` says so.
                                unsafe {
                                    if super::larp_read_in_place(part.dst as *mut u8, part.src as *const u8, part.len) != 0 {
                                        (*part.faulted).store(1, Ordering::Relaxed);
                                    }
                                    (*part.left).fetch_sub(1, Ordering::Release);
                                }
                            }
                        })
                        .ok()
                        .map(|_| std::sync::Mutex::new(to))
                })
                .collect()
        })
    }

    /// As `larp_read_in_place`, a large read shared with the helper threads.
    ///
    /// # Safety
    /// As `larp_read_in_place`.
    pub(super) unsafe fn copy(dst: *mut u8, src: *const u8, len: usize) -> u32 {
        if len < LEAST {
            // SAFETY: the caller's.
            return unsafe { super::larp_read_in_place(dst, src, len) };
        }
        let helpers = helpers();
        // Parts of whole cache lines; the caller's is the last, with the rest.
        let part = (len / (helpers.len() + 1)) & !63;
        let (left, faulted) = (AtomicU32::new(0), AtomicU32::new(0));
        let mut at = 0;
        for helper in helpers {
            left.fetch_add(1, Ordering::Relaxed);
            let sent = helper.lock().unwrap_or_else(|e| e.into_inner()).send(Part {
                dst: dst as usize + at,
                src: src as usize + at,
                len: part,
                left: &left,
                faulted: &faulted,
            });
            if sent.is_err() {
                // The helper is gone: its part is the caller's.
                left.fetch_sub(1, Ordering::Relaxed);
                break;
            }
            at += part;
        }
        // SAFETY: the caller's, the range's rest.
        let mine = unsafe { super::larp_read_in_place(dst.add(at), src.add(at), len - at) };
        while left.load(Ordering::Acquire) != 0 {
            std::hint::spin_loop();
        }
        mine | faulted.load(Ordering::Relaxed)
    }
}

/// The routine, with the call counted by caller and size where asked ([`sizes`]).
///
/// # Safety
/// As `larp_read_in_place`.
#[cfg(target_arch = "x86_64")]
#[inline]
unsafe fn in_place(dst: *mut u8, src: *const u8, len: usize, at: &'static std::panic::Location<'static>) -> u32 {
    if !sizes::on() {
        // SAFETY: the caller's.
        return unsafe { wide::copy(dst, src, len) };
    }
    let started = std::time::Instant::now();
    // SAFETY: the caller's.
    let r = unsafe { wide::copy(dst, src, len) };
    sizes::count(at, len, started, 0);
    r
}

/// Copies `len` bytes of title memory at `src` to `dst` with the routine's
/// one instruction and nothing asked first: for a source the caller knows
/// committed (the fed heap's memory, `crate::heapfeed`, shown whole by the
/// runtime's views when its card buffer was made, and reserved for the
/// run), or for one that may be gone, where a failed read is the answer
/// (a piece's system copy in the streaming allocator's arena, read by the
/// rectangle expansion at submission: `crate::draw`). False if a page
/// faulted (the vectored handler's backstop; part of `dst` may be
/// written): the caller then reads through the kernel or gives up. `dst`
/// is mapped writable memory of ours of `len` bytes.
#[track_caller]
pub(crate) fn copy_known(src: *const u8, dst: *mut u8, len: usize) -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        let at = std::panic::Location::caller();
        install();
        // SAFETY: `dst` is the caller's mapped writable memory of `len`
        // bytes; a fault reading the source goes to the failure return.
        unsafe { in_place(dst, src, len, at) == 0 }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let _ = (src, dst, len);
        false
    }
}

/// Copies `len` bytes of title memory at `src` to `dst` in place; false if
/// it did not (the source is not known readable, the runtime is changing
/// the range's mapping, or reads in place are off): the caller then reads
/// through the kernel. `dst` is mapped writable memory of ours of `len`
/// bytes.
///
/// A source that views the runtime mapped show whole is read in place,
/// whoever reads it. The guards' rule
/// ([`crate::watch::read_only_why`]) knows readable only what they made
/// read-only themselves; memory nothing guards would go to the kernel. A
/// view the runtime mapped and told of (`crate::titleviews::title_memory_view`) is
/// committed (`xmem` commits a reserved section's pages before it tells;
/// under Wine the section is committed whole) and read-write, or read-only
/// by the guards' hand; it stays so until the runtime changes the mapping,
/// which it does only under [`crate::watch::title_memory_remapping`] and
/// after taking the view out of the table
/// ([`crate::watch::title_memory_remapped`]). The read holds
/// [`crate::watch::title_memory_reading_now`] across the question and the
/// copy, so a view found there stays mapped until the bytes are read.
///
/// What it assumes, as the guards do: the title changes view memory's
/// mapping and protection only through the runtime. If not, the copy
/// faults, the vectored handler sends it to the failure return, and the
/// kernel reads the range (counted as "the copy faulted").
#[track_caller]
pub(crate) fn read(src: *const u8, dst: *mut u8, len: usize) -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        let at = std::panic::Location::caller();
        install();
        // A heap the title committed at its reservation: no view of the
        // runtime's, so nothing there is remapped or guarded and neither is
        // asked.
        if crate::regions::in_committed_heap(src as usize, len) {
            // SAFETY: `dst` is the caller's mapped writable memory of `len`
            // bytes; the source is committed readable memory of the
            // title's for the run (a fault goes to the failure return).
            let done = crate::vmcalls::timed(
                || unsafe { in_place(dst, src, len, at) } == 0,
                |_| crate::vmcalls::Vm::ReadInPlace,
            );
            step_read(if done { how::HEAPS } else { how::FAULTED });
            return done;
        }
        // While the runtime cannot change what the range shows; if it is
        // changing it now, the kernel reads it (and waits for it there).
        let Some(_held) = crate::watch::title_memory_reading_now(src as usize, len) else {
            not_in_place(2, len);
            step_read(how::CHANGING);
            return false;
        };
        // A source that views the runtime mapped show whole, asked while
        // the mapping holds still: a step's or any other reader's.
        let shown = crate::titleviews::shown(src as usize, len);
        let taken = if shown {
            how::VIEWS
        } else {
            // Known readable, asked while the mapping holds still.
            let why = crate::watch::read_only_why(src as usize, len);
            if why != 0 {
                not_in_place(2 + usize::from(why), len);
                step_read(how::NOT_SHOWN);
                return false;
            }
            how::GUARDS
        };
        // SAFETY: `dst` is the caller's mapped writable memory of `len`
        // bytes; the source's pages are committed and read-only by our
        // hand, or shown by views the runtime mapped committed, and stay
        // committed while `_held` is held.
        let done = crate::vmcalls::timed(
            || unsafe { in_place(dst, src, len, at) } == 0,
            |_| crate::vmcalls::Vm::ReadInPlace,
        );
        step_read(if done { taken } else { how::FAULTED });
        done
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let _ = (src, dst, len);
        false
    }
}
