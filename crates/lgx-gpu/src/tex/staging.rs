//! Upload staging: slices of one persistent host-visible ring, freed when the submission that copies from them
//! completes (submissions complete in order on the queue, so the ring frees in order). Driver allocations per
//! texture cost a kernel call each to make and to free: with a streaming world's thousands of uploads they held the
//! title's submit thread for seconds. A slice the ring cannot hold (larger than it, or the ring full) gets its own
//! buffer, as before.

use ash::vk;
use lgx_vk::device::HostBuffer;
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

/// Ring bytes.
pub const RING: u64 = 256 << 20;
/// Slice alignment (copy offsets of every format, compressed blocks included).
const ALIGN: u64 = 256;

struct Ring {
    buf: HostBuffer,
    slots: Slots,
}

/// Which bytes of the ring are taken.
#[derive(Default)]
struct Slots {
    /// Next allocation's offset.
    head: u64,
    /// Live slices: offset -> end.
    live: BTreeMap<u64, u64>,
}

// SAFETY: a mapped host buffer, used under the lock.
unsafe impl Send for Ring {}

fn ring() -> Option<&'static Mutex<Ring>> {
    static R: OnceLock<Option<Mutex<Ring>>> = OnceLock::new();
    R.get_or_init(|| {
        let host = crate::host::vk()?;
        let buf = HostBuffer::new(&host.dev, RING, vk::BufferUsageFlags::TRANSFER_SRC, false).ok()?;
        Some(Mutex::new(Ring { buf, slots: Slots::default() }))
    })
    .as_ref()
}

impl Slots {
    /// Whether `[at, at + len)` holds no live slice.
    fn free(&self, at: u64, len: u64) -> bool {
        self.live.range(..at + len).next_back().is_none_or(|(_, &end)| end <= at)
    }

    fn take(&mut self, len: u64) -> Option<u64> {
        let len = len.next_multiple_of(ALIGN);
        if len > RING {
            return None;
        }
        let at = if self.head + len <= RING { self.head } else { 0 };
        if !self.free(at, len) {
            return None;
        }
        self.live.insert(at, at + len);
        self.head = at + len;
        Some(at)
    }
}

/// A staging slice: `len` bytes at `ptr`, the copy source `buffer` at `offset`.
pub struct Staging {
    pub buffer: vk::Buffer,
    pub offset: u64,
    pub ptr: *mut u8,
    pub len: u64,
    own: Option<HostBuffer>,
}

// SAFETY: host-visible memory owned by the slice until it drops.
unsafe impl Send for Staging {}
unsafe impl Sync for Staging {}

impl Staging {
    /// `len` bytes from the ring, if it has them free now.
    pub fn in_ring(len: u64) -> Option<Staging> {
        let r = ring()?;
        let mut r = r.lock().unwrap_or_else(|e| e.into_inner());
        let at = r.slots.take(len)?;
        // SAFETY: inside the mapped ring.
        let ptr = unsafe { r.buf.ptr.add(at as usize) };
        Some(Staging { buffer: r.buf.buffer, offset: at, ptr, len, own: None })
    }

    /// `len` bytes from the ring, or a buffer of their own.
    pub fn new(len: u64) -> Option<Staging> {
        if let Some(r) = ring() {
            let mut r = r.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(at) = r.slots.take(len) {
                // SAFETY: inside the mapped ring.
                let ptr = unsafe { r.buf.ptr.add(at as usize) };
                return Some(Staging { buffer: r.buf.buffer, offset: at, ptr, len, own: None });
            }
        }
        OWN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let host = crate::host::vk()?;
        let b = HostBuffer::new(&host.dev, len, vk::BufferUsageFlags::TRANSFER_SRC, false).ok()?;
        Some(Staging { buffer: b.buffer, offset: 0, ptr: b.ptr, len, own: Some(b) })
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if self.own.is_none()
            && let Some(r) = ring()
        {
            r.lock().unwrap_or_else(|e| e.into_inner()).slots.live.remove(&self.offset);
        }
    }
}

/// Slices that got a buffer of their own (the ring full, or too small).
pub static OWN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slices_wrap_and_never_overlap_live_ones() {
        let mut r = Slots::default();
        let a = r.take(RING / 2).unwrap();
        let b = r.take(RING / 4).unwrap();
        assert_eq!((a, b), (0, RING / 2));
        assert!(r.take(RING / 2).is_none(), "wraps to 0, still live");
        r.live.remove(&a);
        assert_eq!(r.take(RING / 2), Some(0), "freed slice reused after the wrap");
        assert!(r.take(RING / 4 + ALIGN).is_none(), "would overlap b");
        r.live.remove(&b);
        assert_eq!(r.take(RING / 4), Some(RING / 2));
    }
}
