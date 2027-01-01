//! Counts the processor's accesses to a region of title memory, by the instruction that makes them: whether it reads
//! memory it writes for the card decides whether that memory may lie on the card, where a read takes a microsecond.
//!
//! Asked for by a file `touch` in the folder of `LGX_LOOK`; written there as `touch-<n>.txt`. For the time between two
//! presents no page of the region allows any access (a few busy pages may hold most of the reads, so none is left out). An access faults, is counted, and is made with the page
//! open and the processor's single step on, after which the page is closed again. An access another thread makes in that
//! moment is missed. The frame takes long; nothing in it changes.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, EXCEPTION_ILLEGAL_INSTRUCTION, EXCEPTION_SINGLE_STEP};
use windows_sys::Win32::System::Diagnostics::Debug::{AddVectoredExceptionHandler, EXCEPTION_POINTERS};
use windows_sys::Win32::System::Memory::{PAGE_NOACCESS, PAGE_READWRITE, VirtualProtect};
use windows_sys::Win32::System::Threading::{TLS_OUT_OF_INDEXES, TlsAlloc, TlsGetValue, TlsSetValue};

const PAGE: u64 = 4096;
/// Blocks the reads are shown by: what the card's memory is bound in.
const BLOCK: u64 = 64 << 10;
/// Accesses counted before the pages are opened for good.
const MOST: u64 = 400_000;
const TRAP: u32 = 1 << 8;
/// Pages opened from the first line on that a `clzero` clears: the loader does its whole loop at once.
const CLEARED: u64 = 64;
const SEARCH: i32 = 0;
const GO_ON: i32 = -1;

/// The region: its start and end.
static REGION: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static ARMED: AtomicBool = AtomicBool::new(false);
static FAULTS: AtomicU64 = AtomicU64::new(0);
/// By instruction: its address with the write flag in bit 63, and the accesses. Open addressing.
static BY_CODE: [(AtomicU64, AtomicU64); 4096] = [const { (AtomicU64::new(0), AtomicU64::new(0)) }; 4096];
/// By [`BLOCK`] of the region: reads and writes.
static BY_BLOCK: [[AtomicU64; 2]; 4096] = [const { [const { AtomicU64::new(0) }; 2] }; 4096];
/// The thread's open pages, up to two (an access may lie across an edge), and the first of [`CLEARED`]. System slots: Rust's own are put back by the
/// loader on the title's threads.
static SLOTS: OnceLock<[u32; 3]> = OnceLock::new();
static WRITTEN: AtomicU32 = AtomicU32::new(0);
static STARTED: Mutex<Option<std::time::Instant>> = Mutex::new(None);

/// The region to count in is `[at, at + len)`.
pub fn region(at: u64, len: u64) {
    REGION[0].store(at, Ordering::Release);
    REGION[1].store(at + len, Ordering::Release);
}

fn inside(at: u64) -> bool {
    REGION[0].load(Ordering::Acquire) <= at && at < REGION[1].load(Ordering::Acquire)
}

fn protect(page: u64, to: u32) -> bool {
    let mut old = 0;
    // SAFETY: a page of the region, committed title memory that is read and written.
    unsafe { VirtualProtect(page as *const _, PAGE as usize, to, &mut old) != 0 }
}

fn count(code: u64, write: bool, at: u64) {
    let key = code | u64::from(write) << 63;
    let mut k = (code.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 52) as usize;
    for _ in 0..64 {
        let (there, n) = &BY_CODE[k % BY_CODE.len()];
        let was = there.compare_exchange(0, key, Ordering::AcqRel, Ordering::Acquire).unwrap_or_else(|w| w);
        if was == 0 || was == key {
            n.fetch_add(1, Ordering::Relaxed);
            break;
        }
        k += 1;
    }
    let block = (at - REGION[0].load(Ordering::Relaxed)) / BLOCK;
    if let Some(m) = BY_BLOCK.get(block as usize) {
        m[usize::from(write)].fetch_add(1, Ordering::Relaxed);
    }
}

