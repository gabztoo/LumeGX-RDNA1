//! Capped copies of indirect argument records. The title's own compute writes most of its records, after the list is
//! recorded; one whose writer did not run holds whatever the memory held, and a draw of billions of vertices hangs the
//! card. So a compute program (`records.comp`) copies each record, under limits, to memory of ours, and the indirect
//! call reads the copy. A record over a limit runs nothing: it is a slot nobody filled, not a large piece of work.
//!
//! Limits, for one record:
//! - draws: under 2^23 vertices or indices, and at most 2^26 of them over all instances;
//! - dispatches: at most 65,535 groups in y and z, in x what the card takes, and 2^20 in all. (The title's own reach
//!   115,200 in x at 1440p, `larp-gpu/src/indirect.rs`; and 65,535 a side alone would let 2^48 groups through.)
//! - mesh dispatches: at most 65,535 groups in x, y and z written as 1 (the console runs x whatever they hold).
//!
//! And for all records that share a budget word: [`BUDGET`]. Rectangle lists (3 vertices a rectangle) come out as
//! lists of 6. A record that runs nothing comes out as zeros.
//!
//! The rows ([`Row`]) lie after a head ([`head`]) the CPU writes: how many rows there are, and the groups of the
//! dispatch that caps them. The card reads both when it runs, so rows can be added after the dispatch is recorded.

use std::sync::Arc;

use ash::vk;

use crate::submit::barrier;
use crate::{Device, Result};

/// `records.comp`, compiled; and the FNV-1a of the source it was compiled from (the test holds them together).
const SPIRV: &[u8] = include_bytes!("records.spv");
#[cfg(test)]
const SOURCE: u64 = 0x33c5_4bd6_99db_7a87;

/// Words and bytes of a capped record, whatever its kind: the next one's place.
pub const WORDS: usize = 5;
pub const RECORD: u32 = 4 * WORDS as u32;
/// Bytes of a table's head and of a row.
pub const HEAD: usize = 16;
pub const ROW: usize = size_of::<Row>();
/// Rows one group caps.
const GROUP: u32 = 64;

const MOST_VERTICES: u32 = 1 << 23;
const MOST_DRAWN: u32 = 1 << 26;
const MOST_SIDE: u32 = 65535;
const MOST_GROUPS: u32 = 1 << 20;
/// What the records sharing a budget word may cost together ([`cap`]): 2^27 vertices or threads, 256 a unit.
pub const BUDGET: u32 = 1 << 19;

/// Kinds, and the counters of each: [`Stats`].
pub const KINDS: usize = 5;
const STAT_WORDS: usize = 12;
/// Bytes of the counters' memory, zeroed by the caller once.
pub const STATS: u64 = (4 * KINDS * STAT_WORDS) as u64;

/// What a record asks for.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Draw = 0,
    /// A draw of a rectangle list.
    Rects = 1,
    DrawIndexed = 2,
    Dispatch = 3,
    Mesh = 4,
}

impl Kind {
    pub const ALL: [Kind; KINDS] = [Kind::Draw, Kind::Rects, Kind::DrawIndexed, Kind::Dispatch, Kind::Mesh];

    pub fn name(self) -> &'static str {
        ["draw", "rectangle draw", "indexed draw", "dispatch", "mesh dispatch"][self as usize]
    }

    /// Words of the title's record.
    pub fn words(self) -> usize {
        match self {
            Kind::Draw | Kind::Rects => 4,
            Kind::DrawIndexed => 5,
            Kind::Dispatch | Kind::Mesh => 3,
        }
    }
}

/// One record to cap. The row's place in the table is its copy's place in the output.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    /// The record's address.
    pub src: u64,
    /// The address of the call's count, or 0; the record runs if `index` is under it.
    pub count: u64,
    pub index: u32,
    pub kind: u32,
}

/// The head of a table of `rows` rows.
pub fn head(rows: u32) -> [u32; 4] {
    [rows.div_ceil(GROUP), 1, 1, rows]
}

