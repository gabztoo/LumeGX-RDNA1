//! Indirect argument records capped on the card (`lgx_vk::records`): good records and garbage through the program,
//! its output against the limits and the CPU model, then the copies run as indirect dispatches. A garbage record never
//! reaches an indirect call as it is. Skips without a Vulkan device.

mod common;

use std::sync::Arc;

use ash::vk;
use lgx_vk::records::{BUDGET, Capper, HEAD, KINDS, Kind, Pass, RECORD, ROW, Row, STATS, Stats, WORDS, cap, head};
use lgx_vk::submit::{Submitter, barrier};
use lgx_vk::{Device, HostBuffer};

type Words = [u32; WORDS];
const ALL: u32 = u32::MAX;
const UNTOUCHED: u32 = 0xDEAD_BEEF;

/// Host memory for one run: the table at 0, then the title's records, counts, the copies, the budget, the counters.
struct Bench {
    dev: Arc<Device>,
    sub: Submitter,
    capper: Capper,
    mem: HostBuffer,
}

const RECORDS: u64 = 0x1_0000;
const COUNTS: u64 = 0x2_0000;
const OUT: u64 = 0x3_0000;
const SPENT: u64 = 0x4_0000;
const COUNTERS: u64 = 0x4_1000;
const LEN: u64 = 0x5_0000;

impl Bench {
    fn new() -> Option<Bench> {
        let dev = Device::shared()?;
        let usage = vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::INDIRECT_BUFFER;
        Some(Bench { sub: Submitter::new(&dev).unwrap(), capper: Capper::new(&dev).unwrap(), mem: HostBuffer::new(&dev, LEN, usage, false).unwrap(), dev })
    }

    fn word(&self, at: u64) -> *mut u32 {
        assert!(at < LEN && at.is_multiple_of(4));
        // SAFETY: inside the buffer.
        unsafe { self.mem.ptr.add(at as usize).cast() }
    }

    fn put(&self, at: u64, words: &[u32]) {
        for (i, &w) in words.iter().enumerate() {
            // SAFETY: mapped memory the card is not using.
            unsafe { self.word(at + 4 * i as u64).write_volatile(w) };
        }
    }

    fn get<const N: usize>(&self, at: u64) -> [u32; N] {
        // SAFETY: as above.
        std::array::from_fn(|i| unsafe { self.word(at + 4 * i as u64).read_volatile() })
    }

    /// Puts `items` (kind, record, its place in its call, the call's count) in the table and records the pass over
    /// them, the rows written only after it, as a list recorded call by call does.
    fn pass(&self, items: &[(Kind, Words, u32, Option<u32>)]) -> lgx_vk::submit::Cmd {
        let base = self.mem.addr;
        self.put(0, &head(0));
        self.put(COUNTERS, &[0; STATS as usize / 4]);
        for i in 0..items.len() as u64 + 8 {
            self.put(OUT + u64::from(RECORD) * i, &[UNTOUCHED; WORDS]);
        }
        let cmd = self.sub.begin().unwrap();
        self.capper.budget(cmd.cb, self.mem.buffer, SPENT, false);
        self.capper.record(cmd.cb, (self.mem.buffer, 0), &Pass { table: base, out: base + OUT, budget: base + SPENT, stats: base + COUNTERS });
        for (i, &(kind, words, index, count)) in items.iter().enumerate() {
            let (src, at) = (RECORDS + 32 * i as u64, COUNTS + 4 * i as u64);
            self.put(src, &words);
            self.put(at, &[count.unwrap_or(ALL)]);
            let row = Row { src: base + src, count: count.map_or(0, |_| base + at), index, kind: kind as u32 };
            // SAFETY: a row's place in the table, which ends well before the records.
            unsafe { self.mem.ptr.add(HEAD + ROW * i).cast::<Row>().write_unaligned(row) };
        }
        self.put(0, &head(items.len() as u32));
        cmd
    }

    /// Ends `cmd` with what the CPU needs to read the results, and runs it.
    fn run(&self, cmd: lgx_vk::submit::Cmd) {
        barrier(&self.dev.raw, cmd.cb, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_WRITE, vk::PipelineStageFlags2::HOST, vk::AccessFlags2::HOST_READ);
        self.sub.submit_wait(cmd).unwrap();
    }

    fn copy(&self, i: usize) -> Words {
        self.get(OUT + u64::from(RECORD) * i as u64)
    }

    fn stats(&self) -> [Stats; KINDS] {
        // SAFETY: the counters' part of the buffer.
        unsafe { Stats::read(self.mem.ptr.add(COUNTERS as usize)) }
    }
}

