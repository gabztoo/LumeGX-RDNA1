//! Tiled console textures into rows, on the card: a compute program (`untile.comp`) reads the title's bytes where they
//! lie and writes rows to scratch memory of the card, from which image copies take them. No processor touches the
//! bytes, and they cross the bus at most once.
//!
//! **Addresses.** In the modes without pipe or bank XOR each bit of a coordinate has one place in the address inside a
//! block, so a mip is told by three words of 4-bit places ([`Place::bits`]) and no table is kept. The program copies
//! cells: an element, or the 4 bytes of smaller ones that lie side by side in every mode. It uses card addresses and
//! push constants alone, so it runs on any card the layer's device can be made on.
//!
//! **Scratch.** One buffer for the run. A pass fills it, the copies empty it, and a barrier later the next pass fills
//! it again, in this command buffer or the next: all are sent to one queue, so nothing has to be kept track of.

use std::sync::Arc;

use ash::vk;

use crate::queues::Shared;
use crate::submit::barrier;
use crate::{Device, Error, Result};

/// `untile.comp`, compiled; and the FNV-1a of the source it was compiled from (the test holds them together).
const SPIRV: &[u8] = include_bytes!("untile.spv");
#[cfg(test)]
const SOURCE: u64 = 0xe24e_86df_1a10_34e3;

/// Bytes of scratch. A mip that does not fit goes in runs of rows.
pub const SCRATCH: u64 = 16 << 20;
/// Threads of a group in x and in y.
const GROUP: u32 = 8;

/// Where one mip (or some rows of it) lies and where its rows go. x counts cells, y and z elements.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Place {
    /// Address of the mip's first block in slab 0.
    pub src: u64,
    /// Address of the first row; [`Untiler::record`] sets it.
    pub dst: u64,
    /// For x, y and z: nibble `i` is the address bit that coordinate bit `i` goes to.
    pub bits: [u32; 3],
    /// [`Place::logs`].
    pub logs: u32,
    /// What to write: cells, rows, slices.
    pub size: [u32; 3],
    /// Blocks in a row of blocks.
    pub pitch: u32,
    /// The first cell, row and slice; a mip of the tail starts inside its block.
    pub from: [u32; 3],
    /// Added to z inside a block.
    pub tail_z: u32,
    /// Bytes from one slab of slices to the next.
    pub slab: u32,
    /// Bytes from one written row, and one written slice, to the next.
    pub row: u32,
    pub plane: u32,
}

const PUSH: usize = 76;
const _: () = assert!(std::mem::offset_of!(Place, plane) + 4 == PUSH);

impl Place {
    /// Log2 of a block's cells, rows and slices, of its bytes, and of a cell's bytes.
    pub fn logs(block: [u32; 3], bytes: u32, cell: u32) -> u32 {
        block[0] | block[1] << 4 | block[2] << 8 | bytes << 12 | cell << 17
    }

    /// Bytes it writes.
    pub fn bytes(&self) -> u64 {
        u64::from(self.plane) * u64::from(self.size[2])
    }

    /// What `untile.comp` reads for the cell at `x`, `y`, `z` of what it writes: its model for the tests.
    pub fn source(&self, x: u32, y: u32, z: u32) -> u64 {
        let spread = |c: u32, to: u32| (0..8).map(|i| ((c >> i) & 1) << ((to >> (4 * i)) & 15)).fold(0, |a, b| a | b);
        let log = |at: u32| (self.logs >> at) & 15;
        let (lx, ly, lz, block) = (log(0), log(4), log(8), (self.logs >> 12) & 31);
        let low = |c: u32, l: u32| c & ((1 << l) - 1);
        let (x, y, z) = (x + self.from[0], y + self.from[1], z + self.from[2]);
        let inside = spread(low(x, lx), self.bits[0]) | spread(low(y, ly), self.bits[1]) | spread(low(z, lz) + self.tail_z, self.bits[2]);
        let blocks = (y >> ly) * self.pitch + (x >> lx);
        self.src + u64::from(z >> lz) * u64::from(self.slab) + (u64::from(blocks) << block) + u64::from(inside)
    }
}

/// One dispatch, and the image copy that takes its rows.
#[derive(Debug, Clone, Copy)]
pub struct Piece {
    pub image: vk::Image,
    pub place: Place,
    /// `buffer_offset` is set by [`Untiler::record`].
    pub copy: vk::BufferImageCopy,
}

/// The program on the card and its scratch memory.
pub struct Untiler {
    dev: Arc<Device>,
    layout: vk::PipelineLayout,
    pipe: vk::Pipeline,
    scratch: vk::Buffer,
    memory: vk::DeviceMemory,
    at: u64,
}

