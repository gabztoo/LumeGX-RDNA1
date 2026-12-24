//! The title's fixed heaps, committed as they are first touched
//! (`LARP_HEAPS_FIRST_TOUCH`, off unless asked for).
//!
//! The title makes its main heap and two more at the start, each with one call
//! that reserves and commits the console's size for it (`xmem_init_memtype_heaps`,
//! memtypes 0, 4 and 5: 1162, 194 and 258 MB as a Series S). Windows counts all
//! of that against its commit limit. Here they are only reserved, and committed
//! by [`BLOCK`]s: by a handler at the first access from user code, and ahead of
//! what the kernel reads or writes there for us ([`touch`], by
//! `crate::wcdemand::touch`). A block once committed stays. What was never
//! written holds zeros either way.
//!
//! **Why it is off.** The kernel faults nowhere: a call into Windows with a
//! place in a block never touched fails (`ERROR_NOACCESS`). The layer's own
//! copies, its storage and the title's `ReadFile` and `fread` commit ahead. The
//! title's other calls into Windows go there straight (sockets, `WriteFile`,
//! waits, queries), and so do the libraries it brings. A block is 2 MB so that
//! next to nothing of that is left: the title's general heap keeps a 16-byte
//! record before each allocation, and so before what follows one, so that one
//! under 2 MB should lie in blocks its heap has written to. That is reasoned
//! and not measured, and a larger buffer given to such a call would fail.
//!
//! `auto`: where the commit limit is small, as for the write-combined heap
//! (`crate::wcdemand`); `1`: anywhere.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

/// What is committed at once: the page the title asks for its heaps.
const BLOCK: usize = 2 << 20;
/// Blocks a heap has at most (2 GiB), and heaps.
const BLOCKS: usize = 1024;
const HEAPS: usize = 4;
/// The least a heap is.
const LEAST: usize = 64 << 20;

struct Heap {
    /// Its start (0: none), end and protection.
    base: AtomicUsize,
    end: AtomicUsize,
    protect: AtomicUsize,
    /// By block: committed.
    there: [AtomicU64; BLOCKS / 64],
}

static HEAP: [Heap; HEAPS] = [const {
    Heap {
        base: AtomicUsize::new(0),
        end: AtomicUsize::new(0),
        protect: AtomicUsize::new(0),
        there: [const { AtomicU64::new(0) }; BLOCKS / 64],
    }
}; HEAPS];
/// Heaps there are.
static COUNT: AtomicUsize = AtomicUsize::new(0);
/// Blocks committed for an access, ahead of the kernel, and refused asks.
static DONE: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
const FAULTS: usize = 0;
const AHEAD: usize = 1;
const REFUSED: usize = 2;

/// Whether a reservation with these arguments of `XMemVirtualAlloc` is one of
/// those heaps' and is to be made without its commit.
pub fn on_demand(kind: u32, flags: u64, protect: u32, size: usize) -> bool {
    use crate::caps::Switch;
    is_fixed_heap(kind, flags, protect, size)
        && COUNT.load(Relaxed) < HEAPS
        && match Switch::from_env_or("LARP_HEAPS_FIRST_TOUCH", Switch::Off) {
            Switch::Off => false,
            on => crate::wcdemand::first_touch_for(on, crate::commitmem::left_of()[1]),
        }
}

/// The three heaps' arguments: 2 MB pages reserved and committed, reached by
/// both processors, labelled GPU coherent.
fn is_fixed_heap(kind: u32, flags: u64, protect: u32, size: usize) -> bool {
    (kind, flags, protect) == (0x2000_3000, 0x183, 0x2_2004) && (LEAST..=BLOCKS * BLOCK).contains(&size)
}

