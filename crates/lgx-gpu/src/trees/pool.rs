//! Card memory for trees: blocks of [`BLOCK`], trees placed inside them, [`MOST`] in all. The title's own tree memory is
//! never written; what the title sizes and frees is only its names (`super::names`).
//!
//! A tree goes when the last that holds it does (its name, a top level it is in, a list), and its place is free once the
//! card is past everything sent by then ([`crate::mem::retire`]).

use std::sync::{Arc, Mutex, MutexGuard};

use ash::vk;
use lgx_vk::queues::Shared;

use crate::mem::heap::Ranges;
use crate::mem::retire::{self, Thing};

/// A block. (The title's trees take 150 to 230 MiB in the places measured, updated ones twice or thrice.)
const BLOCK: u64 = 64 << 20;
/// The most all blocks take together. Past it a tree is refused, and rays do not find what it was of.
pub(super) const MOST: u64 = 1536 << 20;
/// Vulkan's alignment of a tree in its buffer.
const ALIGN: u64 = 256;

/// The places in the blocks, without the blocks.
#[derive(Default)]
struct Places {
    blocks: Vec<Ranges>,
    bytes: u64,
}

/// Where a tree is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    block: usize,
    at: u64,
    len: u64,
}

impl Places {
    fn take(&mut self, len: u64) -> Option<Place> {
        let len = len.next_multiple_of(ALIGN);
        self.blocks.iter_mut().enumerate().find_map(|(block, r)| r.take(len, ALIGN).map(|at| Place { block, at, len }))
    }

    /// The block to make for a tree of `len` bytes that has no place: one of its own if it is larger than one. `None`
    /// at the limit.
    fn next(&self, len: u64) -> Option<u64> {
        let block = len.next_multiple_of(BLOCK);
        (self.bytes + block <= MOST).then_some(block)
    }

    fn add(&mut self, block: u64) {
        self.blocks.push(Ranges::new(block));
        self.bytes += block;
    }

    fn give(&mut self, p: Place) {
        self.blocks[p.block].give(p.at, p.len);
    }
}

pub struct Pool {
    dev: Arc<lgx_vk::Device>,
    fns: ash::khr::acceleration_structure::Device,
    /// The places, and each block's buffer. Blocks are kept to the end.
    held: Mutex<(Places, Vec<vk::Buffer>)>,
    grow: Mutex<()>,
}

/// A buffer of card memory with an address, for the life of the process.
pub fn card_buffer(dev: &lgx_vk::Device, len: u64, usage: vk::BufferUsageFlags) -> lgx_vk::Result<vk::Buffer> {
    let d = &dev.raw;
    // SAFETY: plain creation on a live device; what was made is destroyed where the next step fails.
    unsafe {
        let buffer = d.create_buffer(&vk::BufferCreateInfo::default().size(len).usage(usage | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS).shared(), None)?;
        let need = d.get_buffer_memory_requirements(buffer);
        let bind = || -> lgx_vk::Result<()> {
            let kind = dev.mem_type(need.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL).ok_or(lgx_vk::Error::NoMemoryType)?;
            let mut how = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
            let memory = lgx_vk::ledger::allocate(d, &dev.mem_props, &vk::MemoryAllocateInfo::default().allocation_size(need.size).memory_type_index(kind).push_next(&mut how), lgx_vk::ledger::Owner::Trees)?;
            d.bind_buffer_memory(buffer, memory, 0).inspect_err(|_| lgx_vk::ledger::free(d, memory))?;
            Ok(())
        };
        match bind() {
            Ok(()) => Ok(buffer),
            Err(e) => {
                d.destroy_buffer(buffer, None);
                Err(e)
            }
        }
    }
}

impl Pool {
    pub fn new(dev: &Arc<lgx_vk::Device>, fns: ash::khr::acceleration_structure::Device) -> Pool {
        Pool { dev: dev.clone(), fns, held: Mutex::default(), grow: Mutex::default() }
    }

