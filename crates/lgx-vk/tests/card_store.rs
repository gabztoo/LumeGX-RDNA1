//! What card memory under title pages costs and gives, measured on the card. Run by hand, on an idle machine:
//! `cargo test --release -p lgx-vk --test card_store -- --ignored --nocapture --test-threads=1`.

use std::time::Instant;

use ash::vk;
use lgx_vk::card_store::{self, SLAB};
use lgx_vk::mem::PAGE;
use lgx_vk::pipeline::glslc;
use lgx_vk::submit::{Submitter, Timeline};
use lgx_vk::{Device, HostBuffer};

const SECOND: u64 = 1_000_000_000;

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// One call that binds `regions` pages of `buffer`, each to a page of `memory` that is not its neighbour's: microseconds
/// of the call, and until the card has made it.
fn bind(dev: &Device, queue: vk::Queue, line: &Timeline, buffer: vk::Buffer, memory: vk::DeviceMemory, regions: u64) -> (f64, f64) {
    let pages = SLAB / PAGE;
    let binds: Vec<_> = (0..regions).map(|k| vk::SparseMemoryBind::default().resource_offset(k * PAGE).size(PAGE).memory(memory).memory_offset(k * 511 % pages * PAGE)).collect();
    let info = [vk::SparseBufferMemoryBindInfo::default().buffer(buffer).binds(&binds)];
    let (values, sems) = ([line.reserve()], [line.sem]);
    let mut at = vk::TimelineSemaphoreSubmitInfo::default().signal_semaphore_values(&values);
    let info = vk::BindSparseInfo::default().buffer_binds(&info).signal_semaphores(&sems).push_next(&mut at);
    let start = Instant::now();
    // SAFETY: live objects; the caller holds the queue.
    unsafe { dev.raw.queue_bind_sparse(queue, &[info], vk::Fence::null()).unwrap() };
    let call = start.elapsed();
    assert!(line.wait(values[0], 10 * SECOND));
    (call.as_secs_f64() * 1e6, start.elapsed().as_secs_f64() * 1e6)
}

/// The cost of a bind by queue, by regions in the call, and with the graphics queue idle or at work.
#[test]
#[ignore = "a measurement: by hand, on an idle machine"]
fn what_a_bind_costs() {
    let Some(dev) = Device::shared() else { return };
    let d = &dev.raw;
    let slab = card_store::make_slab(&dev).unwrap();
    let flags = vk::BufferCreateFlags::SPARSE_BINDING | vk::BufferCreateFlags::SPARSE_RESIDENCY;
    let usage = vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST;
    // SAFETY: plain creations and queries on a live device.
    let (buffer, families, extensions) = unsafe {
        (
            d.create_buffer(&vk::BufferCreateInfo::default().flags(flags).size(SLAB).usage(usage), None).unwrap(),
            dev.instance.get_physical_device_queue_family_properties(dev.pd),
            dev.instance.enumerate_device_extension_properties(dev.pd).unwrap(),
        )
    };
    let placed = extensions.iter().any(|e| e.extension_name_as_c_str() == Ok(c"VK_EXT_map_memory_placed"));
    println!("VK_EXT_map_memory_placed: {placed}");
    let line = Timeline::new(&dev, 0).unwrap();
    let work = Submitter::new(&dev).unwrap();
    let mut queues = vec![("graphics", &dev.gfx)];
    if let Some(t) = &dev.transfer {
        if families[t.family as usize].queue_flags.contains(vk::QueueFlags::SPARSE_BINDING) {
            queues.push(("transfer", t));
        } else {
            println!("the transfer queue binds no pages");
        }
    }
    println!("queue     card  regions  call_us  made_us");
    for (name, queue) in queues {
        for busy in [false, true] {
            for regions in [1, 16, 64, 1024] {
                let (mut call, mut made) = (Vec::new(), Vec::new());
                for _ in 0..20 {
                    let running = busy.then(|| {
                        let cmd = work.begin().unwrap();
                        // SAFETY: a recording command buffer; the slab's own buffer.
                        (0..64).for_each(|v| unsafe { d.cmd_fill_buffer(cmd.cb, slab.buffer, 0, vk::WHOLE_SIZE, v) });
                        work.submit(cmd, &[], &[]).unwrap()
                    });
                    let one = bind(&dev, *queue.raw.lock().unwrap(), &line, buffer, slab.memory, regions);
                    call.push(one.0);
                    made.push(one.1);
                    if let Some(v) = running {
                        assert!(work.timeline.wait(v, 10 * SECOND));
                    }
                }
                println!("{name:9} {:5} {regions:7} {:8.1} {:8.1}", if busy { "busy" } else { "idle" }, median(call), median(made));
            }
        }
    }
    dev.wait_idle();
    // SAFETY: the card is idle.
    unsafe { d.destroy_buffer(buffer, None) };
    card_store::free_slab(&dev, slab);
}

const VERTICES: u32 = 3 << 20;
const VERTEX: u64 = 32;

/// Reads each vertex once by its address and puts every triangle outside the view: the pass is its vertex reads.
const PULL: &str = "#version 460
#extension GL_EXT_buffer_reference : require
struct V { vec4 at; vec4 more; };
layout(buffer_reference, std430, buffer_reference_align = 16) readonly buffer Vs { V v[]; };
layout(push_constant) uniform P { Vs vs; };
void main() { V v = vs.v[gl_VertexIndex]; gl_Position = vec4(v.at.xyz * v.more.x + 4.0, 1.0); }";