/// What `records.comp` writes for a record of `kind` that holds `words`, where the card takes `most_x` groups in x;
/// what it costs the budget (0: it runs nothing), and whether it is over a limit.
pub fn cap(kind: Kind, words: [u32; WORDS], most_x: u32) -> ([u32; WORDS], u32, bool) {
    let mut w = [0; WORDS];
    w[..kind.words()].copy_from_slice(&words[..kind.words()]);
    let (cost, over) = match kind {
        Kind::Draw | Kind::Rects | Kind::DrawIndexed => {
            let over = w[0] >= MOST_VERTICES || (w[0] != 0 && w[1] > MOST_DRAWN / w[0]);
            if kind == Kind::Rects {
                w[0] = w[0] / 3 * 3;
            }
            let cost = if over { 0 } else { (w[0] * w[1]).div_ceil(256) };
            if kind == Kind::Rects {
                w[0] = w[0].wrapping_mul(2);
            }
            (cost, over)
        }
        Kind::Dispatch if w[..3].contains(&0) => (0, false),
        Kind::Dispatch => {
            let over = w[0] > most_x || w[1] > MOST_SIDE || w[2] > MOST_SIDE || w[1] * w[2] > MOST_GROUPS / w[0];
            (if over { 0 } else { (w[0] * w[1] * w[2]).div_ceil(4) }, over)
        }
        Kind::Mesh => {
            let over = w[0] > MOST_SIDE;
            (w[1], w[2]) = (1, 1);
            (if over { 0 } else { w[0].div_ceil(2) }, over)
        }
    };
    (if cost == 0 { [0; WORDS] } else { w }, cost, over)
}

/// The counters of one kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// Records that ran something, that were over a limit, and that came after the budget was spent.
    pub run: u32,
    pub over: u32,
    pub spent: u32,
    /// One of the last two: where the title's record is and what it held.
    pub last_at: u64,
    pub last: [u32; WORDS],
}

impl Stats {
    /// The counters of each kind (in the order of [`Kind::ALL`]) from the memory the card counts in.
    ///
    /// # Safety
    /// `at` is [`STATS`] mapped bytes, on 4 bytes.
    pub unsafe fn read(at: *const u8) -> [Stats; KINDS] {
        std::array::from_fn(|k| {
            // SAFETY: per the caller; volatile, as the card may be counting.
            let w: [u32; STAT_WORDS] = std::array::from_fn(|i| unsafe { at.cast::<u32>().add(k * STAT_WORDS + i).read_volatile() });
            Stats { run: w[0], over: w[1], spent: w[2], last_at: u64::from(w[3]) | u64::from(w[4]) << 32, last: std::array::from_fn(|i| w[5 + i]) }
        })
    }
}

/// Where one pass reads and writes: card addresses.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Pass {
    /// The head and rows, on 8 bytes.
    pub table: u64,
    /// [`RECORD`] bytes a row.
    pub out: u64,
    /// The word the records' costs are added to; the caller zeroes it ([`Capper::budget`]).
    pub budget: u64,
    /// [`STATS`] bytes.
    pub stats: u64,
}

const PUSH: usize = size_of::<Pass>() + 4;

/// The program on the card.
pub struct Capper {
    dev: Arc<Device>,
    layout: vk::PipelineLayout,
    pipe: vk::Pipeline,
    /// The most groups in x the card runs.
    pub most_x: u32,
}

