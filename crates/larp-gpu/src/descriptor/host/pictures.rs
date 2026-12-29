//! What kind of picture each title slot of a view heap shows, for a pass of ours that finds pictures by the title's slot
//! numbers (`crate::screenprobes`, the lamps' pictures, `LARP_PROBE_LAMP_PICTURES`; without it no table is made). A slot
//! read as another kind of view than it holds is undefined, a question for its size too: on some cards an address made of
//! what is no address. So the pass asks this table first and leaves out every slot that is not of the kind it wants.
//!
//! A byte a slot, in memory the processor writes and the card reads. The card may read slot and byte at any time: a byte
//! says 0 before its slot is written with another kind, and the new kind after it.

use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::{D3D12_SRV_DIMENSION_TEXTURE1D, D3D12_SRV_DIMENSION_TEXTURE2D, D3D12_SRV_DIMENSION_TEXTURECUBE, ID3D12Resource};

use super::{View, store_fence};

/// A null view, or none.
pub(crate) const NONE: u8 = 0;
/// A flat picture, no array.
pub(crate) const FLAT: u8 = 1;
/// A cube, no array.
pub(crate) const CUBE: u8 = 2;
/// Anything else: a buffer, constants, a view shaders write, a structure, arrays, volumes.
pub(crate) const OTHER: u8 = 3;
/// A line of texels, no array.
pub(crate) const LINE: u8 = 4;

/// The kind of the slot once `view` is made in it. A view that names no dimension is none of the three.
pub(super) fn kind(view: &View) -> u8 {
    const BUFFER: u32 = 1;
    let dimension = match view {
        View::Shader(_, Some(desc)) => desc[1],
        View::Placed(false, resource, desc) if resource[0] != BUFFER => desc[1],
        _ => return OTHER,
    };
    match dimension as i32 {
        d if d == D3D12_SRV_DIMENSION_TEXTURE2D.0 => FLAT,
        d if d == D3D12_SRV_DIMENSION_TEXTURECUBE.0 => CUBE,
        d if d == D3D12_SRV_DIMENSION_TEXTURE1D.0 => LINE,
        _ => OTHER,
    }
}

pub(super) struct Kinds {
    pub(super) buffer: ID3D12Resource,
    pub(super) gpu: u64,
    data: usize,
    /// What the table says, a byte a title slot: the mapping is not read.
    held: Box<[AtomicU8]>,
}

impl Kinds {
    /// For the `count` title slots of a heap whose null slot is `null`: the table has a byte for every slot up to that one.
    pub(super) fn new(count: u32, null: u32) -> Option<Kinds> {
        let host = crate::host::host()?;
        let bytes = (u64::from(null.max(count)) + 1).next_multiple_of(4);
        let (buffer, data) = host
            .card_mapped_buffer(crate::hostmem::Pool::Bind, bytes)
            .or_else(|| host.upload_buffer(crate::hostmem::Pool::Bind, bytes))?;
        // SAFETY: the buffer's whole mapping; a live buffer.
        let gpu = unsafe {
            std::ptr::write_bytes(data, NONE, bytes as usize);
            buffer.GetGPUVirtualAddress()
        };
        crate::host::name(&buffer, || "kinds of picture by view heap slot".to_owned());
        Some(Kinds { buffer, gpu, data: data as usize, held: (0..count).map(|_| AtomicU8::new(NONE)).collect() })
    }

    /// Slot `index` holds a view of `kind`. (Under the lock every making of the slot holds.)
    pub(super) fn set(&self, index: u32, kind: u8) {
        let Some(held) = self.held.get(index as usize) else { return };
        if held.swap(kind, Relaxed) != kind {
            // Not ahead of the descriptor written before it, nor behind the one written after it.
            store_fence();
            // SAFETY: inside the mapping, which has a byte for each slot held.
            unsafe { (self.data as *mut u8).add(index as usize).write_volatile(kind) };
            store_fence();
        }
    }

    /// Slot `index` is written next, with a view of `kind` or a null one: unless it shows that kind already it says none until
    /// it is.
    pub(super) fn begin(&self, index: u32, kind: u8) {
        if self.held.get(index as usize).is_some_and(|h| h.load(Relaxed) != kind) {
            self.set(index, NONE);
        }
    }

    /// The table as the card reads it.
    #[cfg(test)]
    pub(super) fn says(&self, index: u32) -> u8 {
        // SAFETY: inside the mapping.
        unsafe { (self.data as *const u8).add(index as usize).read_volatile() }
    }
}