/// First in line for exceptions. Everything that is not of the region or of a step of ours goes on to the others.
unsafe extern "system" fn handler(info: *mut EXCEPTION_POINTERS) -> i32 {
    let Some(slots) = SLOTS.get() else { return SEARCH };
    // SAFETY: the system's record and context, the thread's own.
    let (record, context) = unsafe { (&*(*info).ExceptionRecord, &mut *(*info).ContextRecord) };
    match record.ExceptionCode {
        EXCEPTION_ACCESS_VIOLATION if record.NumberParameters >= 2 => {
            let at = record.ExceptionInformation[1] as u64;
            if !inside(at) {
                return SEARCH;
            }
            let page = at & !(PAGE - 1);
            if !protect(page, PAGE_READWRITE) {
                return SEARCH;
            }
            // (Counting ended while this was on its way: the page stays open.)
            if !ARMED.load(Ordering::Acquire) {
                return GO_ON;
            }
            let write = record.ExceptionInformation[0] == 1;
            count(context.Rip, write, at);
            if FAULTS.fetch_add(1, Ordering::Relaxed) + 1 >= MOST {
                ARMED.store(false, Ordering::Release);
                return GO_ON;
            }
            for &slot in &slots[..2] {
                // SAFETY: slots of ours.
                let held = unsafe { TlsGetValue(slot) } as u64;
                if held == 0 || held == page {
                    // SAFETY: as above.
                    unsafe { TlsSetValue(slot, page as *const _) };
                    break;
                }
            }
            context.EFlags |= TRAP;
            GO_ON
        }
        // `clzero` on a processor without it: the loader's handler, next in line, asks whether the memory may be written
        // before it writes there.
        EXCEPTION_ILLEGAL_INSTRUCTION if inside(context.Rax) && ARMED.load(Ordering::Acquire) => {
            // SAFETY: the instruction that faulted.
            if unsafe { std::slice::from_raw_parts(context.Rip as *const u8, 3) } != [0x0F, 0x01, 0xFC] {
                return SEARCH;
            }
            count(context.Rip, true, context.Rax);
            let first = context.Rax & !(PAGE - 1);
            of_a_clear(first).for_each(|p| _ = protect(p, PAGE_READWRITE));
            // SAFETY: a slot of ours.
            unsafe { TlsSetValue(slots[2], first as *const _) };
            context.EFlags |= TRAP;
            SEARCH
        }
        EXCEPTION_SINGLE_STEP => {
            let mut ours = false;
            // SAFETY: a slot of ours.
            let cleared = unsafe { TlsGetValue(slots[2]) } as u64;
            if cleared != 0 {
                ours = true;
                // SAFETY: as above.
                unsafe { TlsSetValue(slots[2], std::ptr::null()) };
                if ARMED.load(Ordering::Acquire) {
                    of_a_clear(cleared).for_each(|p| _ = protect(p, PAGE_NOACCESS));
                }
            }
            for &slot in &slots[..2] {
                // SAFETY: slots of ours.
                let page = unsafe { TlsGetValue(slot) } as u64;
                if page != 0 {
                    ours = true;
                    // SAFETY: as above.
                    unsafe { TlsSetValue(slot, std::ptr::null()) };
                    if ARMED.load(Ordering::Acquire) {
                        protect(page, PAGE_NOACCESS);
                    }
                }
            }
            if !ours {
                return SEARCH;
            }
            context.EFlags &= !TRAP;
            GO_ON
        }
        _ => SEARCH,
    }
}

/// The pages looked at of those a clear from `first` on may reach.
fn of_a_clear(first: u64) -> impl Iterator<Item = u64> {
    (0..CLEARED).map(move |k| first + k * PAGE).filter(|&p| inside(p))
}

fn pages() -> impl Iterator<Item = u64> {
    let [from, to] = [0, 1].map(|k| REGION[k].load(Ordering::Acquire) / PAGE);
    (from..to).map(|p| p * PAGE)
}

/// Whether counting began.
fn begin() -> bool {
    let ready = SLOTS.get().is_some() || {
        // SAFETY: allocates indices of the process.
        let slots = [(); 3].map(|()| unsafe { TlsAlloc() });
        // SAFETY: the handler lets everything through that is not its own.
        !slots.contains(&TLS_OUT_OF_INDEXES) && SLOTS.set(slots).is_ok() && !unsafe { AddVectoredExceptionHandler(1, Some(handler)) }.is_null()
    };
    if !ready || REGION[1].load(Ordering::Acquire) == 0 {
        return false;
    }
    FAULTS.store(0, Ordering::Relaxed);
    BY_CODE.iter().for_each(|(c, n)| {
        c.store(0, Ordering::Relaxed);
        n.store(0, Ordering::Relaxed);
    });
    BY_BLOCK.iter().flatten().for_each(|n| n.store(0, Ordering::Relaxed));
    ARMED.store(true, Ordering::Release);
    pages().for_each(|p| _ = protect(p, PAGE_NOACCESS));
    true
}

