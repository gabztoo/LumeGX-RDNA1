//! Allocator slabs: 256 KiB of CPU-written, card-read memory, bump-allocated by the one thread that
//! records with the allocator, rewound at the allocator's `Reset`. They hold V# tables, host records, spill tables and
//! upload memory. Memory the card writes (the capped copies of indirect records) comes from a cursor of its own. Slabs are host buffers mapped once (`lgx_vk::HostBuffer`, ReBAR VRAM where the card has it).

use std::ptr::NonNull;

use ash::vk;
use lgx_vk::HostBuffer;

use super::pool::Pool;

/// Bytes in a slab.
pub const SLAB: usize = 256 << 10;

/// One slab: a host buffer the card reads by address (ReBAR VRAM where the card has it), mapped for its life.
pub struct Slab {
    buffer: HostBuffer,
}

impl Slab {
    fn create(dev: &std::sync::Arc<lgx_vk::Device>) -> lgx_vk::Result<Slab> {
        let mut usage = vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::UNIFORM_BUFFER | vk::BufferUsageFlags::INDIRECT_BUFFER;
        if crate::trees::on() && dev.caps.ray_query {
            // The instances and matrices of the title's trees.
            usage |= vk::BufferUsageFlags::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR;
        }
        Ok(Slab { buffer: HostBuffer::new(dev, SLAB as u64, usage, true)? })
    }

    fn cpu(&self) -> NonNull<u8> {
        NonNull::new(self.buffer.ptr).expect("a mapped slab")
    }

    fn gpu(&self) -> u64 {
        self.buffer.addr
    }
}

/// Free slabs, shared by every allocator.
pub static SLABS: Pool<Box<Slab>, 256> = Pool::new();

/// A block of a slab: where the CPU writes it and where the card reads it.
#[derive(Debug, Clone, Copy)]
pub struct Block {
    pub cpu: NonNull<u8>,
    pub gpu: u64,
    /// The same place for calls that take a buffer.
    pub buffer: vk::Buffer,
    pub offset: u64,
}

impl Block {
    /// Writes `words` at the block's start.
    ///
    /// # Safety
    /// The block is at least `4 * words.len()` bytes and the card is not reading it.
    pub unsafe fn write(&self, words: &[u32]) {
        // SAFETY: per the caller; a slab is 4-aligned and never overlaps `words`.
        unsafe { std::ptr::copy_nonoverlapping(words.as_ptr(), self.cpu.as_ptr().cast::<u32>(), words.len()) };
    }
}

/// An allocator's slabs and the bump offset in the last one.
#[derive(Default)]
pub struct Cursor {
    /// Boxed: a slab moves to and from the pool as one pointer.
    #[allow(clippy::vec_box)]
    slabs: Vec<Box<Slab>>,
    used: usize,
}

impl Cursor {
    /// `size` bytes at `align` (a power of two); `None` for more than a slab or when no slab can be made.
    pub fn alloc(&mut self, dev: &std::sync::Arc<lgx_vk::Device>, size: usize, align: usize) -> Option<Block> {
        if size > SLAB {
            return None;
        }
        let at = self.used.next_multiple_of(align);
        let at = match self.slabs.last() {
            Some(_) if at + size <= SLAB => at,
            _ => {
                let slab = match SLABS.take() {
                    Some(s) => s,
                    None => Box::new(Slab::create(dev).map_err(|e| tracing::error!(error = %e, "lgx: slab")).ok()?),
                };
                self.slabs.push(slab);
                0
            }
        };
        self.used = at + size;
        let slab = self.slabs.last()?;
        // SAFETY: `at + size` is inside the slab's mapping.
        let cpu = unsafe { slab.cpu().add(at) };
        Some(Block { cpu, gpu: slab.gpu() + at as u64, buffer: slab.buffer.buffer, offset: at as u64 })
    }

    /// Hands every slab but the first back, and starts over (the card is past them).
    pub fn rewind(&mut self) {
        if self.slabs.len() > 1 {
            for slab in self.slabs.drain(1..) {
                SLABS.put(slab);
            }
        }
        self.used = 0;
    }

    /// Where the CPU sees `offset` of `buffer`, if it is a slab held, and the offset.
    #[cfg(test)]
    pub fn find(&self, buffer: vk::Buffer, offset: u64) -> Option<(NonNull<u8>, u64)> {
        let slab = self.slabs.iter().find(|s| s.buffer.buffer == buffer).filter(|_| offset < SLAB as u64)?;
        // SAFETY: inside the slab's mapping.
        Some((unsafe { slab.cpu().add(offset as usize) }, offset))
    }

    /// Slabs held.
    pub fn slabs(&self) -> usize {
        self.slabs.len()
    }
}

impl Drop for Cursor {
    fn drop(&mut self) {
        for slab in self.slabs.drain(..) {
            SLABS.put(slab);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bump_fills_a_slab_then_takes_another_and_rewinds() {
        let Some(dev) = lgx_vk::Device::shared() else {
            eprintln!("skipped: no Vulkan card");
            return;
        };
        let mut c = Cursor::default();
        let a = c.alloc(&dev, 100, 16).unwrap();
        let b = c.alloc(&dev, 4, 256).unwrap();
        assert_eq!(b.gpu - a.gpu, 256, "aligned bump in one slab");
        // SAFETY: 8 bytes of the block, not read by the card.
        unsafe { b.write(&[1, 2]) };
        // SAFETY: as above (host RAM or ReBAR: written, read back once).
        assert_eq!(unsafe { b.cpu.cast::<[u32; 2]>().read() }, [1, 2]);
        assert!(c.alloc(&dev, SLAB + 1, 4).is_none());
        let _ = c.alloc(&dev, SLAB - 100, 4).unwrap();
        assert_eq!(c.slabs(), 2);
        c.rewind();
        assert_eq!(c.slabs(), 1);
        let e = c.alloc(&dev, 4, 4).unwrap();
        assert_eq!(e.gpu, a.gpu, "rewound to the first slab's start");
    }
}