impl Capper {
    pub fn new(dev: &Arc<Device>) -> Result<Capper> {
        let d = &dev.raw;
        let code: Vec<u32> = SPIRV.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        let range = [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::COMPUTE).size(PUSH as u32)];
        // SAFETY: plain creation on a live device; the module is only needed while the pipeline is made.
        unsafe {
            let most_x = dev.instance.get_physical_device_properties(dev.pd).limits.max_compute_work_group_count[0];
            let layout = d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().push_constant_ranges(&range), None)?;
            let module = match d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None) {
                Ok(m) => m,
                Err(e) => {
                    d.destroy_pipeline_layout(layout, None);
                    return Err(e.into());
                }
            };
            let stage = vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::COMPUTE).module(module).name(c"main");
            let made = d.create_compute_pipelines(vk::PipelineCache::null(), &[vk::ComputePipelineCreateInfo::default().stage(stage).layout(layout)], None);
            d.destroy_shader_module(module, None);
            match made {
                Ok(p) => Ok(Capper { dev: dev.clone(), layout, pipe: p[0], most_x }),
                Err((_, e)) => {
                    d.destroy_pipeline_layout(layout, None);
                    Err(e.into())
                }
            }
        }
    }

    /// Zeroes the budget word at `offset` of `buffer`, and makes all writes before it (earlier submissions' too)
    /// visible to the passes after it. Once a command buffer, before its first pass, outside a render pass.
    /// `alone`: the word alone is waited for. The writers of all else the passes read are behind barriers already.
    pub fn budget(&self, cb: vk::CommandBuffer, buffer: vk::Buffer, offset: u64, alone: bool) {
        let d = &self.dev.raw;
        // SAFETY: a recording command buffer; the caller's buffer holds the word.
        unsafe { d.cmd_fill_buffer(cb, buffer, offset, 4, 0) };
        if alone {
            let from = (vk::PipelineStageFlags2::ALL_TRANSFER, vk::AccessFlags2::TRANSFER_WRITE);
            let to = (vk::PipelineStageFlags2::COMPUTE_SHADER, vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::SHADER_WRITE);
            return crate::submit::barrier_on(d, cb, &[buffer], &[], from, to);
        }
        barrier(
            d,
            cb,
            vk::PipelineStageFlags2::ALL_COMMANDS,
            vk::AccessFlags2::MEMORY_WRITE,
            vk::PipelineStageFlags2::COMPUTE_SHADER,
            vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::SHADER_WRITE,
        );
    }

    /// Records the pass over the table at `offset` of `table` (address `pass.table`), and the barrier that lets
    /// indirect calls after it read the copies. The writes of the title's records must be visible to compute reads
    /// before it. Binds a compute pipeline and push constants of its own. Outside a render pass.
    pub fn record(&self, cb: vk::CommandBuffer, table: (vk::Buffer, u64), pass: &Pass) {
        self.launch(cb, pass, Some(table), 0, None);
    }

    /// Run enough groups for the table capacity. The shader checks the final row count
    /// before loading a row, even when recording ends with a partially filled table.
    pub fn record_direct(&self, cb: vk::CommandBuffer, capacity: u32, pass: &Pass) {
        self.launch(cb, pass, None, capacity, None);
    }

    /// As [`Self::record`], or [`Self::record_direct`] without a `table`. `out`: the buffer the copies go to, for a barrier
    /// that names it.
    pub fn launch(&self, cb: vk::CommandBuffer, pass: &Pass, table: Option<(vk::Buffer, u64)>, capacity: u32, out: Option<vk::Buffer>) {
        let d = &self.dev.raw;
        let mut push = [0u8; PUSH];
        for (to, v) in push.chunks_exact_mut(8).zip([pass.table, pass.out, pass.budget, pass.stats]) {
            to.copy_from_slice(&v.to_le_bytes());
        }
        push[PUSH - 4..].copy_from_slice(&self.most_x.to_le_bytes());
        // SAFETY: a recording command buffer; the head is a dispatch's three words at its start, in a buffer the caller
        // made with INDIRECT_BUFFER usage.
        unsafe {
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.pipe);
            d.cmd_push_constants(cb, self.layout, vk::ShaderStageFlags::COMPUTE, 0, &push);
            if let Some((table, offset)) = table {
                d.cmd_dispatch_indirect(cb, table, offset);
            } else {
                d.cmd_dispatch(cb, capacity.div_ceil(GROUP), 1, 1);
            }
        }
        let from = (vk::PipelineStageFlags2::COMPUTE_SHADER, vk::AccessFlags2::SHADER_WRITE);
        let to = (vk::PipelineStageFlags2::DRAW_INDIRECT, vk::AccessFlags2::INDIRECT_COMMAND_READ);
        match out {
            Some(out) => crate::submit::barrier_on(d, cb, &[out], &[], from, to),
            None => barrier(d, cb, from.0, from.1, to.0, to.1),
        }
    }
}