fn end() -> String {
    ARMED.store(false, Ordering::Release);
    // (A step under way may close one more page: the next access opens it.)
    pages().for_each(|p| _ = protect(p, PAGE_READWRITE));
    let faults = FAULTS.load(Ordering::Relaxed);
    let mut out = String::new();
    let sum = |w: usize| BY_BLOCK.iter().map(|m| m[w].load(Ordering::Relaxed)).sum::<u64>();
    let (reads, writes) = (sum(0), sum(1));
    let whole = if faults >= MOST { "stopped at the most, part of the time" } else { "the whole time" };
    let _ = writeln!(out, "accesses seen {faults} ({whole}): reads {reads}, writes {writes}");
    let _ = writeln!(out, "\nKiB from the region's start, blocks of {}: reads, writes", BLOCK >> 10);
    for (k, m) in BY_BLOCK.iter().enumerate() {
        let [r, w] = [0, 1].map(|i| m[i].load(Ordering::Relaxed));
        if r + w > 0 {
            let _ = writeln!(out, "  {:>6}: {r:>7} {w:>7}", k as u64 * BLOCK >> 10);
        }
    }
    let mut code: Vec<(u64, u64)> = BY_CODE.iter().map(|(c, n)| (c.load(Ordering::Relaxed), n.load(Ordering::Relaxed))).filter(|c| c.0 != 0).collect();
    code.sort_by_key(|c| std::cmp::Reverse(c.1));
    for (what, write) in [("reads", false), ("writes", true)] {
        let _ = writeln!(out, "\n{what} by instruction:");
        for (c, n) in code.iter().filter(|c| (c.0 >> 63 == 1) == write).take(80) {
            let _ = writeln!(out, "  {n:>7} {}", crate::desc::slots::code(c & !(1 << 63)));
        }
    }
    out
}

/// At a present: begins if asked for, or ends and writes.
pub fn present(dir: &Path) {
    let mut started = STARTED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(from) = started.take() {
        let ms = from.elapsed().as_millis() as u64;
        let n = WRITTEN.fetch_add(1, Ordering::Relaxed);
        match std::fs::write(dir.join(format!("touch-{n}.txt")), end()) {
            Ok(()) => tracing::info!(n, ms, "lgx touch: a frame's accesses are counted"),
            Err(e) => tracing::warn!(n, error = %e, "lgx touch: not kept"),
        }
        return;
    }
    let ask = dir.join("touch");
    if ask.exists() {
        let _ = std::fs::remove_file(ask);
        if begin() {
            *started = Some(std::time::Instant::now());
        } else {
            tracing::warn!("lgx touch: no region to count in");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, VirtualAlloc};

    /// Threads read and write all through a region: what they read is right, and the count is near what they did.
    #[test]
    fn accesses_are_counted_and_memory_stays_right() {
        const LEN: u64 = 4 << 20;
        const THREADS: u64 = 4;
        // SAFETY: a fresh allocation, kept to the end.
        let at = unsafe { VirtualAlloc(std::ptr::null(), LEN as usize, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as u64;
        region(at, LEN);
        assert!(begin());
        std::thread::scope(|s| {
            for t in 0..THREADS {
                s.spawn(move || {
                    // Each thread has its own words, in pages all of them use.
                    for a in (at + 64 * t..at + LEN).step_by(512) {
                        // SAFETY: inside the region.
                        unsafe { (a as *mut u64).write_volatile(a) };
                    }
                    for a in (at + 64 * t..at + LEN).step_by(1024) {
                        // SAFETY: as above.
                        assert_eq!(unsafe { (a as *const u64).read_volatile() }, a);
                    }
                });
            }
        });
        // An access across the edge of two pages.
        for p in pages().take(50).filter(|p| p + PAGE < at + LEN) {
            // SAFETY: as above.
            unsafe { ((p + PAGE - 4) as *mut u64).write_unaligned(1) };
        }
        let text = end();
        println!("{}", text.lines().next().unwrap());
        let [reads, writes] = [0, 1].map(|w| BY_BLOCK.iter().map(|m| m[w].load(Ordering::Relaxed)).sum::<u64>());
        let all = pages().count() as u64;
        let (all_reads, all_writes) = (all * THREADS * 4, all * THREADS * 8);
        assert!(reads <= all_reads && reads * 10 > all_reads * 5, "{reads} of {all_reads}");
        assert!(writes <= all_writes + 100 && writes * 10 > all_writes * 5, "{writes} of {all_writes}");
        for a in (at..at + LEN).step_by(4096) {
            // SAFETY: as above; every page is open again.
            unsafe { (a as *mut u64).write_volatile(0) };
        }
    }
}
