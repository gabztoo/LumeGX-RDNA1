//! What the layer itself took of the card's memory, by owner: every `vkAllocateMemory` on a device-local heap goes
//! through here. What the driver says the process uses past this sum (and the swapchain's images) is the driver's own.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ash::vk::{self, Handle};

#[derive(Clone, Copy, Debug)]
pub enum Owner {
    /// Image heap: blocks and images with memory of their own.
    Images,
    /// The same for images the card writes, where memory is ranked ([`ranked`]); else they count as [`Owner::Images`].
    Targets,
    /// Streamed chunks' slabs.
    Slabs,
    /// The title memory's card blocks (and the zeros under its empty pages).
    TitleBlocks,
    /// Card memory the processor writes: the title's mapped heap and the layer's rings.
    Mapped,
    /// The layer's buffers with a mapping.
    Buffers,
    Untiler,
    Trees,
    /// Small images of the descriptor code.
    Other,
}

const OWNERS: usize = Owner::Other as usize + 1;

impl Owner {
    /// What Windows is to leave on the card when it is full (1: longest). AMD's driver knows few steps: 1, from 0.75 on,
    /// the middle, and 0.25 and less.
    fn priority(self) -> f32 {
        match self {
            Owner::Targets => 1.0,
            Owner::TitleBlocks | Owner::Mapped | Owner::Buffers | Owner::Untiler | Owner::Trees | Owner::Other => 0.9,
            Owner::Slabs => 0.5,
            // (Textures: a slow read of one is small beside a pass that draws into PC memory.)
            Owner::Images => 0.25,
        }
    }
}

/// Whether the device was made with `VK_EXT_memory_priority`. The driver then no longer puts the memory of targets first by
/// itself: [`allocate`] says it for every owner, and targets may not share memory with textures.
static RANKED: AtomicBool = AtomicBool::new(false);

pub fn ranked() -> bool {
    RANKED.load(Ordering::Relaxed)
}

pub(crate) fn rank(on: bool) {
    RANKED.store(on, Ordering::Relaxed);
}

/// Pipelines made since the start, and the bytes of the pipeline binaries they were made as or from (the code the
/// driver keeps for them is about that).
pub static PIPELINES: AtomicU64 = AtomicU64::new(0);
pub static PIPELINE_BINARY_BYTES: AtomicU64 = AtomicU64::new(0);
/// Bytes of the swapchain's images, from their number, size and format (the driver allocates them).
pub static SWAPCHAIN_BYTES: AtomicU64 = AtomicU64::new(0);

struct Ledger {
    held: HashMap<u64, (Owner, u64)>,
    bytes: [u64; OWNERS],
}

static LEDGER: Mutex<Option<Ledger>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Ledger) -> R) -> R {
    let mut l = LEDGER.lock().unwrap_or_else(|e| e.into_inner());
    f(l.get_or_insert_with(|| Ledger { held: HashMap::new(), bytes: [0; OWNERS] }))
}

/// `vkAllocateMemory`, counted for `owner` where the memory type is on a device-local heap.
///
/// # Safety
/// As `ash::Device::allocate_memory`; `props` are those of `d`'s physical device.
pub unsafe fn allocate(d: &ash::Device, props: &vk::PhysicalDeviceMemoryProperties, info: &vk::MemoryAllocateInfo<'_>, owner: Owner) -> ash::prelude::VkResult<vk::DeviceMemory> {
    let heap = props.memory_types[info.memory_type_index as usize].heap_index as usize;
    let on_card = props.memory_heaps[heap].flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL);
    let mut info = *info;
    let mut priority = vk::MemoryPriorityAllocateInfoEXT::default().priority(owner.priority());
    if on_card && ranked() {
        priority.p_next = info.p_next;
        info.p_next = (&raw const priority).cast();
    }
    // SAFETY: the caller's; `priority` outlives the call.
    let memory = unsafe { d.allocate_memory(&info, None) }?;
    if on_card {
        with(|l| {
            l.held.insert(memory.as_raw(), (owner, info.allocation_size));
            l.bytes[owner as usize] += info.allocation_size;
        });
    }
    Ok(memory)
}

/// `vkFreeMemory` of memory from [`allocate`].
///
/// # Safety
/// As `ash::Device::free_memory`.
pub unsafe fn free(d: &ash::Device, memory: vk::DeviceMemory) {
    with(|l| {
        if let Some((owner, size)) = l.held.remove(&memory.as_raw()) {
            l.bytes[owner as usize] -= size;
        }
    });
    // SAFETY: the caller's.
    unsafe { d.free_memory(memory, None) };
}

/// Bytes held per owner, in [`Owner`]'s order.
pub fn bytes() -> [u64; OWNERS] {
    with(|l| l.bytes)
}

#[cfg(test)]
mod tests {
    use super::{Owner, bytes};
    use crate::card_store::{SLAB, free_slab, make_slab};

    /// Targets leave the card last and textures first, each in a step of the driver's of its own.
    #[test]
    fn owners_are_ranked() {
        let of = |o: Owner| o.priority();
        assert!(of(Owner::Targets) == 1.0 && of(Owner::Images) <= 0.25);
        for o in [Owner::TitleBlocks, Owner::Mapped, Owner::Buffers, Owner::Untiler, Owner::Trees, Owner::Other] {
            assert!((0.75..1.0).contains(&of(o)), "{o:?}");
        }
        assert!((0.3..0.75).contains(&of(Owner::Slabs)));
    }

    #[test]
    fn a_slab_is_counted_while_it_is_held() {
        let Some(dev) = crate::Device::shared() else { return };
        let held = || bytes()[Owner::Slabs as usize];
        let before = held();
        let slab = make_slab(&dev).expect("a slab");
        assert_eq!(held(), before + SLAB);
        free_slab(&dev, slab);
        assert_eq!(held(), before);
    }
}
