//! The title's constant heap under lgx, and an overflow for when it is full (`larp_game::hooks::ConstantHeap`).
//!
//! The heap (alloc 0x1400F9F00, free 0x144FB0330, init 0x145ACF100) is a bitmap of 16-byte units over a block of the
//! frame arena, which lives in the title's graphics region (`ring_command_constant_init` 0x141E86440: one 32-bit
//! reservation, flags 7, cut into pieces committed with flags 0x27). With no run of free units that fits, the alloc
//! hands out unit -1, the 16 bytes in front of the heap, with no error; the block's free later sets bits from the
//! address's low 32 bits, far outside the bitmap.
//!
//! Here, after the title's alloc, a block it could not place comes from [`Overflow`] instead, and a free of a block
//! outside the heap goes there (or, if it is not the overflow's either, is dropped). The overflow is memory the title
//! itself could have asked for: an `XMemVirtualAlloc` with the arena piece's labels (flags 0x27, protection 0x2404),
//! which lgx serves in the G slot, card-visible through its window at the title's own address, as the heap is.
//! It is made at the first block the heap could not place.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

/// The heap's unit.
const UNIT: u64 = 16;
/// Overflow sizes tried in turn (the G slot is shared with the title's other 32-bit memory).
const SIZES: [u64; 3] = [256 << 20, 64 << 20, 16 << 20];

/// Units of a block of `bytes` as the title's alloc counts them: `(bytes + 15) >> 4`.
fn units(bytes: u64) -> u64 {
    bytes.saturating_add(UNIT - 1) / UNIT
}

/// Whether the title's alloc of `bytes` had no room: it asked for units and handed out an address outside the heap
/// `[base, base + len)` (unit -1 is `base - 16`).
fn no_room(at: u64, bytes: u64, base: u64, len: u64) -> bool {
    units(bytes) as i32 > 0 && !inside(at, base, len)
}

fn inside(at: u64, base: u64, len: u64) -> bool {
    at >= base && at - base < len
}

/// A next-fit allocator of 16-byte units over `[base, base + len)`. Every block remembers its length, so a free
/// takes only the address; a free of an address it did not hand out is refused.
pub struct Overflow {
    base: u64,
    len: u64,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// Free runs, start unit to length in units, none adjacent.
    free: BTreeMap<u64, u64>,
    /// Live blocks, start unit to length in units.
    live: HashMap<u64, u64>,
    /// Where the next search starts.
    rover: u64,
    used: u64,
    peak: u64,
}

impl Overflow {
    /// An overflow over `len` bytes at `base` (16-byte aligned).
    pub fn new(base: u64, len: u64) -> Overflow {
        let mut state = State::default();
        let n = len / UNIT;
        if n > 0 {
            state.free.insert(0, n);
        }
        Overflow { base, len: n * UNIT, state: Mutex::new(state) }
    }

    /// Whether `at` is in the overflow.
    pub fn holds(&self, at: u64) -> bool {
        inside(at, self.base, self.len)
    }

    /// A block of `bytes` (one unit at least), or `None` when no free run fits.
    pub fn alloc(&self, bytes: u64) -> Option<u64> {
        let want = units(bytes).max(1);
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let rover = s.rover;
        let found = s
            .free
            .range(rover..)
            .chain(s.free.range(..rover))
            .find(|&(_, &n)| n >= want)
            .map(|(&at, &n)| (at, n))?;
        let (at, n) = found;
        s.free.remove(&at);
        if n > want {
            s.free.insert(at + want, n - want);
        }
        s.live.insert(at, want);
        s.rover = at + want;
        s.used += want;
        s.peak = s.peak.max(s.used);
        Some(self.base + at * UNIT)
    }

    /// Gives the block at `at` back; false when no live block starts there.
    pub fn free(&self, at: u64) -> bool {
        if !self.holds(at) || (at - self.base) % UNIT != 0 {
            return false;
        }
        let mut start = (at - self.base) / UNIT;
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(mut n) = s.live.remove(&start) else { return false };
        s.used -= n;
        if let Some((&before, &m)) = s.free.range(..start).next_back()
            && before + m == start
        {
            s.free.remove(&before);
            start = before;
            n += m;
        }
        if let Some(m) = s.free.remove(&(start + n)) {
            n += m;
        }
        s.free.insert(start, n);
        true
    }

    /// Bytes handed out now, and the most at once.
    pub fn used(&self) -> (u64, u64) {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        (s.used * UNIT, s.peak * UNIT)
    }

    /// Its address and length.
    pub fn range(&self) -> (u64, u64) {
        (self.base, self.len)
    }
}

/// Where the title keeps the heap's base and length (two u64), as addresses.
#[derive(Debug, Clone, Copy)]
pub struct TitleHeap {
    pub base: usize,
    pub len: usize,
}

static HEAP: OnceLock<TitleHeap> = OnceLock::new();
static OVERFLOW: OnceLock<Option<Overflow>> = OnceLock::new();
static SERVED: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);
static PEAK_SAID: AtomicU64 = AtomicU64::new(0);

/// The hooks are in place over the heap whose globals are `heap`.
pub fn install(heap: TitleHeap) {
    let _ = HEAP.set(heap);
}

/// The heap's base and length now (0, 0 before its init).
fn heap() -> (u64, u64) {
    let Some(h) = HEAP.get() else { return (0, 0) };
    // SAFETY: two u64 globals of the mapped image, written once at the heap's init.
    unsafe { (std::ptr::read_volatile(h.base as *const u64), std::ptr::read_volatile(h.len as *const u64)) }
}

