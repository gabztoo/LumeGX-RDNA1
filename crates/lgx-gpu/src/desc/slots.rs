//! The title's view-slot pool, replaced with the same operation and checked (`LGX_SLOT_CHECK`, on by default).
//!
//! The title hands out slots of its shader-visible view heap from one lock-free free list (title+0x55AC240 takes a
//! slot, title+0x4FB0580 gives one back; set up by title+0x555E340 in `D3D12XboxCreateDevice` over
//! `dword_14A943940 + dword_14A94393C` slots of the heap kept at title+0x75E7378). A free slot's first dword holds the
//! next free index; the head word (title+0x75E74F0) holds the first free index (low 32 bits) and a tag the give-back
//! bumps (high 32 bits). Two runs ended in the take with a free index that was the first word of one of our image
//! T#s (an address >> 8): a view written into a slot the title had given back.
//!
//! The replacements keep the list's links in an array of our own, not in the slots' first dwords: a run showed a
//! free slot's link overwritten by a writer outside our checked ones, and the take then handed out a slot in use. The
//! title reads those links nowhere else (only the take, the give-back and the set-up name the pool's globals), so the
//! pool no longer depends on what is written into free slot memory. The give-back still stores the link in the slot,
//! as the title's code does; a take that finds the slot's word different from ours logs the 32 bytes found there (what
//! kind of record overwrote it) and the callers. A bitmap of the free slots catches double give-backs and writes of
//! ours into free slots.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

/// The pool's globals (title offsets): the heap object, the first slot's address, the head word.
const HEAP: usize = 0x75E_74E0;
const FIRST: usize = 0x75E_74E8;
const HEAD: usize = 0x75E_74F0;
/// The heap object's stride field.
const STRIDE_AT: usize = 48;
/// The two counts the pool was made over.
const COUNTS: [usize; 2] = [0xA94_3940, 0xA94_393C];
const EMPTY: u32 = u32::MAX;

static BASE: AtomicUsize = AtomicUsize::new(0);
static ON: AtomicBool = AtomicBool::new(false);
pub static DOUBLE_GIVES: AtomicU64 = AtomicU64::new(0);
pub static WRITES_INTO_FREE: AtomicU64 = AtomicU64::new(0);

/// The pool's own state: one bit a slot, set while the slot is free (given back and not taken since), and each free
/// slot's link, as the title's set-up chains them (slot i to i + 1, the last to none).
struct Free {
    first: u64,
    stride: u64,
    bits: Box<[AtomicU64]>,
    next: Box<[AtomicU32]>,
}

pub static LINKS_OVERWRITTEN: AtomicU64 = AtomicU64::new(0);

fn free() -> Option<&'static Free> {
    static F: OnceLock<Free> = OnceLock::new();
    if let Some(f) = F.get() {
        return Some(f);
    }
    // Made once the pool is set up (its globals non-zero); asked before, nothing is kept and the next call tries again.
    let made = (|| {
        let base = BASE.load(Ordering::Relaxed);
        if base == 0 {
            return None;
        }
        // SAFETY: the title's globals for this build, set up before the first take.
        let (first, stride, n) = unsafe {
            let heap = *((base + HEAP) as *const u64);
            let stride = *((heap + STRIDE_AT as u64) as *const u64);
            let n = COUNTS.iter().map(|&c| u64::from(*((base + c) as *const u32))).sum::<u64>();
            (*((base + FIRST) as *const u64), stride, n)
        };
        if first == 0 || stride == 0 || n == 0 {
            return None;
        }
        // Every slot starts free (the set-up chains them all).
        let words = n.div_ceil(64) as usize;
        let bits: Box<[AtomicU64]> = (0..words).map(|_| AtomicU64::new(u64::MAX)).collect();
        let next: Box<[AtomicU32]> = (0..n).map(|i| AtomicU32::new(if i + 1 < n { (i + 1) as u32 } else { EMPTY })).collect();
        tracing::info!(first = format_args!("{first:#x}"), stride, slots = n, "lgx slots: the title's view-slot pool is kept with its links of our own");
        Some(Free { first, stride, bits, next })
    })()?;
    let _ = F.set(made);
    F.get()
}