/// Records and what must come out of them, by hand.
const BY_HAND: [(Kind, Words, Words); 25] = [
    (Kind::Draw, [3, 1, 100, 7, 55], [3, 1, 100, 7, 0]),
    (Kind::Draw, [0; 5], [0; 5]),
    (Kind::Draw, [ALL; 5], [0; 5]),
    (Kind::Draw, [(1 << 23) - 1, 1, 0, 0, 0], [(1 << 23) - 1, 1, 0, 0, 0]),
    (Kind::Draw, [1 << 23, 1, 0, 0, 0], [0; 5]),
    (Kind::Draw, [3, ALL, 0, 0, 0], [0; 5]),
    (Kind::Draw, [0x3F80_0000, 0x3F80_0000, 0, 0, 0], [0; 5]),
    (Kind::Rects, [3, 256, 0, 0, 0], [6, 256, 0, 0, 0]),
    (Kind::Rects, [10, 1, 3, 0, 0], [18, 1, 3, 0, 0]),
    (Kind::Rects, [ALL, ALL, ALL, ALL, 0], [0; 5]),
    (Kind::DrawIndexed, [36, 2, 6, 0xFFFF_FFF0, 4], [36, 2, 6, 0xFFFF_FFF0, 4]),
    (Kind::DrawIndexed, [ALL; 5], [0; 5]),
    (Kind::DrawIndexed, [1 << 31, 1, 0, 0, 0], [0; 5]),
    (Kind::Dispatch, [1, 1, 1, 9, 9], [1, 1, 1, 0, 0]),
    (Kind::Dispatch, [240, 135, 1, 0, 0], [240, 135, 1, 0, 0]),
    (Kind::Dispatch, [0, 1, 1, 0, 0], [0; 5]),
    (Kind::Dispatch, [ALL, ALL, ALL, 0, 0], [0; 5]),
    (Kind::Dispatch, [1, 65_536, 1, 0, 0], [0; 5]),
    (Kind::Dispatch, [65_535, 65_535, 65_535, 0, 0], [0; 5]),
    (Kind::Dispatch, [0x3F80_0000, 1, 1, 0, 0], [0; 5]),
    (Kind::Mesh, [12, 0, 0, 0, 0], [12, 1, 1, 0, 0]),
    (Kind::Mesh, [12, ALL, ALL, 0, 0], [12, 1, 1, 0, 0]),
    (Kind::Mesh, [65_535, 1, 1, 0, 0], [65_535, 1, 1, 0, 0]),
    (Kind::Mesh, [65_536, 1, 1, 0, 0], [0; 5]),
    (Kind::Mesh, [ALL, ALL, ALL, 0, 0], [0; 5]),
];

/// Runs `items` in one pass and holds what came out against the model.
fn against_the_model(b: &Bench, items: &[(Kind, Words, u32, Option<u32>)]) {
    let cmd = b.pass(items);
    b.run(cmd);
    let mut want = [(0, 0); KINDS];
    let mut spent = 0;
    for (i, &(kind, words, ..)) in items.iter().enumerate() {
        let (_, cost, over) = cap(kind, words, b.capper.most_x);
        spent += cost;
        want[kind as usize].0 += u32::from(cost != 0);
        want[kind as usize].1 += u32::from(over);
        assert!(spent <= BUDGET, "the test's own records fit the budget (up to {i})");
    }
    for (i, &(kind, words, ..)) in items.iter().enumerate() {
        assert_eq!(b.copy(i), cap(kind, words, b.capper.most_x).0, "{kind:?} {words:x?}");
    }
    assert_eq!(b.get::<1>(SPENT), [spent]);
    assert_eq!(b.copy(items.len()), [UNTOUCHED; WORDS], "nothing written past the rows");
    for (k, s) in Kind::ALL.into_iter().zip(b.stats()) {
        assert_eq!((s.run, s.over, s.spent), (want[k as usize].0, want[k as usize].1, 0), "{k:?}");
        if s.over != 0 {
            assert!(s.last_at >= b.mem.addr + RECORDS && s.last_at < b.mem.addr + COUNTS, "{k:?}: a refused record's place");
            assert!(cap(k, s.last, b.capper.most_x).2, "{k:?}: and what it held");
        }
    }
    println!("{} records, {} over a limit, {spent} of {BUDGET} spent", items.len(), want.iter().map(|w| w.1).sum::<u32>());
}

#[test]
fn records_come_out_under_the_limits() {
    let Some(b) = Bench::new() else { return };
    println!("most groups in x: {}", b.capper.most_x);
    let items: Vec<_> = BY_HAND.iter().map(|&(k, w, _)| (k, w, 0, None)).collect();
    against_the_model(&b, &items);
    for (i, &(kind, words, want)) in BY_HAND.iter().enumerate() {
        assert_eq!(b.copy(i), want, "{kind:?} {words:x?}");
    }
    // The edges of every limit in every word.
    let edges = [0, 1, 2, 3, 65_535, 65_536, 115_200, 1 << 20, (1 << 20) + 1, (1 << 23) - 1, 1 << 23, 0x3F80_0000, ALL];
    for kind in Kind::ALL {
        let mut items = Vec::new();
        for (i, &a) in edges.iter().enumerate() {
            let other = [1, 0, ALL, 65_536][i % 4];
            items.push((kind, [a, 1, 1, i as u32, ALL], 0, None));
            items.push((kind, [1, a, other, ALL, 1], 0, None));
            items.push((kind, [2, 1, a, ALL, 1], 0, None));
        }
        against_the_model(&b, &items);
    }
}