impl Untiler {
    pub fn new(dev: &Arc<Device>) -> Result<Untiler> {
        let d = &dev.raw;
        let code: Vec<u32> = SPIRV.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        let range = [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::COMPUTE).size(PUSH as u32)];
        // SAFETY: plain creation on a live device. What was made before a failure goes with `made`.
        unsafe {
            let mut made = Untiler {
                dev: dev.clone(),
                layout: vk::PipelineLayout::null(),
                pipe: vk::Pipeline::null(),
                scratch: vk::Buffer::null(),
                memory: vk::DeviceMemory::null(),
                at: 0,
            };
            made.layout = d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().push_constant_ranges(&range), None)?;
            let module = d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None)?;
            let stage = vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::COMPUTE).module(module).name(c"main");
            let pipe = d.create_compute_pipelines(vk::PipelineCache::null(), &[vk::ComputePipelineCreateInfo::default().stage(stage).layout(made.layout)], None);
            d.destroy_shader_module(module, None);
            made.pipe = pipe.map_err(|(_, e)| e)?[0];
            let usage = vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS;
            made.scratch = d.create_buffer(&vk::BufferCreateInfo::default().size(SCRATCH).usage(usage).shared(), None)?;
            let req = d.get_buffer_memory_requirements(made.scratch);
            let kind = dev.mem_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL).ok_or(Error::NoMemoryType)?;
            let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
            made.memory = crate::ledger::allocate(d, &dev.mem_props, &vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(kind).push_next(&mut flags), crate::ledger::Owner::Untiler)?;
            d.bind_buffer_memory(made.scratch, made.memory, 0)?;
            made.at = dev.buffer_address(made.scratch);
            Ok(made)
        }
    }

    /// Records `pieces`, each of at most [`SCRATCH`] bytes: passes and image copies in turn, no more of them than the
    /// scratch memory asks for. The writes of the title's bytes must be visible to compute reads, the images in
    /// GENERAL and no longer in use; the caller's barrier comes after. Outside a render pass; binds a compute pipeline
    /// and push constants of its own. Pieces of one image are to follow each other.
    pub fn record(&self, cb: vk::CommandBuffer, pieces: &mut [Piece]) {
        use vk::{AccessFlags2 as A, PipelineStageFlags2 as S};
        let d = &self.dev.raw;
        let mut regions = Vec::new();
        let mut rest = pieces;
        while !rest.is_empty() {
            // The copies of the pass before, in this command buffer or an earlier one, have read the scratch memory.
            barrier(d, cb, S::ALL_TRANSFER, A::TRANSFER_WRITE, S::COMPUTE_SHADER, A::SHADER_READ | A::SHADER_WRITE);
            // SAFETY: a recording command buffer; the places name memory the caller answers for and our scratch.
            unsafe { d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.pipe) };
            let (mut used, mut n) = (0u64, 0);
            for piece in rest.iter_mut() {
                let bytes = piece.place.bytes();
                debug_assert!(bytes <= SCRATCH);
                if n > 0 && used + bytes > SCRATCH {
                    break;
                }
                piece.place.dst = self.at + used;
                piece.copy.buffer_offset = used;
                used = (used + bytes).next_multiple_of(256);
                n += 1;
                let [cells, rows, slices] = piece.place.size;
                // SAFETY: as above; `Place` is `PUSH` bytes of plain words and then its padding.
                unsafe {
                    let words = std::slice::from_raw_parts((&raw const piece.place).cast::<u8>(), PUSH);
                    d.cmd_push_constants(cb, self.layout, vk::ShaderStageFlags::COMPUTE, 0, words);
                    d.cmd_dispatch(cb, cells.div_ceil(GROUP), rows.div_ceil(GROUP), slices);
                }
            }
            barrier(d, cb, S::COMPUTE_SHADER, A::SHADER_WRITE, S::ALL_TRANSFER, A::TRANSFER_READ | A::TRANSFER_WRITE);
            let (now, later) = std::mem::take(&mut rest).split_at_mut(n);
            for of_image in now.chunk_by(|a, b| a.image == b.image) {
                regions.clear();
                regions.extend(of_image.iter().map(|p| p.copy));
                // SAFETY: a recording command buffer; the scratch holds the regions; the image is in GENERAL.
                unsafe { d.cmd_copy_buffer_to_image(cb, self.scratch, of_image[0].image, vk::ImageLayout::GENERAL, &regions) };
            }
            rest = later;
        }
    }
}

impl Drop for Untiler {
    fn drop(&mut self) {
        let d = &self.dev.raw;
        // SAFETY: the owner drops it once no command buffer that uses it runs; null handles are ignored.
        unsafe {
            d.destroy_pipeline(self.pipe, None);
            d.destroy_pipeline_layout(self.layout, None);
            d.destroy_buffer(self.scratch, None);
            crate::ledger::free(d, self.memory);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `untile.spv` was compiled from `untile.comp` as it is now.
    #[test]
    fn the_compiled_program_is_the_sources() {
        let src = include_str!("untile.comp").replace("\r\n", "\n");
        assert_eq!(crate::pipeline::fnv(&[src.as_bytes()]), SOURCE, "compile untile.comp again (its head says how), then set SOURCE");
        assert_eq!(SPIRV[..4], 0x0723_0203u32.to_le_bytes());
    }
}