/// A buffer of card memory with a device address, left to the process.
fn card_buffer(dev: &Device, len: u64) -> (vk::Buffer, u64) {
    let d = &dev.raw;
    let usage = vk::BufferUsageFlags::TRANSFER_DST | vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS;
    // SAFETY: plain creations on a live device.
    unsafe {
        let buffer = d.create_buffer(&vk::BufferCreateInfo::default().size(len).usage(usage), None).unwrap();
        let need = d.get_buffer_memory_requirements(buffer);
        let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
        let ai = vk::MemoryAllocateInfo::default().allocation_size(need.size).memory_type_index(dev.caps.vram_type).push_next(&mut flags);
        let memory = d.allocate_memory(&ai, None).unwrap();
        d.bind_buffer_memory(buffer, memory, 0).unwrap();
        (buffer, dev.buffer_address(buffer))
    }
}

fn pull_pipeline(d: &ash::Device) -> (vk::Pipeline, vk::PipelineLayout) {
    let code = glslc(PULL, "vert").unwrap();
    let push = [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::VERTEX).size(8)];
    let input = vk::PipelineVertexInputStateCreateInfo::default();
    let assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(vk::PrimitiveTopology::TRIANGLE_LIST);
    let view = [vk::Viewport { x: 0.0, y: 0.0, width: 64.0, height: 64.0, min_depth: 0.0, max_depth: 1.0 }];
    let cut = [vk::Rect2D::default().extent(vk::Extent2D { width: 64, height: 64 })];
    let viewport = vk::PipelineViewportStateCreateInfo::default().viewports(&view).scissors(&cut);
    let raster = vk::PipelineRasterizationStateCreateInfo::default().line_width(1.0);
    let samples = vk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(vk::SampleCountFlags::TYPE_1);
    let mut no_targets = vk::PipelineRenderingCreateInfo::default();
    // SAFETY: plain creations on a live device, left to the process.
    unsafe {
        let layout = d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().push_constant_ranges(&push), None).unwrap();
        let module = d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None).unwrap();
        let stages = [vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::VERTEX).module(module).name(c"main")];
        let ci = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&input)
            .input_assembly_state(&assembly)
            .viewport_state(&viewport)
            .rasterization_state(&raster)
            .multisample_state(&samples)
            .layout(layout)
            .push_next(&mut no_targets);
        (d.create_graphics_pipelines(vk::PipelineCache::null(), &[ci], None).unwrap()[0], layout)
    }
}

/// The same pass over 96 MB of vertices in RAM and in card memory, by the card's clock.
#[test]
#[ignore = "a measurement: by hand, on an idle machine"]
fn a_vertex_pass_from_ram_and_from_card_memory() {
    let Some(dev) = Device::shared() else { return };
    let d = &dev.raw;
    let len = u64::from(VERTICES) * VERTEX;
    let mut ram = HostBuffer::new(&dev, len, vk::BufferUsageFlags::STORAGE_BUFFER, false).unwrap();
    // 0.5 in every word: every triangle is a point at 4.25, outside the view.
    ram.bytes_mut().chunks_exact_mut(4).for_each(|w| w.copy_from_slice(&0.5f32.to_le_bytes()));
    let (card, card_address) = card_buffer(&dev, len);
    let (pipeline, layout) = pull_pipeline(d);
    let sub = Submitter::new(&dev).unwrap();
    // SAFETY: plain creations and queries on a live device.
    let (times, tick) = unsafe {
        (
            d.create_query_pool(&vk::QueryPoolCreateInfo::default().query_type(vk::QueryType::TIMESTAMP).query_count(2), None).unwrap(),
            f64::from(dev.instance.get_physical_device_properties(dev.pd).limits.timestamp_period),
        )
    };
    let cmd = sub.begin().unwrap();
    // SAFETY: a recording command buffer; both buffers hold `len` bytes.
    unsafe { d.cmd_copy_buffer(cmd.cb, ram.buffer, card, &[vk::BufferCopy { src_offset: 0, dst_offset: 0, size: len }]) };
    sub.submit_wait(cmd).unwrap();
    let pass = |address: u64| -> f64 {
        let cmd = sub.begin().unwrap();
        let area = vk::Rect2D::default().extent(vk::Extent2D { width: 64, height: 64 });
        let mut got = [0u64; 2];
        // SAFETY: a recording command buffer, live objects, vertices inside the buffer at `address`.
        unsafe {
            d.cmd_reset_query_pool(cmd.cb, times, 0, 2);
            d.cmd_write_timestamp2(cmd.cb, vk::PipelineStageFlags2::ALL_COMMANDS, times, 0);
            d.cmd_begin_rendering(cmd.cb, &vk::RenderingInfo::default().render_area(area).layer_count(1));
            d.cmd_bind_pipeline(cmd.cb, vk::PipelineBindPoint::GRAPHICS, pipeline);
            d.cmd_push_constants(cmd.cb, layout, vk::ShaderStageFlags::VERTEX, 0, &address.to_le_bytes());
            d.cmd_draw(cmd.cb, VERTICES, 1, 0, 0);
            d.cmd_end_rendering(cmd.cb);
            d.cmd_write_timestamp2(cmd.cb, vk::PipelineStageFlags2::ALL_COMMANDS, times, 1);
            sub.submit_wait(cmd).unwrap();
            d.get_query_pool_results(times, 0, &mut got, vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT).unwrap();
        }
        (got[1] - got[0]) as f64 * tick / 1e6
    };
    let of = |address| median((0..15).map(|_| pass(address)).collect());
    let (from_ram, from_card) = (of(ram.addr), of(card_address));
    println!("{} MB of vertices: {from_ram:.2} ms from RAM, {from_card:.2} ms from card memory ({:.1} times)", len / 1_000_000, from_ram / from_card);
}