/// The overflow, made at the first call (`None` if no memory could be had).
fn overflow() -> Option<&'static Overflow> {
    OVERFLOW
        .get_or_init(|| {
            use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE};
            for len in SIZES {
                let at = crate::modules::xmem::XMemVirtualAlloc(std::ptr::null_mut(), len as usize, MEM_COMMIT | MEM_RESERVE, 0x27, 0x2404);
                if at.is_null() {
                    continue;
                }
                let at = at as u64;
                tracing::info!(
                    at = format_args!("{at:#x}"),
                    mb = len >> 20,
                    card = lgx_gpu::mem::title().resolve(at).is_some(),
                    "lgx: constant heap overflow made (G slot)"
                );
                return Some(Overflow::new(at, len));
            }
            tracing::error!("lgx: constant heap overflow not made: blocks the heap cannot place stay the title's unit -1");
            None
        })
        .as_ref()
}

/// After the title's alloc of `bytes` wrote `{address, 0}` at `out`: when it had no room, a block of the overflow is
/// written there instead and returned (the alloc's return value).
///
/// # Safety
/// `out` is the title's two-u64 result of that alloc.
pub unsafe fn allocated(out: *mut u64, bytes: u64) -> Option<u64> {
    // SAFETY: by contract.
    let at = unsafe { out.read() };
    let (base, len) = heap();
    if len == 0 || !no_room(at, bytes, base, len) {
        return None;
    }
    let Some(block) = overflow().and_then(|o| o.alloc(bytes)) else {
        let n = FAILED.fetch_add(1, Ordering::Relaxed) + 1;
        if n.is_power_of_two() {
            tracing::warn!(bytes, n, "lgx: constant heap and its overflow full: the title's unit -1 handed out");
        }
        return None;
    };
    // SAFETY: by contract.
    unsafe { out.write(block) };
    let n = SERVED.fetch_add(1, Ordering::Relaxed) + 1;
    if n == 1 {
        tracing::info!(heap_mb = len >> 20, bytes, "lgx: constant heap full: blocks now come from its overflow");
    }
    if let Some(o) = OVERFLOW.get().and_then(Option::as_ref) {
        let (_, peak) = o.used();
        let mb = peak >> 20;
        if mb > 0 && mb.is_power_of_two() && PEAK_SAID.fetch_max(mb, Ordering::Relaxed) < mb {
            tracing::info!(peak_mb = mb, blocks = n, "lgx: constant heap overflow in use");
        }
    }
    Some(block)
}

/// Before the title's free of the block at `at`: whether the title's free runs (the block is the heap's). A block
/// of the overflow goes back there; any other is dropped (its free would set bits outside the bitmap).
pub fn freeing(at: u64) -> bool {
    let (base, len) = heap();
    if inside(at, base, len) {
        return true;
    }
    if OVERFLOW.get().and_then(Option::as_ref).is_some_and(|o| o.free(at)) {
        return false;
    }
    let n = DROPPED.fetch_add(1, Ordering::Relaxed) + 1;
    if n.is_power_of_two() {
        tracing::warn!(at = format_args!("{at:#x}"), n, "lgx: a constant block outside the heap and its overflow: its free dropped");
    }
    false
}

#[cfg(test)]
mod tests {
    use super::{Overflow, inside, no_room, units};

    #[test]
    fn the_titles_no_room_answer_is_told_from_a_block() {
        let (base, len) = (0x9000_0000, 18 << 20);
        assert!(no_room(base - 16, 64, base, len), "unit -1");
        assert!(!no_room(base, 64, base, len));
        assert!(!no_room(base + len - 16, 16, base, len));
        assert!(no_room(base + len, 16, base, len));
        assert!(!no_room(base - 16, 0, base, len), "no units asked: the title's cursor answer");
        assert_eq!((units(1), units(16), units(17)), (1, 1, 2));
        assert!(inside(base, base, len) && !inside(base - 1, base, len));
    }

    #[test]
    fn blocks_are_handed_out_next_fit_and_freed_by_address() {
        let o = Overflow::new(0x1000, 16 * 8);
        let a = o.alloc(16).unwrap();
        let b = o.alloc(40).unwrap();
        let c = o.alloc(1).unwrap();
        assert_eq!((a, b, c), (0x1000, 0x1010, 0x1040));
        assert_eq!(o.used(), (5 * 16, 5 * 16));
        assert!(o.alloc(16 * 4).is_none(), "three units left");
        assert!(o.free(b));
        assert!(!o.free(b), "twice");
        assert!(!o.free(b + 16), "not a block's start");
        assert!(!o.free(0x10), "not the overflow's");
        // Next fit: the rover is past c, so the run behind it goes first, then the freed one.
        assert_eq!(o.alloc(48), Some(0x1050));
        assert_eq!(o.alloc(48), Some(0x1010));
        assert!(o.free(a) && o.free(c));
        assert_eq!(o.used().0, 6 * 16);
        assert_eq!(o.used().1, 8 * 16, "five, then three more on top of two");
    }

    #[test]
    fn freed_runs_join_again() {
        let o = Overflow::new(0, 16 * 4);
        let blocks: Vec<u64> = (0..4).map(|_| o.alloc(16).unwrap()).collect();
        assert!(o.alloc(16).is_none());
        for &i in &[1usize, 3, 2, 0] {
            assert!(o.free(blocks[i]));
        }
        assert_eq!(o.alloc(64), Some(0), "one run of four again");
        assert!(o.holds(63) && !o.holds(64));
    }
}