impl Drop for Capper {
    fn drop(&mut self) {
        // SAFETY: the owner drops it once no command buffer that uses it runs.
        unsafe {
            self.dev.raw.destroy_pipeline(self.pipe, None);
            self.dev.raw.destroy_pipeline_layout(self.layout, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `records.spv` was compiled from `records.comp` as it is now.
    #[test]
    fn the_compiled_program_is_the_sources() {
        let src = include_str!("records.comp").replace("\r\n", "\n");
        assert_eq!(crate::pipeline::fnv(&[src.as_bytes()]), SOURCE, "compile records.comp again (its head says how), then set SOURCE");
        assert_eq!(SPIRV[..4], 0x0723_0203u32.to_le_bytes());
        assert_eq!((ROW, PUSH), (24, 36));
    }

    const X: u32 = u32::MAX;
    const ALL: u32 = u32::MAX;

    #[test]
    fn draws() {
        let run = |kind, w| {
            let (out, cost, over) = cap(kind, w, X);
            assert!(cost <= BUDGET / 2);
            assert!(!over || out == [0; 5]);
            (out, over)
        };
        assert_eq!(run(Kind::Draw, [3, 1, 7, 9, 5]), ([3, 1, 7, 9, 0], false), "four words");
        assert_eq!(run(Kind::DrawIndexed, [36, 100, 5, ALL, 2]), ([36, 100, 5, ALL, 2], false), "a negative base vertex");
        assert_eq!(run(Kind::Draw, [(1 << 23) - 1, 8, 0, 0, 0]), ([(1 << 23) - 1, 8, 0, 0, 0], false));
        assert_eq!(run(Kind::Draw, [1 << 23, 1, 0, 0, 0]), ([0; 5], true));
        assert_eq!(run(Kind::Draw, [1 << 22, 16, 0, 0, 0]).1, false);
        assert_eq!(run(Kind::Draw, [1 << 22, 17, 0, 0, 0]).1, true);
        assert_eq!(run(Kind::Draw, [3, ALL, 0, 0, 0]).1, true, "instances");
        assert_eq!(run(Kind::DrawIndexed, [ALL; 5]).1, true);
        assert_eq!(run(Kind::Draw, [0, ALL, 3, 4, 0]), ([0; 5], false), "nothing asked");
        assert_eq!(run(Kind::Draw, [3, 0, 3, 4, 0]), ([0; 5], false));
        assert_eq!(run(Kind::Rects, [3, 2, 6, 1, 0]), ([6, 2, 6, 1, 0], false), "two triangles a rectangle");
        assert_eq!(run(Kind::Rects, [11, 1, 0, 0, 0]).0[0], 18, "whole rectangles");
        assert_eq!(run(Kind::Rects, [2, 1, 0, 0, 0]), ([0; 5], false));
        assert_eq!(run(Kind::Rects, [ALL; 5]).1, true);
    }

    #[test]
    fn dispatches() {
        let run = |x, y, z, most| {
            let (out, cost, over) = cap(Kind::Dispatch, [x, y, z, 77, 77], most);
            assert!(cost <= BUDGET / 2);
            assert_eq!(out, if over || x == 0 || y == 0 || z == 0 { [0; 5] } else { [x, y, z, 0, 0] });
            over
        };
        assert!(!run(1, 1, 1, X));
        assert!(!run(115_200, 1, 1, X), "the title's final gather at 1440p");
        assert!(run(115_200, 1, 1, 65_535), "a card that runs no more in x");
        assert!(!run(1 << 20, 1, 1, X) && run((1 << 20) + 1, 1, 1, X));
        assert!(!run(1, 65_535, 16, X) && run(1, 65_536, 1, X) && run(1, 1, 65_536, X));
        assert!(run(65_535, 65_535, 65_535, X), "each side in its limit, the product not");
        assert!(run(0x3F80_0000, 0x3F80_0000, 0x3F80_0000, X) && run(ALL, ALL, ALL, X));
        assert!(!run(ALL, 0, ALL, X) && !run(0, 0, 0, X), "empty as it is");
    }

    #[test]
    fn mesh_dispatches() {
        let run = |x, y, z| cap(Kind::Mesh, [x, y, z, 77, 77], X);
        assert_eq!(run(5, 0, 0), ([5, 1, 1, 0, 0], 3, false), "the console runs x whatever y and z hold");
        assert_eq!(run(5, ALL, 9).0, [5, 1, 1, 0, 0]);
        assert_eq!(run(65_535, 1, 1).0, [65_535, 1, 1, 0, 0]);
        assert_eq!(run(65_536, 1, 1), ([0; 5], 0, true));
        assert_eq!(run(ALL, ALL, ALL), ([0; 5], 0, true));
        assert_eq!(run(0, 1, 1), ([0; 5], 0, false));
    }

    #[test]
    fn a_head_counts_groups_of_rows() {
        assert_eq!(head(0), [0, 1, 1, 0]);
        assert_eq!(head(64), [1, 1, 1, 64]);
        assert_eq!(head(65), [2, 1, 1, 65]);
    }
}
