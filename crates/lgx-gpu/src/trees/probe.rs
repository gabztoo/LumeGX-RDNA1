//! The question every plan for the title's trees hangs on, asked of the card with one triangle and one instance: does
//! the driver build and walk a tree
//!
//! - (a) in memory of our own, at whatever address the driver gives;
//! - (b) in a buffer placed at an address of the title's (below 2^40);
//! - (c) with the top level in our memory and the bottom level it names at an address of the title's?
//!
//! The layer's own trees need (a) alone (`super`): (b) and (c) only tell whether trees could also stand where the
//! title puts them.
//!
//! **These tests can lose the card** (the screen goes black for seconds, every program on the card may end). They are
//! ignored, and are run by hand, one at a time, only with the user's word, with nothing else on the card:
//!
//! ```text
//! cargo test -p lgx-gpu --lib trees::probe::a_tree_in_our_memory -- --ignored --exact --nocapture
//! ```
//!
//! Each is a process and two submissions of its own (the build, then two rays), waited for [`LIMIT`] each; the walk in
//! `probe.comp` ends after 64 steps. If (a) fails there is no use in running the others.

use std::sync::Arc;

use ash::vk;
use lgx_vk::submit::{Cmd, Submitter, barrier};
use lgx_vk::{Device, HostBuffer};

/// `probe.comp`, compiled (an empty file until it is).
const SPIRV: &[u8] = include_bytes!("probe.spv");
/// The longest a submission is waited for: these run for microseconds.
const LIMIT: u64 = 2_000_000_000;
/// Where (b) and (c) put a buffer: in the title window, away from its start.
const TITLE_AT: u64 = crate::mem::WINDOW.start + (64 << 30);
/// Room for each tree and for the scratch memory; one triangle takes a few KiB.
const ROOM: u64 = 1 << 20;

/// Which memory a tree lies in.
#[derive(Clone, Copy, PartialEq)]
enum Where {
    Ours,
    Title,
}

/// A buffer on the card. Never freed: the process ends with the test, and after a timeout the card may still use it.
struct Room {
    buffer: vk::Buffer,
    addr: u64,
}

fn room(dev: &Device, usage: vk::BufferUsageFlags, at: Option<u64>) -> Room {
    let d = &dev.raw;
    let mut place = vk::BufferOpaqueCaptureAddressCreateInfo::default().opaque_capture_address(at.unwrap_or(0));
    let mut ci = vk::BufferCreateInfo::default().size(ROOM).usage(usage | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS);
    let mut how = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
    if at.is_some() {
        ci = ci.flags(vk::BufferCreateFlags::DEVICE_ADDRESS_CAPTURE_REPLAY).push_next(&mut place);
        how.flags |= vk::MemoryAllocateFlags::DEVICE_ADDRESS_CAPTURE_REPLAY;
    }
    // SAFETY: plain creation on a live device.
    unsafe {
        let buffer = d.create_buffer(&ci, None).expect("a buffer at the address asked");
        let req = d.get_buffer_memory_requirements(buffer);
        let kind = dev.mem_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL).expect("card memory");
        let memory = d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(kind).push_next(&mut how), None).unwrap();
        d.bind_buffer_memory(buffer, memory, 0).unwrap();
        let addr = dev.buffer_address(buffer);
        assert!(at.is_none_or(|a| a == addr), "asked for {at:x?}, given {addr:#x}");
        Room { buffer, addr }
    }
}

struct Probe {
    dev: Arc<Device>,
    fns: ash::khr::acceleration_structure::Device,
    submitter: Submitter,
}

impl Probe {
    fn run(&self, what: &str, record: impl FnOnce(vk::CommandBuffer)) {
        let Cmd { cb } = self.submitter.begin().unwrap();
        record(cb);
        let sent = self.submitter.submit(Cmd { cb }, &[], &[]).map(|v| self.submitter.timeline.wait(v, LIMIT));
        if !matches!(sent, Ok(true)) {
            eprintln!("{what}: {sent:?}; the driver says: {:?}", self.dev.fault_report());
            // (Not unwound: letting go of memory the card may still use could only make it worse.)
            std::process::exit(1);
        }
    }