/// Such a heap was reserved at `[base, base + len)`, its pages to be committed
/// with the host protection `protect`. The title has not seen the address yet.
pub fn reserved(base: usize, len: usize, protect: u32) {
    let Some(heap) = HEAP.get(COUNT.load(Relaxed)) else { return };
    heap.protect.store(protect as usize, Relaxed);
    heap.end.store(base + len, Relaxed);
    heap.base.store(base, Relaxed);
    COUNT.fetch_add(1, Relaxed);
    install();
    tracing::info!(
        at = format_args!("{base:#x}"),
        mb = len >> 20,
        "one of the game's fixed heaps: committed at the first touch (LARP_HEAPS_FIRST_TOUCH)"
    );
}

impl Heap {
    /// The heap `at` lies in.
    fn of(at: usize) -> Option<&'static Heap> {
        HEAP[..COUNT.load(Relaxed).min(HEAPS)].iter().find(|h| h.base.load(Relaxed) <= at && at < h.end.load(Relaxed))
    }

    fn has(&self, block: usize) -> bool {
        self.there[block / 64].load(Relaxed) >> (block % 64) & 1 != 0
    }

    /// Commits block `block`: false if the system has no memory for it for as
    /// long as it is asked. Called in a fault: takes no lock, allocates nothing.
    fn commit(&self, block: usize) -> bool {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, VirtualAlloc};
        let at = self.base.load(Relaxed) + block * BLOCK;
        let len = BLOCK.min(self.end.load(Relaxed) - at);
        let mut tries = 0;
        // SAFETY: pages of the heap's reservation; a committed page stays as
        // it is.
        while unsafe { VirtualAlloc(at as *const _, len, MEM_COMMIT, self.protect.load(Relaxed) as u32) }.is_null() {
            DONE[REFUSED].fetch_add(1, Relaxed);
            if !crate::shortmem::block_refused(BLOCK, tries) {
                return false;
            }
            tries += 1;
        }
        self.there[block / 64].fetch_or(1 << (block % 64), Relaxed);
        true
    }
}

/// The kernel is about to read or write `[at, at + len)`, which faults nowhere:
/// what of it lies in such a heap is committed.
#[inline]
pub(crate) fn touch(at: usize, len: usize) {
    if COUNT.load(Relaxed) == 0 || len == 0 {
        return;
    }
    for heap in &HEAP[..COUNT.load(Relaxed).min(HEAPS)] {
        let (base, end) = (heap.base.load(Relaxed), heap.end.load(Relaxed));
        let (from, to) = (at.max(base), at.saturating_add(len).min(end));
        if from < to {
            for block in ((from - base) / BLOCK..(to - base).div_ceil(BLOCK)).filter(|&b| !heap.has(b)) {
                DONE[AHEAD].fetch_add(u64::from(heap.commit(block)), Relaxed);
            }
        }
    }
}