#[test]
fn a_count_empties_the_records_past_it() {
    let Some(b) = Bench::new() else { return };
    let items: Vec<_> = [0, 2, 3, 4, ALL].into_iter().flat_map(|n| (0..4).map(move |i| (Kind::Draw, [3, 1, i, 0, 0], i, Some(n)))).collect();
    let cmd = b.pass(&items);
    b.run(cmd);
    for (i, &(_, words, index, count)) in items.iter().enumerate() {
        assert_eq!(b.copy(i), if index < count.unwrap() { words } else { [0; WORDS] }, "record {index} of {count:?}");
    }
}

/// Records each inside the limits, together past the budget: what runs fits it, and the rest is empty.
#[test]
fn many_large_records_stop_at_the_budget() {
    let Some(b) = Bench::new() else { return };
    let (large, small) = ([1 << 22, 16, 0, 0, 0], [1024, 1024, 1, 0, 0]);
    let items: Vec<_> = (0..300).map(|i| if i % 2 == 0 { (Kind::Draw, large, 0, None) } else { (Kind::Dispatch, small, 0, None) }).collect();
    let cmd = b.pass(&items);
    b.run(cmd);
    let ran: Vec<usize> = (0..items.len()).filter(|&i| b.copy(i) != [0; WORDS]).collect();
    let cost: u32 = ran.iter().map(|&i| cap(items[i].0, items[i].1, b.capper.most_x).1).sum();
    let s = b.stats();
    println!("ran {ran:?}, cost {cost} of {BUDGET}");
    assert_eq!(cost, BUDGET);
    assert_eq!(s.iter().map(|s| s.run + s.spent).sum::<u32>(), 300);
    assert!(ran.iter().all(|&i| b.copy(i) == items[i].1), "whole, or not at all");
}

/// Each thread adds 1 to the word its push constants name.
const COUNT: &str = r"#version 460
#extension GL_EXT_buffer_reference : require
#extension GL_EXT_buffer_reference_uvec2 : require
layout(local_size_x = 1) in;
layout(buffer_reference, std430, buffer_reference_align = 4) buffer Words { uint w[]; };
layout(push_constant) uniform P { Words sum; } p;
void main() { atomicAdd(p.sum.w[0], 1); }
";

/// The copies as indirect dispatches: a good record runs its groups, garbage runs none, and the card lives.
#[test]
fn garbage_dispatches_run_nothing() {
    let Some(b) = Bench::new() else { return };
    let Some(code) = common::spirv(COUNT) else { return println!("no glslc: skipped") };
    let d = &b.dev.raw;
    let items: Vec<_> = [[3, 5, 7, 0, 0], [ALL; 5], [0; 5], [0x3F80_0000, 0x3F80_0000, 1, 0, 0], [65_535, 65_535, 65_535, 0, 0], [115_200, 1, 1, 0, 0], [ALL, 0, 1, 0, 0]]
        .into_iter()
        .map(|w| (Kind::Dispatch, w, 0, None))
        .collect();
    let long = if b.capper.most_x >= 115_200 { 115_200 } else { 0 };
    let groups = [105, 0, 0, 0, 0, long, 0];
    // SAFETY: plain objects of this test, destroyed once the card is done; every record run is a capped copy.
    unsafe {
        let module = d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None).unwrap();
        let range = [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::COMPUTE).size(8)];
        let layout = d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().push_constant_ranges(&range), None).unwrap();
        let stage = vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::COMPUTE).module(module).name(c"main");
        let pipe = d.create_compute_pipelines(vk::PipelineCache::null(), &[vk::ComputePipelineCreateInfo::default().stage(stage).layout(layout)], None).unwrap()[0];
        // (the sums go where no count is used)
        let cmd = b.pass(&items);
        b.put(COUNTS + 0x100, &[0; 7]);
        d.cmd_bind_pipeline(cmd.cb, vk::PipelineBindPoint::COMPUTE, pipe);
        for i in 0..items.len() as u64 {
            d.cmd_push_constants(cmd.cb, layout, vk::ShaderStageFlags::COMPUTE, 0, &(b.mem.addr + COUNTS + 0x100 + 4 * i).to_le_bytes());
            d.cmd_dispatch_indirect(cmd.cb, b.mem.buffer, OUT + u64::from(RECORD) * i);
        }
        b.run(cmd);
        d.destroy_pipeline(pipe, None);
        d.destroy_pipeline_layout(layout, None);
        d.destroy_shader_module(module, None);
    }
    assert_eq!(b.get::<7>(COUNTS + 0x100), groups);
}