    /// Records the build of one tree into `at`, from `geometry` (one primitive), and gives its address.
    fn build(&self, cb: vk::CommandBuffer, ty: vk::AccelerationStructureTypeKHR, geometry: vk::AccelerationStructureGeometryKHR, at: &Room, scratch: &Room) -> u64 {
        let geometries = [geometry];
        let mut info = vk::AccelerationStructureBuildGeometryInfoKHR::default()
            .ty(ty)
            .flags(vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_TRACE)
            .mode(vk::BuildAccelerationStructureModeKHR::BUILD)
            .geometries(&geometries);
        let mut sizes = vk::AccelerationStructureBuildSizesInfoKHR::default();
        // SAFETY: live handles; the descriptions live through the calls; one range for the one geometry.
        unsafe {
            self.fns.get_acceleration_structure_build_sizes(vk::AccelerationStructureBuildTypeKHR::DEVICE, &info, &[1], &mut sizes);
            assert!(sizes.acceleration_structure_size <= ROOM && sizes.build_scratch_size <= ROOM, "{} + {}", sizes.acceleration_structure_size, sizes.build_scratch_size);
            let ci = vk::AccelerationStructureCreateInfoKHR::default().buffer(at.buffer).size(sizes.acceleration_structure_size).ty(ty);
            let tree = self.fns.create_acceleration_structure(&ci, None).unwrap();
            info = info.dst_acceleration_structure(tree).scratch_data(vk::DeviceOrHostAddressKHR { device_address: scratch.addr });
            let range = [vk::AccelerationStructureBuildRangeInfoKHR::default().primitive_count(1)];
            self.fns.cmd_build_acceleration_structures(cb, &[info], &[&range]);
            self.fns.get_acceleration_structure_device_address(&vk::AccelerationStructureDeviceAddressInfoKHR::default().acceleration_structure(tree))
        }
    }

    /// The program run once over the top level at `tree`, its nine words to `answer`.
    fn walk(&self, cb: vk::CommandBuffer, tree: u64, answer: u64) {
        let d = &self.dev.raw;
        let code: Vec<u32> = SPIRV.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        let range = [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::COMPUTE).size(16)];
        let push: Vec<u8> = [tree, answer].iter().flat_map(|a| a.to_le_bytes()).collect();
        // SAFETY: plain creation on a live device, kept to the process's end; a recording command buffer.
        unsafe {
            let layout = d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().push_constant_ranges(&range), None).unwrap();
            let module = d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None).unwrap();
            let stage = vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::COMPUTE).module(module).name(c"main");
            let pipe = d.create_compute_pipelines(vk::PipelineCache::null(), &[vk::ComputePipelineCreateInfo::default().stage(stage).layout(layout)], None).unwrap()[0];
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, pipe);
            d.cmd_push_constants(cb, layout, vk::ShaderStageFlags::COMPUTE, 0, &push);
            d.cmd_dispatch(cb, 1, 1, 1);
        }
    }
}

/// Everything recorded before is done, and its writes are seen, before what is recorded after.
fn wait(dev: &Device, cb: vk::CommandBuffer) {
    use {vk::AccessFlags2 as A, vk::PipelineStageFlags2 as S};
    barrier(&dev.raw, cb, S::ALL_COMMANDS, A::MEMORY_WRITE, S::ALL_COMMANDS, A::MEMORY_READ | A::MEMORY_WRITE);
}