    fn held(&self) -> MutexGuard<'_, (Places, Vec<vk::Buffer>)> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn place(&self, len: u64) -> Option<(Place, vk::Buffer)> {
        let mut h = self.held();
        let p = h.0.take(len)?;
        Some((p, h.1[p.block]))
    }

    /// Serialize growth only. A concurrent allocation must not take the pool past its cap.
    fn room(&self, len: u64) -> Option<(Place, vk::Buffer)> {
        if let Some(p) = self.place(len) {
            return Some(p);
        }
        let _grow = self.grow.lock().unwrap_or_else(|e| e.into_inner());
        if self.held().0.bytes >= MOST * 3 / 4 {
            super::names::end_idle();
        }
        loop {
            if let Some(p) = self.place(len) {
                return Some(p);
            }
            let block = self.held().0.next(len)?;
            let buffer = card_buffer(&self.dev, block, vk::BufferUsageFlags::ACCELERATION_STRUCTURE_STORAGE_KHR)
                .map_err(|e| crate::obj::once!(error, error = %e, "lgx trees: no card memory for a block"))
                .ok()?;
            let mut h = self.held();
            h.0.add(block);
            h.1.push(buffer);
        }
    }

    /// A tree of `len` bytes, not built yet. `None` where there is no room for it (the names nothing uses end then, so
    /// that there is some later).
    pub fn tree(&'static self, ty: vk::AccelerationStructureTypeKHR, len: u64) -> Option<Arc<Tree>> {
        let Some((place, buffer)) = self.room(len) else {
            let ended = super::names::end_idle();
            crate::obj::once!(warn, len, ended, "lgx trees: their memory is full; rays do not find what has none");
            return None;
        };
        let ci = vk::AccelerationStructureCreateInfoKHR::default().buffer(buffer).offset(place.at).size(len).ty(ty);
        // SAFETY: a place of ours inside the buffer, aligned; live handles.
        let made = unsafe { self.fns.create_acceleration_structure(&ci, None) };
        match made {
            Ok(handle) => {
                // SAFETY: as above.
                let address = unsafe { self.fns.get_acceleration_structure_device_address(&vk::AccelerationStructureDeviceAddressInfoKHR::default().acceleration_structure(handle)) };
                Some(Arc::new(Tree { handle, address, place: Some((self, place)), bottoms: Mutex::default() }))
            }
            Err(e) => {
                crate::obj::once!(error, error = %e, "lgx trees: vkCreateAccelerationStructureKHR");
                self.held().0.give(place);
                None
            }
        }
    }
}

/// A tree on the card: built once, then never changed.
pub struct Tree {
    pub handle: vk::AccelerationStructureKHR,
    /// What an instance or a ray query names it by.
    pub address: u64,
    /// (none in tests)
    place: Option<(&'static Pool, Place)>,
    /// A top level's bottom levels.
    bottoms: Mutex<Vec<Arc<Tree>>>,
}

impl Tree {
    /// This top level names `bottoms`: they stay as long as it does. Those it named before.
    pub fn hold(&self, bottoms: Vec<Arc<Tree>>) -> Vec<Arc<Tree>> {
        std::mem::replace(&mut *self.bottoms.lock().unwrap_or_else(|e| e.into_inner()), bottoms)
    }

    #[cfg(test)]
    pub fn stand_in(address: u64) -> Arc<Tree> {
        Arc::new(Tree { handle: vk::AccelerationStructureKHR::null(), address, place: None, bottoms: Mutex::default() })
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let Some((pool, place)) = self.place.take() else { return };
        let handle = self.handle;
        retire::retire(Thing::Run(Box::new(move |_| {
            // SAFETY: the card is past every use, and nothing names the tree any more.
            unsafe { pool.fns.destroy_acceleration_structure(handle, None) };
            pool.held().0.give(place);
        })));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_apart_aligned_and_used_again() {
        let mut p = Places::default();
        assert_eq!(p.take(1000), None, "no block yet");
        assert_eq!(p.next(1000), Some(BLOCK));
        p.add(BLOCK);
        let a = p.take(1000).unwrap();
        let b = p.take(1).unwrap();
        assert_eq!((a.at, a.len, b.at, b.len), (0, 1024, 1024, 256));
        p.give(a);
        assert_eq!(p.take(1024), Some(a));
        p.give(a);
        p.give(b);
        assert_eq!(p.take(BLOCK), Some(Place { block: 0, at: 0, len: BLOCK }), "whole again");
    }

    #[test]
    fn blocks_end_at_the_limit() {
        let mut p = Places::default();
        assert_eq!(p.next(BLOCK + 1), Some(2 * BLOCK), "a tree larger than a block gets one it fits in");
        while let Some(block) = p.next(1) {
            p.add(block);
        }
        assert_eq!(p.bytes, MOST);
        assert!(p.take(BLOCK).is_some(), "what is there is still handed out");
        assert_eq!(p.next(1), None);
    }
}
