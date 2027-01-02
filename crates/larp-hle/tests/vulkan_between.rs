//! Frame generation on a Vulkan card: AMD's (`larp_gpu::fsrfg_vulkan`), from the folder in `LGX_FSR_FG`, and MVFG. A disc
//! crosses a still picture at an even pace, and in each picture made between the last two it has to stand where its moment says.

use ash::vk::{self, Handle};
use larp_gpu::ffx;
use larp_gpu::fsrfg_vulkan::{self, Told};
use larp_hle::lgx::upscale;
use lgx_gpu::obj::present::between::{Kind, Textures};
use lgx_gpu::rec::foreign::{self, Texture, Viewed};
use lgx_vk::HostBuffer;

const RENDER: [u32; 2] = [1536, 864];
const DISPLAY: [u32; 2] = [2560, 1440];
const FRAMES: u32 = 8;
/// Frames of one submission, and submissions, that are timed.
const BUSY: usize = 12;
/// How far the disc goes from frame to frame, and its radius, in the picture's pixels.
const STEP: f32 = 40.0;
const RADIUS: f32 = 120.0;

fn disc(frame: u32) -> [f32; 2] {
    [800.0 + STEP * frame as f32, 700.0]
}

fn in_disc(frame: u32, x: f32, y: f32) -> bool {
    let [cx, cy] = disc(frame);
    (x - cx).hypot(y - cy) < RADIUS
}

/// Writes the texels on several threads: frames 250 ms apart are a pause, over which MVFG makes nothing.
fn fill<T: Copy + Send + Sync>(to: &HostBuffer, [w, h]: [u32; 2], texel: impl Fn(u32, u32) -> T + Sync) {
    assert_eq!(size_of::<T>(), 4);
    // SAFETY: the buffer has room for 4 bytes a texel, and only this function has it meanwhile.
    let all = unsafe { std::slice::from_raw_parts_mut(to.ptr.cast::<T>(), (w * h) as usize) };
    let (rows, texel) = (h.div_ceil(8), &texel);
    std::thread::scope(|s| {
        for (part, texels) in all.chunks_mut((rows * w) as usize).enumerate() {
            s.spawn(move || texels.iter_mut().zip(0..).for_each(|(t, i)| *t = texel(i % w, part as u32 * rows + i / w)));
        }
    });
}

fn half(v: f32) -> u16 {
    if v.abs() < 6.2e-5 { 0 } else { (v.to_bits() >> 16 & 0x8000) as u16 | ((v.abs().to_bits() >> 13) - (112 << 10)) as u16 }
}

#[test]
#[ignore = "needs AMD's FidelityFX library for Vulkan (LGX_FSR_FG) and an AMD card"]
fn a_disc_stands_halfway_in_the_picture_between() {
    ffx::on_vulkan(ffx::Vulkan { device: foreign::device, record: |_, _, _| Err("no list"), later: foreign::later, upscaled: |_, _, _| () });
    println!("{} on {}", fsrfg_vulkan::prepare(&std::env::var("LGX_FSR_FG").expect("LGX_FSR_FG")).expect("the library"), lgx_gpu::host::vk().expect("a card").dev.caps.name);
    a_disc_crosses(Kind::Fsr, &[0.5], false);
}

#[test]
#[ignore = "needs a Vulkan card"]
fn mvfgs_discs_stand_at_their_moments() {
    for beside in [false, true] {
        a_disc_crosses(Kind::Mvfg, &[0.5], beside);
        a_disc_crosses(Kind::Mvfg, &[0.25, 0.5, 0.75], beside);
    }
}