/// Installs the handler for the first access of a block, once.
fn install() {
    use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, NTSTATUS};
    use windows_sys::Win32::System::Diagnostics::Debug::{
        AddVectoredExceptionHandler, EXCEPTION_CONTINUE_EXECUTION, EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS,
    };
    unsafe extern "system" fn first(info: *mut EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the system passes the exception being dispatched.
        let r = unsafe { &*(*info).ExceptionRecord };
        if r.ExceptionCode != EXCEPTION_ACCESS_VIOLATION as NTSTATUS || r.NumberParameters < 2 {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        let (what, at) = (r.ExceptionInformation[0], r.ExceptionInformation[1]);
        let Some(heap) = Heap::of(at).filter(|_| what <= 1) else { return EXCEPTION_CONTINUE_SEARCH };
        // (Another thread may have had it meanwhile: the access is made again
        // all the same. The title changes no protection there, and the layer
        // guards none of it.)
        let block = (at - heap.base.load(Relaxed)) / BLOCK;
        if !heap.has(block) {
            DONE[FAULTS].fetch_add(1, Relaxed);
            if !heap.commit(block) {
                return EXCEPTION_CONTINUE_SEARCH;
            }
        }
        EXCEPTION_CONTINUE_EXECUTION
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: a handler that reads the record it is given and commits memory
    // of the heaps'.
    ONCE.call_once(|| unsafe {
        AddVectoredExceptionHandler(1, Some(first));
    });
}

/// For the account's line: how much of the heaps is committed, and what had it so.
pub(crate) fn line() -> String {
    let n = COUNT.load(Relaxed).min(HEAPS);
    if n == 0 {
        return String::new();
    }
    let each: Vec<String> = HEAP[..n]
        .iter()
        .map(|h| {
            let blocks: u32 = h.there.iter().map(|b| b.load(Relaxed).count_ones()).sum();
            let size = h.end.load(Relaxed) - h.base.load(Relaxed);
            format!("{} of {}", (blocks as usize * BLOCK).min(size) >> 20, size >> 20)
        })
        .collect();
    let done = |i: usize| DONE[i].load(Relaxed);
    format!(
        "; the game's fixed heaps committed at the first touch: {} ({} blocks of 2 MB for an access, {} ahead of the system's, {} asks refused)",
        each.join(", "),
        done(FAULTS),
        done(AHEAD),
        done(REFUSED)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_three_heaps_are_taken_and_only_when_asked() {
        const MB: usize = 1 << 20;
        for mb in [1162, 194, 258, 1172, 563, 596] {
            assert!(is_fixed_heap(0x2000_3000, 0x183, 0x2_2004, mb * MB), "{mb}");
        }
        // The write-combined heap, the 20 MB heap and a small ask with the same arguments.
        assert!(!is_fixed_heap(0x2000_3000, 0x283, 0x2404, 1277 * MB));
        assert!(!is_fixed_heap(0x2040_3000, 0x181, 4, 20 * MB));
        assert!(!is_fixed_heap(0x2000_3000, 0x183, 0x2_2004, 2 * MB));
        assert!(!on_demand(0x2000_3000, 0x183, 0x2_2004, 1162 * MB), "off unless asked for");
    }

    #[test]
    fn a_heap_is_committed_where_it_is_touched() {
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_READWRITE, VirtualAlloc, VirtualQuery,
        };
        const LEN: usize = 65 << 20;
        // SAFETY: a reservation of this test's, kept to the end of the run as
        // the heaps are.
        let base = unsafe { VirtualAlloc(std::ptr::null(), LEN, MEM_RESERVE | 0x20_0000, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        reserved(base, LEN, PAGE_READWRITE);
        let there = |at: usize| {
            // SAFETY: plain data the query fills in.
            let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
            // SAFETY: a sized out structure.
            unsafe { VirtualQuery(at as *const _, &mut info, size_of_val(&info)) };
            info.State == MEM_COMMIT
        };
        assert!(!there(base));
        // SAFETY: inside the heap; the handler commits it.
        unsafe {
            let at = (base + 5 * BLOCK + 64) as *mut u64;
            assert_eq!(at.read_volatile(), 0);
            at.write_volatile(7);
            assert_eq!(at.read_volatile(), 7);
            // The last block is half a one.
            ((base + LEN - 1) as *mut u8).write_volatile(1);
        }
        assert!(there(base + 5 * BLOCK) && there(base + 6 * BLOCK - 1) && !there(base + 6 * BLOCK) && !there(base + 4 * BLOCK));
        // The kernel's reads, by the layer's way.
        let mut bytes = vec![1u8; BLOCK];
        assert!(crate::host::read_into((base + 8 * BLOCK + 4096) as *const u8, &mut bytes));
        assert!(bytes.iter().all(|&b| b == 0) && there(base + 8 * BLOCK) && there(base + 9 * BLOCK) && !there(base + 10 * BLOCK));
        // Many threads at once at one block.
        std::thread::scope(|s| {
            for i in 0..8 {
                // SAFETY: as above, each its own byte.
                s.spawn(move || unsafe { ((base + 20 * BLOCK + i * 4096) as *mut u8).write_volatile(i as u8) });
            }
        });
        // (Five blocks, the half one counted whole.)
        assert!(line().contains(": 10 of 65 ("), "{}", line());
    }
}
