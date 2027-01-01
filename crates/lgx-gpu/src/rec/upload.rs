//! Memory a list hands the title (list method 0x4a0, `(size, alignment) -> pointer`): written by the CPU and read by
//! the card at the same address, the title's until its allocator is reset. The title's ray-tracing builder puts its
//! per-structure records there (40, 48 or 56 bytes each) and binds them as root views. Title memory in blocks, taken
//! from a free list shared by the allocators.

use std::sync::Mutex;

use crate::mem::{Class, title};
use crate::obj::once;

/// Bytes of a block; a larger request takes a block of its own.
const BLOCK: u64 = 256 << 10;

/// Blocks (address, bytes) no allocator holds.
static FREE: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());

/// An allocator's blocks and the bytes used in the last one.
#[derive(Default)]
pub struct Uploads {
    blocks: Vec<(u64, u64)>,
    used: u64,
}

impl Uploads {
    /// `size` bytes at `align` (a power of two), at an address the CPU and the card share.
    pub fn alloc(&mut self, size: u64, align: u64) -> Option<u64> {
        if !align.is_power_of_two() || align > BLOCK {
            return None;
        }
        if let Some(&(at, len)) = self.blocks.last() {
            let from = self.used.next_multiple_of(align);
            if from + size <= len {
                self.used = from + size;
                return Some(at + from);
            }
        }
        // Blocks start at 64 KiB or more, so any alignment up to that holds at their start.
        let (at, len) = block(size, align)?;
        self.blocks.push((at, len));
        self.used = size;
        Some(at)
    }

    /// Hands every block back (the card is past them).
    pub fn rewind(&mut self) {
        if !self.blocks.is_empty() {
            FREE.lock().unwrap_or_else(|e| e.into_inner()).append(&mut self.blocks);
        }
        self.used = 0;
    }
}

impl Drop for Uploads {
    fn drop(&mut self) {
        self.rewind();
    }
}

fn block(size: u64, align: u64) -> Option<(u64, u64)> {
    {
        let mut free = FREE.lock().unwrap_or_else(|e| e.into_inner());
        // The smallest that fits, so a large block is not spent on a small request.
        let fit = free.iter().enumerate().filter(|(_, b)| b.1 >= size && b.0 % align == 0).min_by_key(|(_, b)| b.1);
        if let Some((k, _)) = fit {
            return Some(free.swap_remove(k));
        }
    }
    let len = size.max(BLOCK).next_multiple_of(64 << 10);
    // Windows takes no alignment below its own 64 KiB (0 is that).
    let align = if align > 64 << 10 { align } else { 0 };
    match title().reserve_served(len, Class::Cached, 1 << 32, (1 << 40) - 1, align) {
        Ok(at) => Some((at, len)),
        Err(e) => {
            once!(error, "lgx: no memory for a list's own upload block: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Blocks do not overlap, keep their alignment, are plain memory, and come round again after a rewind.
    #[test]
    fn blocks_are_apart_aligned_and_used_again() {
        let mut u = Uploads::default();
        let mut got: Vec<(u64, u64)> = Vec::new();
        for (size, align) in [(40, 16), (48 * 7, 16), (56, 8), (BLOCK, 16), (3 * BLOCK + 1, 256), (40, 16)] {
            let at = u.alloc(size, align).unwrap();
            assert_eq!(at % align, 0);
            assert!(got.iter().all(|&(a, n)| at + size <= a || a + n <= at), "{at:#x} overlaps");
            // SAFETY: `size` bytes just handed out.
            unsafe { std::ptr::write_bytes(at as *mut u8, 0x5A, size as usize) };
            got.push((at, size));
        }
        let held = u.blocks.clone();
        u.rewind();
        let again = u.alloc(40, 16).unwrap();
        assert!(held.iter().any(|b| b.0 == again), "a block given back is used again");
        assert_eq!(u.alloc(16, 3), None);
    }
}