fn one_tree(bottom: Where, top: Where) {
    let Some(dev) = Device::shared() else {
        eprintln!("skipped: no Vulkan card");
        return;
    };
    if !dev.caps.ray_query {
        eprintln!("skipped: the card has no ray queries");
        return;
    }
    assert_eq!(SPIRV.get(..4), Some(&0x0723_0203u32.to_le_bytes()[..]), "compile probe.comp first (its head says how)");
    let probe = Probe {
        fns: ash::khr::acceleration_structure::Device::new(&dev.instance, &dev.raw),
        submitter: Submitter::new(&dev).unwrap(),
        dev: dev.clone(),
    };
    let at = |w: Where, k: u64| (w == Where::Title).then_some(TITLE_AT + k * (16 << 20));
    let storage = vk::BufferUsageFlags::ACCELERATION_STRUCTURE_STORAGE_KHR;
    let (low, high) = (room(&dev, storage, at(bottom, 0)), room(&dev, storage, at(top, 1)));
    // (A room lies on 64 KiB, past what any card asks of scratch memory.)
    let scratch = room(&dev, vk::BufferUsageFlags::STORAGE_BUFFER, None);
    let inputs = HostBuffer::new(&dev, 4096, vk::BufferUsageFlags::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR, false).unwrap();
    let answer = HostBuffer::new(&dev, 4096, vk::BufferUsageFlags::STORAGE_BUFFER, false).unwrap();
    println!("bottom at {:#x}, top at {:#x}", low.addr, high.addr);
    // SAFETY: mapped bytes of new buffers.
    unsafe {
        inputs.ptr.write_bytes(0, 4096);
        answer.ptr.write_bytes(0, 4096);
        inputs.ptr.cast::<[f32; 9]>().write([0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    }
    let triangles = vk::AccelerationStructureGeometryTrianglesDataKHR::default()
        .vertex_format(vk::Format::R32G32B32_SFLOAT)
        .vertex_data(vk::DeviceOrHostAddressConstKHR { device_address: inputs.addr })
        .vertex_stride(12)
        .max_vertex(2)
        .index_type(vk::IndexType::NONE_KHR);
    let bottom_geometry = vk::AccelerationStructureGeometryKHR::default()
        .geometry_type(vk::GeometryTypeKHR::TRIANGLES)
        .geometry(vk::AccelerationStructureGeometryDataKHR { triangles })
        .flags(vk::GeometryFlagsKHR::OPAQUE);
    let instances = vk::AccelerationStructureGeometryInstancesDataKHR::default().data(vk::DeviceOrHostAddressConstKHR { device_address: inputs.addr + 256 });
    let top_geometry = vk::AccelerationStructureGeometryKHR::default()
        .geometry_type(vk::GeometryTypeKHR::INSTANCES)
        .geometry(vk::AccelerationStructureGeometryDataKHR { instances });
    let mut tree = 0;
    probe.run("the builds", |cb| {
        let bottom = probe.build(cb, vk::AccelerationStructureTypeKHR::BOTTOM_LEVEL, bottom_geometry, &low, &scratch);
        // Identity, custom index 7, mask 0xFF.
        let one = 1f32.to_bits();
        let instance = [one, 0, 0, 0, 0, one, 0, 0, 0, 0, one, 0, 7 | 0xFF << 24, 0, bottom as u32, (bottom >> 32) as u32];
        // SAFETY: inside the mapped inputs; nothing is submitted yet.
        unsafe { inputs.ptr.add(256).cast::<[u32; 16]>().write(instance) };
        wait(&dev, cb);
        tree = probe.build(cb, vk::AccelerationStructureTypeKHR::TOP_LEVEL, top_geometry, &high, &scratch);
        wait(&dev, cb);
    });
    println!("built; the top's address is {tree:#x}");
    probe.run("the rays", |cb| {
        probe.walk(cb, tree, answer.addr);
        wait(&dev, cb);
    });
    // SAFETY: the card is past its writes.
    let w = unsafe { answer.ptr.cast::<[u32; 9]>().read_volatile() };
    println!("answer: {w:x?}");
    assert_eq!(w[8], 0x600D_600D, "the program ran to its end");
    assert!(w[3] < 64 && w[7] < 64, "a walk was cut off");
    assert_eq!((w[0], w[1], w[2]), (1, 1f32.to_bits(), 7), "the ray at the triangle hits it at 1, in instance 7");
    assert_eq!(w[4], 0, "the ray beside it hits nothing");
}

/// (a) Run this first: the layer's design rests on it and on nothing else asked here.
#[test]
#[ignore = "can lose the card; only by hand, with the user's word"]
fn a_tree_in_our_memory() {
    one_tree(Where::Ours, Where::Ours);
}

/// (c)
#[test]
#[ignore = "can lose the card; only by hand, with the user's word"]
fn a_top_in_our_memory_over_a_bottom_at_a_title_address() {
    one_tree(Where::Title, Where::Ours);
}

/// (b)
#[test]
#[ignore = "can lose the card; only by hand, with the user's word"]
fn a_tree_at_a_title_address() {
    one_tree(Where::Title, Where::Title);
}