/// `beside`: the pictures are made on the queue beside the title's, each frame's while the next is drawn.
fn a_disc_crosses(kind: Kind, moments: &[f32], beside: bool) {
    let host = lgx_gpu::host::vk().expect("a card");
    let (dev, d) = (&host.dev, &host.dev.raw);
    // SAFETY: plain Vulkan on the card's own device, one submission at a time, each waited for.
    unsafe {
        let props = dev.instance.get_physical_device_memory_properties(dev.pd);
        let image = |format, [width, height]: [u32; 2], usage| {
            let ci = vk::ImageCreateInfo::default().image_type(vk::ImageType::TYPE_2D).format(format).extent(vk::Extent3D { width, height, depth: 1 }).mip_levels(1).array_layers(1);
            let families: Vec<u32> = std::iter::once(dev.gfx.family).chain(dev.makes.as_ref().map(|q| q.family)).collect();
            let ci = if families.len() > 1 { ci.sharing_mode(vk::SharingMode::CONCURRENT).queue_family_indices(&families) } else { ci };
            let image = d.create_image(&ci.samples(vk::SampleCountFlags::TYPE_1).usage(usage | vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::TRANSFER_SRC), None).unwrap();
            let req = d.get_image_memory_requirements(image);
            let ty = (0..props.memory_type_count).find(|&i| req.memory_type_bits >> i & 1 != 0 && props.memory_types[i as usize].property_flags.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)).unwrap();
            d.bind_image_memory(image, d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(ty), None).unwrap(), 0).unwrap();
            let depth = format == vk::Format::D32_SFLOAT_S8_UINT;
            let aspect_mask = if depth { vk::ImageAspectFlags::DEPTH } else { vk::ImageAspectFlags::COLOR };
            let range = vk::ImageSubresourceRange { aspect_mask, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 };
            let view = d.create_image_view(&vk::ImageViewCreateInfo::default().image(image).view_type(vk::ImageViewType::TYPE_2D).format(format).subresource_range(range), None).unwrap();
            (image, Viewed { view: view.as_raw(), texture: Texture { image: image.as_raw(), format: format.as_raw(), extent: [width, height], layers: 1, mips: 1, sides: 2, depth, stencil: depth } })
        };
        let depth = image(vk::Format::D32_SFLOAT_S8_UINT, RENDER, vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT);
        let vectors = image(vk::Format::R16G16_SFLOAT, RENDER, vk::ImageUsageFlags::COLOR_ATTACHMENT);
        let shown = image(vk::Format::R8G8B8A8_UNORM, DISPLAY, vk::ImageUsageFlags::COLOR_ATTACHMENT);
        let outputs: Vec<_> = moments.iter().map(|_| image(vk::Format::R8G8B8A8_UNORM, DISPLAY, vk::ImageUsageFlags::STORAGE)).collect();
        let texels = |[w, h]: [u32; 2]| u64::from(w) * u64::from(h) * 4;
        let buffer = |size, usage| HostBuffer::new(dev, texels(size), usage, false).unwrap();
        let (to, from) = (vk::BufferUsageFlags::TRANSFER_SRC, vk::BufferUsageFlags::TRANSFER_DST);
        let (up_depth, up_vectors, up_shown) = (buffer(RENDER, to), buffer(RENDER, to), buffer(DISPLAY, to));
        let backs: Vec<_> = moments.iter().map(|_| buffer(DISPLAY, from)).collect();
        let pool = d.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(dev.gfx.family).flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER), None).unwrap();
        let cb = d.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(pool).command_buffer_count(1)).unwrap()[0];
        let fence = d.create_fence(&vk::FenceCreateInfo::default(), None).unwrap();
        let times = d.create_query_pool(&vk::QueryPoolCreateInfo::default().query_type(vk::QueryType::TIMESTAMP).query_count(2), None).unwrap();
        let tick = f64::from(dev.instance.get_physical_device_properties(dev.pd).limits.timestamp_period);

        let told = Told {
            render: RENDER,
            vectors_scale: [RENDER[0] as f32, RENDER[1] as f32],
            jitter: [0.0; 2],
            planes: [1000.0, 0.1],
            fov: 0.9,
            frame_ms: 25.0,
            reset: false,
            depth_inverted: true,
            vectors_jittered: false,
            vectors_at_output: false,
            axes: Some([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]]),
        };
        let started = std::time::Instant::now();
        let told: lgx_gpu::obj::present::between::Told = std::sync::Arc::new(told);
        let mut generator = upscale::make(kind, &shown.1.texture, &told).expect("the generator");
        println!("made in {} ms", started.elapsed().as_millis());
        let other = beside.then(|| {
            let queue = dev.makes.as_ref().expect("a queue beside the title's");
            let pool = d.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(queue.family).flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER), None).unwrap();
            let cb = d.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(pool).command_buffer_count(1)).unwrap()[0];
            lgx_vk::queues::own(pool, cb);
            (queue, cb, d.create_semaphore(&vk::SemaphoreCreateInfo::default(), None).unwrap())
        });
        assert!(!beside || generator.runs_beside());
        let textures = Textures { depth: depth.1, vectors: vectors.1, picture: shown.1, outputs: outputs.iter().map(|o| o.1).collect(), apart: false, bars: 0 };

        const GENERAL: vk::ImageLayout = vk::ImageLayout::GENERAL;
        let all = |cb| {
            let (stage, access) = (vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE);
            lgx_vk::submit::barrier(d, cb, stage, access, stage, access);
        };
        let whole = |aspect_mask, [width, height]: [u32; 2]| vk::BufferImageCopy {
            image_subresource: vk::ImageSubresourceLayers { aspect_mask, mip_level: 0, base_array_layer: 0, layer_count: 1 },
            image_extent: vk::Extent3D { width, height, depth: 1 },
            ..Default::default()
        };
        let (colour, deep) = (vk::ImageAspectFlags::COLOR, vk::ImageAspectFlags::DEPTH);
        let scale = DISPLAY[0] as f32 / RENDER[0] as f32;
        let mut card_ms = Vec::new();
        for frame in 0..FRAMES {
            // Nearer is greater; the vectors lead to where a place was, in parts of the picture.
            let on = |x: u32, y: u32| in_disc(frame, (x as f32 + 0.5) * scale, (y as f32 + 0.5) * scale);
            fill(&up_depth, RENDER, |x, y| if on(x, y) { 0.05f32 } else { 0.002 });
            fill(&up_vectors, RENDER, |x, y| [half(if on(x, y) { -STEP / DISPLAY[0] as f32 } else { 0.0 }), 0]);
            fill(&up_shown, DISPLAY, |x, y| {
                let tile = ((x / 32 + y / 32) % 2 * 40) as u8;
                if in_disc(frame, x as f32 + 0.5, y as f32 + 0.5) { [230, 20 + tile / 2, 20, 255] } else { [30, 60 + tile, 90 + tile, 255] }
            });
            d.begin_command_buffer(cb, &vk::CommandBufferBeginInfo::default()).unwrap();
            d.cmd_reset_query_pool(cb, times, 0, 2);
            if frame == 0 {
                let first: Vec<_> = [&depth, &vectors, &shown].into_iter().chain(&outputs).map(|i| {
                    let aspect_mask = if i.1.texture.depth { deep | vk::ImageAspectFlags::STENCIL } else { colour };
                    vk::ImageMemoryBarrier::default().image(i.0).new_layout(GENERAL).dst_access_mask(vk::AccessFlags::MEMORY_WRITE).subresource_range(vk::ImageSubresourceRange { aspect_mask, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 })
                }).collect();
                d.cmd_pipeline_barrier(cb, vk::PipelineStageFlags::TOP_OF_PIPE, vk::PipelineStageFlags::ALL_COMMANDS, vk::DependencyFlags::empty(), &[], &[], &first);
            }
            for (up, image, aspect, size) in [(&up_depth, &depth, deep, RENDER), (&up_vectors, &vectors, colour, RENDER), (&up_shown, &shown, colour, DISPLAY)] {
                d.cmd_copy_buffer_to_image(cb, up.buffer, image.0, GENERAL, &[whole(aspect, size)]);
            }
            all(cb);
            d.cmd_write_timestamp(cb, vk::PipelineStageFlags::BOTTOM_OF_PIPE, times, 0);
            if let Some((_, other, _)) = other {
                generator.keep(cb.as_raw() as *mut _, &textures, &told, moments, frame == 0).unwrap();
                d.begin_command_buffer(other, &vk::CommandBufferBeginInfo::default()).unwrap();
                generator.make(other.as_raw() as *mut _, &textures.outputs).unwrap_or_else(|e| panic!("frame {frame}: {e}"));
                all(other);
                for (output, back) in outputs.iter().zip(&backs) {
                    d.cmd_copy_image_to_buffer(other, output.0, GENERAL, back.buffer, &[whole(colour, DISPLAY)]);
                }
                all(other);
                d.end_command_buffer(other).unwrap();
            } else {
                generator.generate(cb.as_raw() as *mut _, &textures, &told, moments, frame == 0).unwrap_or_else(|e| panic!("frame {frame}: {e}"));
            }
            all(cb);
            d.cmd_write_timestamp(cb, vk::PipelineStageFlags::BOTTOM_OF_PIPE, times, 1);
            for (output, back) in outputs.iter().zip(&backs).filter(|_| !beside) {
                d.cmd_copy_image_to_buffer(cb, output.0, GENERAL, back.buffer, &[whole(colour, DISPLAY)]);
            }
            all(cb);
            d.end_command_buffer(cb).unwrap();
            if let Some((queue, other, kept)) = &other {
                let (kept, stages) = ([*kept], [vk::PipelineStageFlags::ALL_COMMANDS]);
                d.queue_submit(*dev.gfx.raw.lock().unwrap(), &[vk::SubmitInfo::default().command_buffers(&[cb]).signal_semaphores(&kept)], vk::Fence::null()).unwrap();
                d.queue_submit(*queue.raw.lock().unwrap(), &[vk::SubmitInfo::default().command_buffers(&[*other]).wait_semaphores(&kept).wait_dst_stage_mask(&stages)], fence).unwrap();
            } else {
                d.queue_submit(*dev.gfx.raw.lock().unwrap(), &[vk::SubmitInfo::default().command_buffers(&[cb])], fence).unwrap();
            }
            d.wait_for_fences(&[fence], true, 5_000_000_000).expect("the card is done");
            d.reset_fences(&[fence]).unwrap();
            let mut at = [0u64; 2];
            d.get_query_pool_results(times, 0, &mut at, vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT).unwrap();
            card_ms.push((at[1] - at[0]) as f64 * tick / 1e6);
        }
        d.device_wait_idle().unwrap();

        // The time with the card busy: between frames that far apart its clock drops. (Of the same frame again, whose vectors
        // are as they were: the work is the same. What came out above is already copied.)
        let mut busy_ms = Vec::new();
        for _ in 0..if beside { 0 } else { BUSY } {
            d.begin_command_buffer(cb, &vk::CommandBufferBeginInfo::default()).unwrap();
            d.cmd_reset_query_pool(cb, times, 0, 2);
            for i in 0..BUSY {
                all(cb);
                if i + 1 == BUSY {
                    d.cmd_write_timestamp(cb, vk::PipelineStageFlags::BOTTOM_OF_PIPE, times, 0);
                }
                generator.generate(cb.as_raw() as *mut _, &textures, &told, moments, false).unwrap();
            }
            all(cb);
            d.cmd_write_timestamp(cb, vk::PipelineStageFlags::BOTTOM_OF_PIPE, times, 1);
            d.end_command_buffer(cb).unwrap();
            d.queue_submit(*dev.gfx.raw.lock().unwrap(), &[vk::SubmitInfo::default().command_buffers(&[cb])], fence).unwrap();
            d.wait_for_fences(&[fence], true, 5_000_000_000).expect("the card is done");
            d.reset_fences(&[fence]).unwrap();
            let mut at = [0u64; 2];
            d.get_query_pool_results(times, 0, &mut at, vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT).unwrap();
            busy_ms.push((at[1] - at[0]) as f64 * tick / 1e6);
        }
        busy_ms.sort_by(f64::total_cmp);
        let busy = busy_ms.get(busy_ms.len() / 2).copied().unwrap_or(f64::NAN);
        println!("{} pictures to a frame, beside the title's work: {beside}; on the title's queue {busy:.2} ms busy, {:.2} ms with pauses", moments.len(), { card_ms.sort_by(f64::total_cmp); card_ms[card_ms.len() / 2] });

        for (&moment, back) in moments.iter().zip(&backs) {
            if let Some(to) = std::env::var_os("LGX_FSR_KEEP") {
                std::fs::write(std::path::Path::new(&to).join(format!("between-{moment}.rgba")), back.bytes()).unwrap();
            }
            let (mut sum, mut n, mut off, mut still) = ([0f64; 2], 0u32, 0f64, 0u32);
            for i in 0..DISPLAY[0] * DISPLAY[1] {
                let ([r, g, b, _], x, y) = (back.ptr.cast::<[u8; 4]>().add(i as usize).read(), i % DISPLAY[0], i / DISPLAY[0]);
                if r > 130 {
                    sum = [sum[0] + f64::from(x) + 0.5, sum[1] + f64::from(y) + 0.5];
                    n += 1;
                } else if (x as f32 - disc(FRAMES - 1)[0]).abs() > RADIUS * 3.0 {
                    let tile = (x / 32 + y / 32) % 2 * 40;
                    off += f64::from(r.abs_diff(30)) + f64::from(u32::from(g).abs_diff(60 + tile)) + f64::from(u32::from(b).abs_diff(90 + tile));
                    still += 3;
                }
            }
            let (at, want) = (sum.map(|s| s / f64::from(n.max(1))), disc(FRAMES - 1)[0] - STEP * (1.0 - moment));
            let area = f64::from(n) / (std::f64::consts::PI * f64::from(RADIUS * RADIUS));
            println!("the disc at {at:.1?}, at {moment} it is {want:.1}; {area:.3} of its area; the rest off by {:.2} of 255", off / f64::from(still.max(1)));
            assert!((at[0] - f64::from(want)).abs() < 4.0 && (at[1] - 700.0).abs() < 4.0, "the disc stands elsewhere");
            assert!((0.9..1.1).contains(&area) && off / f64::from(still.max(1)) < 3.0, "another picture came out");
        }
    }
}