impl Free {
    fn index(&self, at: u64) -> Option<usize> {
        let off = at.checked_sub(self.first)?;
        let i = (off / self.stride) as usize;
        (i < self.bits.len() * 64 && off % self.stride == 0).then_some(i)
    }
    /// Sets slot `i` free or taken; whether it was free before.
    fn set(&self, i: usize, free: bool) -> bool {
        let m = 1u64 << (i % 64);
        let w = &self.bits[i / 64];
        let old = if free { w.fetch_or(m, Ordering::AcqRel) } else { w.fetch_and(!m, Ordering::AcqRel) };
        old & m != 0
    }
    fn is_free(&self, i: usize) -> bool {
        self.bits[i / 64].load(Ordering::Acquire) & (1 << (i % 64)) != 0
    }
}

/// The title's return addresses on this thread, as title offsets (`+0x...`) where they are in the title.
fn callers() -> String {
    use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
    let mut frames = [std::ptr::null_mut(); 12];
    // SAFETY: fills at most the array's length.
    let n = unsafe { RtlCaptureStackBackTrace(2, frames.len() as u32, frames.as_mut_ptr(), std::ptr::null_mut()) } as usize;
    let base = BASE.load(Ordering::Relaxed) as u64;
    frames[..n]
        .iter()
        .map(|&f| {
            let a = f as u64;
            if a >= base && a < base + 0x1000_0000 { format!("+{:#x}", a - base) } else { format!("{a:#x}") }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Turns the check on for the title image at `base` (its replacements are placed by the caller).
pub fn install(base: usize) {
    BASE.store(base, Ordering::Relaxed);
    ON.store(std::env::var("LGX_SLOT_CHECK").map_or(true, |v| v.trim() != "0"), Ordering::Relaxed);
}

/// The pool as the title's globals hold it: the stride, the first slot's address and the head word.
///
/// # Safety
/// `BASE` is the mapped title image, its pool set up.
unsafe fn pool() -> (u64, u64, &'static AtomicU64) {
    let base = BASE.load(Ordering::Relaxed);
    // SAFETY: the title's pool globals, as its own code reads them.
    unsafe {
        let heap = *((base + HEAP) as *const u64);
        let stride = *((heap + STRIDE_AT as u64) as *const u64);
        (stride, *((base + FIRST) as *const u64), &*((base + HEAD) as *const AtomicU64))
    }
}

/// Pops a free slot: its address, or 0 when none is left; returns the head word last read, as the title's does.
///
/// # Safety
/// `first + stride * i` is a slot's address for every index the list holds.
unsafe fn pop(stride: u64, first: u64, head: &AtomicU64, links: Option<&[AtomicU32]>) -> (u64, u64) {
    let mut h = head.load(Ordering::Acquire);
    while h as u32 != EMPTY {
        let at = first + stride * u64::from(h as u32);
        let next = match links.and_then(|l| l.get(h as u32 as usize)) {
            Some(l) => l.load(Ordering::Acquire),
            // SAFETY: a slot on the list (caller).
            None => unsafe { (at as *const u32).read_volatile() },
        };
        match head.compare_exchange(h, u64::from(next) | (h & 0xFFFF_FFFF_0000_0000), Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return (at, h),
            Err(now) => h = now,
        }
    }
    (0, h)
}

/// Pushes slot `at`: its first dword takes the old head index; the tag is bumped. Returns the head word replaced.
///
/// # Safety
/// `at` is a slot of the pool, owned by the caller.
unsafe fn push(stride: u64, first: u64, head: &AtomicU64, at: u64, links: Option<&[AtomicU32]>) -> u64 {
    let index = ((at - first) / stride) as u32;
    let mut h = head.load(Ordering::Acquire);
    loop {
        if let Some(l) = links.and_then(|l| l.get(index as usize)) {
            l.store(h as u32, Ordering::Release);
        }
        // SAFETY: the caller's slot.
        unsafe { (at as *mut u32).write_volatile(h as u32) };
        let new = (u64::from(index) | (h & 0xFFFF_FFFF_0000_0000)).wrapping_add(1 << 32);
        match head.compare_exchange(h, new, Ordering::AcqRel, Ordering::Acquire) {
            Ok(v) => return v,
            Err(now) => h = now,
        }
    }
}

/// In place of the title's take (title+0x55AC240): `*out` = a free slot's address, or 0 when none is left.
pub extern "system" fn take(out: *mut u64) -> u64 {
    // SAFETY: placed only over the title's take, which runs after the pool's set-up; `out` is the caller's.
    let links = free().map(|f| &f.next[..]);
    let (got, h) = unsafe {
        let (stride, first, head) = pool();
        let r = pop(stride, first, head, links);
        *out = r.0;
        // An empty list returns the heap object, as the title's code does (no caller reads it).
        if r.0 == 0 { (0, *((BASE.load(Ordering::Relaxed) + HEAP) as *const u64)) } else { r }
    };
    if got != 0
        && let Some(f) = free()
        && let Some(i) = f.index(got)
    {
        // The slot's own word should still be the link we keep (none written into it while free).
        // SAFETY: the slot just taken, 32 bytes.
        let found: [u32; 8] = unsafe { (got as *const [u32; 8]).read_unaligned() };
        let ours = f.next[i].load(Ordering::Acquire);
        if found[0] != ours {
            let n = LINKS_OVERWRITTEN.fetch_add(1, Ordering::Relaxed) + 1;
            if n <= 32 || n.is_power_of_two() {
                tracing::warn!(slot = format_args!("{got:#x}"), n, link = ours, found = ?found.map(|w| format!("{w:08x}")), callers = %callers(), "lgx slots: a free slot was written while free (its link kept by us)");
            }
        }
        if ON.load(Ordering::Relaxed) && !f.set(i, false) {
            tracing::error!(slot = format_args!("{got:#x}"), callers = %callers(), "lgx slots: a slot taken that was not free");
        }
    }
    h
}

/// In place of the title's give-back (title+0x4FB0580): slot `at` goes back on the free list.
///
/// The slot is emptied first, for the card too: the title is past every use of it, and its texture may go now, which
/// neither the slot nor the card's copy of it must go on naming (the link below changes the title's first word only).
pub extern "system" fn give(at: *mut u32) -> u64 {
    if free().is_some_and(|f| f.stride == 32 && f.index(at as u64).is_some()) {
        super::create::empty_slot(at as u64);
    }
    if ON.load(Ordering::Relaxed)
        && let Some(f) = free()
        && let Some(i) = f.index(at as u64)
        && f.set(i, true)
    {
        let n = DOUBLE_GIVES.fetch_add(1, Ordering::Relaxed) + 1;
        if n <= 32 {
            tracing::error!(slot = format_args!("{:#x}", at as u64), n, callers = %callers(), "lgx slots: a slot given back twice");
        }
    }
    // SAFETY: placed only over the title's give-back; `at` is the slot its caller gives up.
    unsafe {
        let (stride, first, head) = pool();
        push(stride, first, head, at as u64, free().map(|f| &f.next[..]))
    }
}

/// The code address `at` for a report: the title's as `title+0x...`.
pub fn code(at: u64) -> String {
    let base = BASE.load(Ordering::Relaxed) as u64;
    if base != 0 && (base..base + 0x1000_0000).contains(&at) { format!("title+{:#x}", at - base) } else { format!("{at:#x}") }
}

/// The pool's first slot and how many it has (32 bytes each).
pub fn extent() -> Option<(u64, u64)> {
    free().filter(|f| f.stride == 32).map(|f| (f.first, f.next.len() as u64))
}

/// Whether `at` is a free slot of the pool now.
pub fn is_free(at: u64) -> bool {
    free().is_some_and(|f| f.index(at).is_some_and(|i| f.is_free(i)))
}

/// A view of ours is about to be written to `handle`: logged if that is a free slot of the pool.
pub fn writing(handle: u64, what: &str) {
    if !ON.load(Ordering::Relaxed) {
        return;
    }
    let Some(f) = free() else { return };
    let Some(i) = f.index(handle) else { return };
    if f.is_free(i) {
        let n = WRITES_INTO_FREE.fetch_add(1, Ordering::Relaxed) + 1;
        if n <= 32 {
            tracing::error!(slot = format_args!("{handle:#x}"), what, n, callers = %callers(), "lgx slots: a view written into a free slot");
        }
    }
}

/// A copy of ours writes `len` bytes at `at`: each slot of the pool in it is checked as a write.
pub fn copying(at: u64, len: u64) {
    let Some(f) = free().filter(|_| ON.load(Ordering::Relaxed)) else { return };
    let mut a = at;
    while a < at + len {
        if f.index(a).is_some() {
            writing(a, "copy");
        }
        a += f.stride;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pop and push over a chained pool, against a model set: every slot handed out once, the tag bumped per push,
    /// the list empty after all are taken, and the order last-in first-out.
    #[test]
    fn pop_push_model() {
        const N: usize = 64;
        const STRIDE: u64 = 32;
        let mut mem = vec![0u32; N * STRIDE as usize / 4];
        for i in 0..N {
            mem[i * 8] = if i + 1 < N { (i + 1) as u32 } else { EMPTY };
        }
        let first = mem.as_mut_ptr() as u64;
        let head = AtomicU64::new(0);
        let mut taken = std::collections::BTreeSet::new();
        for _ in 0..N {
            // SAFETY: slots of `mem`.
            let (at, _) = unsafe { pop(STRIDE, first, &head, None) };
            assert_ne!(at, 0);
            assert!(taken.insert(at));
        }
        // SAFETY: as above.
        assert_eq!(unsafe { pop(STRIDE, first, &head, None) }.0, 0);
        let (a, b) = (first + 5 * STRIDE, first + 9 * STRIDE);
        // SAFETY: as above.
        unsafe {
            push(STRIDE, first, &head, a, None);
            push(STRIDE, first, &head, b, None);
        }
        assert_eq!(head.load(Ordering::Relaxed) >> 32, 2);
        // SAFETY: as above.
        unsafe {
            assert_eq!(pop(STRIDE, first, &head, None).0, b);
            assert_eq!(pop(STRIDE, first, &head, None).0, a);
            assert_eq!(pop(STRIDE, first, &head, None).0, 0);
        }
    }

    #[test]
    fn free_bitmap() {
        let f = Free { first: 0x1000, stride: 32, bits: (0..2).map(|_| AtomicU64::new(u64::MAX)).collect(), next: Box::new([]) };
        assert_eq!(f.index(0x1000 + 32 * 70), Some(70));
        assert_eq!(f.index(0x1000 + 33), None);
        assert_eq!(f.index(0x1000 + 32 * 128), None);
        assert!(f.set(70, false));
        assert!(!f.is_free(70));
        assert!(!f.set(70, false));
        assert!(!f.set(70, true));
        assert!(f.set(70, true));
    }
}

#[cfg(test)]
mod link_tests {
    use super::*;

    /// With links of our own, a free slot's first dword overwritten does not change what the list hands out.
    #[test]
    fn own_links_ignore_slot_writes() {
        const N: usize = 8;
        const STRIDE: u64 = 32;
        let mut mem = vec![0u32; N * 8];
        let first = mem.as_mut_ptr() as u64;
        let links: Vec<AtomicU32> = (0..N).map(|i| AtomicU32::new(if i + 1 < N { i as u32 + 1 } else { EMPTY })).collect();
        let head = AtomicU64::new(0);
        // SAFETY: slots of `mem`.
        unsafe {
            assert_eq!(pop(STRIDE, first, &head, Some(&links)).0, first);
            // slot 1 is free; something writes 5 into its first dword
            *((first + STRIDE) as *mut u32) = 5;
            assert_eq!(pop(STRIDE, first, &head, Some(&links)).0, first + STRIDE);
            assert_eq!(pop(STRIDE, first, &head, Some(&links)).0, first + 2 * STRIDE, "the list follows our link, not the slot's word");
            push(STRIDE, first, &head, first + STRIDE, Some(&links));
            assert_eq!(pop(STRIDE, first, &head, Some(&links)).0, first + STRIDE);
        }
    }
}
