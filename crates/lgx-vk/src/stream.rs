//! The memory mesh programs write their vertices and primitives to on a card without mesh shaders, and the places of
//! dispatches in it. A mesh program runs there as a compute program, and a draw reads back what it wrote: one instance a
//! group. How many groups an indirect dispatch asks for only the card knows, so a small program (`stream.comp`) reads
//! the records of a batch, gives each its place behind the one before, and writes the dispatch and the draw of each
//! ([`RECORD`]). A dispatch the rest of the room does not hold runs nothing, and is counted ([`Stats`]).
//!
//! The stream has two halves that batches take in turn. A batch waits for the draws before it only when it takes the
//! half they may still read.

use std::sync::Arc;

use ash::vk;

use crate::queues::Shared;
use crate::submit::{barrier, barrier_on};
use crate::{Device, Error, Result};

/// `stream.comp`, compiled; and the FNV-1a of the source it was compiled from (the test holds them together).
const SPIRV: &[u8] = include_bytes!("stream.spv");
/// The same source with `LONG`.
const LONG: &[u8] = include_bytes!("stream-long.spv");
#[cfg(test)]
const SOURCE: u64 = 0x97c1_0c57_5a42_b55a;

/// Rows of a batch at most: the program's one group. And of one for the program made with `LONG`.
pub const ROWS: u32 = 128;
pub const LONG_ROWS: u32 = 512;
/// Bytes of a table's head, and of a row.
pub const HEAD: usize = 16;
pub const ROW: usize = size_of::<Row>();
/// Bytes of what is written for a row: the dispatch's three words, the draw's four ([`DRAW`]), its first group ([`FIRST`]).
pub const RECORD: u32 = 36;
pub const DRAW: u64 = 12;
pub const FIRST: u64 = 28;
/// Groups of one dispatch at most.
pub const MOST_GROUPS: u32 = 65535;
/// What sizes and places are counted in.
pub const UNIT: u32 = 16;

/// One dispatch of a batch.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    /// The address of its record: three words, the first its groups.
    pub src: u64,
    /// The address of the call's count, or 0; the dispatch runs if `index` is under it.
    pub count: u64,
    pub index: u32,
    /// Vertices of the draw of one group.
    pub vertices: u32,
    /// What one group writes, in [`UNIT`]s.
    pub units: u32,
    pub pad: u32,
}

/// What `stream.comp` writes for rows that ask for `asked` groups of `units` each: the groups that run and their first
/// one's number, for each row.
pub fn places(asked: &[(u32, u32)], room: u32) -> Vec<(u32, u32)> {
    let mut start = 0;
    asked.iter().map(|&(groups, units)| {
        let groups = if groups > MOST_GROUPS { 0 } else { groups };
        let want = if groups == 0 { 0 } else { ((groups + 1) * units).min(room + 1) };
        let first = (start + units - 1) / units;
        start += want;
        (if start > room { 0 } else { groups }, first)
    }).collect()
}

/// What the program counted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// Dispatches that ran, that asked for more than [`MOST_GROUPS`], and that found no room.
    pub run: u32,
    pub over: u32,
    pub left: u32,
    /// The most a batch took of its half, in [`UNIT`]s.
    pub most: u32,
}
pub const STATS: u64 = 16;
/// Kinds of batches: behind the counts the long program keeps a word for each, the most that [`ROWS`] rows in a row of one
/// asked for, in [`UNIT`]s. Only batches of [`ROWS`] and more count.
pub const KINDS: u32 = 64;
pub const LONG_STATS: u64 = STATS + 4 * KINDS as u64;

impl Stats {
    /// # Safety
    /// `at` is [`STATS`] mapped bytes, on 4 bytes.
    pub unsafe fn read(at: *const u8) -> Stats {
        // SAFETY: per the caller; volatile, as the card may be counting.
        let w: [u32; 4] = std::array::from_fn(|i| unsafe { at.cast::<u32>().add(i).read_volatile() });
        Stats { run: w[0], over: w[1], left: w[2], most: w[3] }
    }
}

const PUSH: usize = 32;

/// The stream and the program.
pub struct Stream {
    dev: Arc<Device>,
    layout: vk::PipelineLayout,
    pipe: vk::Pipeline,
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    at: u64,
    half: u64,
    rows: u32,
}

impl Stream {
    /// With two halves of `half` bytes, at most 256 MiB.
    pub fn new(dev: &Arc<Device>, half: u64) -> Result<Stream> {
        Self::with(dev, half, false)
    }

    /// The same; `long`: for batches of [`LONG_ROWS`], where the card takes groups of that many threads.
    pub fn with(dev: &Arc<Device>, half: u64, long: bool) -> Result<Stream> {
        let d = &dev.raw;
        // SAFETY: a live device's physical device.
        let limits = unsafe { dev.instance.get_physical_device_properties(dev.pd).limits };
        let long = long && limits.max_compute_work_group_invocations.min(limits.max_compute_work_group_size[0]) >= LONG_ROWS;
        let (spirv, rows) = if long { (LONG, LONG_ROWS) } else { (SPIRV, ROWS) };
        let code: Vec<u32> = spirv.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        let range = [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::COMPUTE).size(PUSH as u32)];
        let half = half.min(256 << 20) / 65536 * 65536;
        // SAFETY: plain creation on a live device. What was made before a failure goes with `made`.
        unsafe {
            let mut made = Stream {
                dev: dev.clone(),
                layout: vk::PipelineLayout::null(),
                pipe: vk::Pipeline::null(),
                buffer: vk::Buffer::null(),
                memory: vk::DeviceMemory::null(),
                at: 0,
                half,
                rows,
            };
            made.layout = d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().push_constant_ranges(&range), None)?;
            let module = d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None)?;
            let stage = vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::COMPUTE).module(module).name(c"main");
            let pipe = d.create_compute_pipelines(vk::PipelineCache::null(), &[vk::ComputePipelineCreateInfo::default().stage(stage).layout(made.layout)], None);
            d.destroy_shader_module(module, None);
            made.pipe = pipe.map_err(|(_, e)| e)?[0];
            let usage = vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS;
            made.buffer = d.create_buffer(&vk::BufferCreateInfo::default().size(2 * half).usage(usage).shared(), None)?;
            let req = d.get_buffer_memory_requirements(made.buffer);
            let kind = dev.mem_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL).ok_or(Error::NoMemoryType)?;
            let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
            made.memory = crate::ledger::allocate(d, &dev.mem_props, &vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(kind).push_next(&mut flags), crate::ledger::Owner::Other)?;
            d.bind_buffer_memory(made.buffer, made.memory, 0)?;
            made.at = dev.buffer_address(made.buffer);
            Ok(made)
        }
    }

    /// Rows of a batch at most.
    pub fn rows(&self) -> u32 {
        self.rows
    }

    /// The address of half `k`.
    pub fn half(&self, k: u32) -> u64 {
        self.at + u64::from(k & 1) * self.half
    }

    /// Both halves.
    pub fn buffer(&self) -> vk::Buffer {
        self.buffer
    }

    /// What one half holds, in [`UNIT`]s.
    pub fn room(&self) -> u32 {
        (self.half / u64::from(UNIT)) as u32
    }

    /// Records the program over the table at address `table`, whose records go to `out`, and the barrier that lets
    /// dispatches, draws and compute programs after it read them. What wrote the title's records must be visible to
    /// compute reads. Outside a render pass; binds a compute pipeline and push constants of its own.
    pub fn place(&self, cb: vk::CommandBuffer, table: u64, out: u64, stats: u64) {
        self.launch(cb, table, out, stats, 0);
        self.placed(cb, None, false);
    }

    /// The program of [`Self::place`] without the barrier behind it, for a batch of `kind` ([`KINDS`]).
    pub fn launch(&self, cb: vk::CommandBuffer, table: u64, out: u64, stats: u64, kind: u32) {
        let d = &self.dev.raw;
        let mut push = [0u8; PUSH];
        for (to, v) in push.chunks_exact_mut(8).zip([table, out, stats]) {
            to.copy_from_slice(&v.to_le_bytes());
        }
        push[24..28].copy_from_slice(&self.room().to_le_bytes());
        push[28..].copy_from_slice(&(kind % KINDS).to_le_bytes());
        // SAFETY: a recording command buffer; the caller answers for the addresses.
        unsafe {
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.pipe);
            d.cmd_push_constants(cb, self.layout, vk::ShaderStageFlags::COMPUTE, 0, &push);
            d.cmd_dispatch(cb, 1, 1, 1);
        }
    }

    /// The barrier behind [`Self::launch`]; for `out`, the buffer the records went to, alone if it is given. `reused`: it
    /// also puts the programs to come behind those that wrote and read the half they take.
    pub fn placed(&self, cb: vk::CommandBuffer, out: Option<vk::Buffer>, reused: bool) {
        use vk::{AccessFlags2 as A, PipelineStageFlags2 as S};
        let d = &self.dev.raw;
        let mut from = (S::COMPUTE_SHADER, A::SHADER_WRITE);
        let mut to = (S::DRAW_INDIRECT | S::COMPUTE_SHADER, A::INDIRECT_COMMAND_READ | A::SHADER_READ | A::SHADER_WRITE);
        if reused {
            from.0 |= S::VERTEX_SHADER;
            to.1 |= A::SHADER_WRITE;
        }
        match out {
            Some(out) => barrier_on(d, cb, &[out, self.buffer][..1 + usize::from(reused)], &[], from, to),
            None => barrier(d, cb, from.0, from.1, to.0, to.1),
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let d = &self.dev.raw;
        // SAFETY: the owner drops it once no command buffer that uses it runs; null handles are ignored.
        unsafe {
            d.destroy_pipeline(self.pipe, None);
            d.destroy_pipeline_layout(self.layout, None);
            d.destroy_buffer(self.buffer, None);
            crate::ledger::free(d, self.memory);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `stream.spv` was compiled from `stream.comp` as it is now.
    #[test]
    fn the_compiled_program_is_the_sources() {
        let src = include_str!("stream.comp").replace("\r\n", "\n");
        assert_eq!(crate::pipeline::fnv(&[src.as_bytes()]), SOURCE, "compile stream.comp again (its head says how), then set SOURCE");
        assert_eq!((ROW, HEAD), (32, 16));
    }

    /// The sums of the long program, as it makes them: by blocks of 32 rows, held at the room, in 32 bits.
    fn long_places(asked: &[(u32, u32)], room: u32) -> Vec<(u32, u32)> {
        let want: Vec<u32> = (0..LONG_ROWS as usize).map(|k| match asked.get(k) {
            Some(&(groups @ 1..=MOST_GROUPS, units)) => ((groups + 1) * units).min(room + 1),
            _ => 0,
        }).collect();
        let blocks: Vec<u32> = want.chunks(32).map(|b| b.iter().sum()).collect();
        asked.iter().enumerate().map(|(k, &(groups, units))| {
            let outer = blocks[..k / 32].iter().fold(0u32, |sum, b| (sum + b).min(room + 1));
            let start = outer + want[k / 32 * 32..k].iter().sum::<u32>();
            (if groups > MOST_GROUPS || start + want[k] > room { 0 } else { groups }, (start + units - 1) / units)
        }).collect()
    }

    /// The long program gives the same places, and no sum of it passes 32 bits (this would panic).
    #[test]
    fn the_long_sums_are_the_plain_ones() {
        let asked: Vec<(u32, u32)> = (0..LONG_ROWS).map(|k| (k * 7 % 13 * u32::from(k != 50) + 90_000 * u32::from(k == 50), 1 + k * 37 % 91)).collect();
        for room in [1 << 23, 100_000, 5_000] {
            // (A place is given to what does not run too, but nothing reads it.)
            let ran = |all: Vec<(u32, u32)>| all.into_iter().map(|(n, at)| if n == 0 { (0, 0) } else { (n, at) }).collect::<Vec<_>>();
            assert_eq!(ran(long_places(&asked, room)), ran(places(&asked, room)), "room {room}");
        }
        assert!(long_places(&[(65535, 9216); LONG_ROWS as usize], 1 << 24).iter().all(|p| p.0 == 0));
    }

    /// No two dispatches share a byte, none passes the end, and one too large leaves those before it alone.
    #[test]
    fn places_do_not_overlap() {
        let asked = [(3, 70), (0, 9), (1, 1), (100, 33), (70_000, 5), (9, 1024), (2, 300)];
        let room = 15_000;
        let mut end = 0;
        for (&(groups, units), (run, first)) in asked.iter().zip(places(&asked, room)) {
            assert_eq!(run, if groups > MOST_GROUPS { 0 } else { groups });
            if run != 0 {
                assert!(first * units >= end);
                end = (first + run) * units;
                assert!(end <= room);
            }
        }
        assert_eq!(places(&[(10, 100), (65535, 9216), (1, 1)], 1 << 23), [(10, 0), (0, 1), (0, 1100 + (1 << 23) + 1)]);
        // Every row at the most it can ask for: no sum passes 32 bits.
        assert!(places(&[(65535, 9216); ROWS as usize], 1 << 24).iter().all(|p| p.0 == 0));
    }

    /// The card gives the places [`places`] does, in dispatches and draws.
    #[test]
    fn the_card_places_as_the_model() {
        let Some(dev) = Device::shared() else { return println!("skipped: no Vulkan device") };
        for (long, rows) in [(false, 100u32), (true, 100), (true, 500)] {
            the_card_places(&dev, long, rows);
        }
    }

    fn the_card_places(dev: &Arc<Device>, long: bool, rows: u32) {
        let stream = Stream::with(dev, 1 << 20, long).unwrap();
        if stream.rows() < rows {
            return println!("skipped: no groups of {LONG_ROWS} threads");
        }
        const ALL: usize = 1 << 17;
        let usage = vk::BufferUsageFlags::STORAGE_BUFFER;
        let buf = crate::HostBuffer::new(dev, ALL as u64, usage, false).unwrap();
        let asked: Vec<(u32, u32)> = (0..rows).map(|k| (k * 7 % 13 * u32::from(k != 50) + 90_000 * u32::from(k == 50), 1 + k * 37 % 91)).collect();
        const SRC: usize = 0x5000;
        const OUT: usize = 0x8000;
        const SAID: usize = 0x10000;
        // SAFETY: inside the new buffer, before the card reads it.
        unsafe {
            buf.ptr.write_bytes(0, ALL);
            buf.ptr.cast::<u32>().write(asked.len() as u32);
            for (k, &(groups, units)) in asked.iter().enumerate() {
                buf.ptr.add(SRC + 12 * k).cast::<[u32; 3]>().write([groups, 7, 7]);
                let row = Row { src: buf.addr + (SRC + 12 * k) as u64, count: 0, index: k as u32, vertices: 3 * units, units, pad: 0 };
                buf.ptr.add(HEAD + ROW * k).cast::<Row>().write_unaligned(row);
            }
        }
        let submit = crate::submit::Submitter::new(dev).unwrap();
        let cmd = submit.begin().unwrap();
        stream.place(cmd.cb, buf.addr, buf.addr + OUT as u64, buf.addr + SAID as u64);
        barrier(&dev.raw, cmd.cb, vk::PipelineStageFlags2::COMPUTE_SHADER, vk::AccessFlags2::SHADER_WRITE, vk::PipelineStageFlags2::HOST, vk::AccessFlags2::HOST_READ);
        submit.submit_wait(cmd).unwrap();
        let model = if long { long_places(&asked, stream.room()) } else { places(&asked, stream.room()) };
        for (k, &(run, first)) in model.iter().enumerate() {
            // SAFETY: the card is done with it.
            let got = unsafe { buf.ptr.add(OUT + RECORD as usize * k).cast::<[u32; 9]>().read() };
            let one = u32::from(run != 0);
            assert_eq!(got, [run, one, one, 3 * asked[k].1 * one, run, 0, first, first, 0], "row {k}");
        }
        // SAFETY: as above.
        let said = unsafe { Stats::read(buf.ptr.add(SAID)) };
        let left = model.iter().zip(&asked).filter(|(m, a)| m.0 == 0 && (1..=MOST_GROUPS).contains(&a.0)).count();
        assert_eq!((said.over, said.left), (1, left as u32));
        // SAFETY: as above.
        let noted = unsafe { buf.ptr.add(SAID + STATS as usize).cast::<u32>().read() };
        let want = |r: &(u32, u32)| if r.0 == 0 || r.0 > MOST_GROUPS { 0 } else { (r.0 + 1) * r.1 };
        let most = asked.chunks(ROWS as usize).map(|c| c.iter().map(want).sum::<u32>()).max().unwrap_or(0);
        assert_eq!(noted, if long && rows >= ROWS { most } else { 0 });
    }
}
