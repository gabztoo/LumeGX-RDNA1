//! FSR and XeSS on a Vulkan card through the title's own calls (`larp_gpu::dlss`): a still picture upscaled for some frames
//! by the library in `LARP_FSR_PATH`, or Intel's in `LARP_XESS_PATH`, its output compared with the picture, and the card's time for it. Then the same with one texel
//! of the picture that is no number: what the library makes of it is only said.

use std::ffi::c_void;
use std::sync::Mutex;

use ash::vk::{self, Handle};
use larp_gpu::{dlss, ffx, xess};
use larp_hle::lgx::upscale;
use lgx_gpu::rec::foreign::{self, Texture, Viewed};
use lgx_vk::HostBuffer;

const RENDER: [u32; 2] = [1536, 864];
const OUTPUT: [u32; 2] = [2560, 1440];
const FRAMES: u32 = 24;

/// What the "title textures" 1 to 7 are, and the command buffer of its "list".
static NAMED: Mutex<(u64, Vec<Viewed>)> = Mutex::new((0, Vec::new()));

fn record(_: usize, textures: &[usize; 7], call: &mut dyn FnMut(*mut c_void, &[ffx::Resource; 7])) -> Result<(), &'static str> {
    let named = NAMED.lock().unwrap();
    let mut all = [ffx::Resource::NONE; 7];
    for (i, &t) in textures.iter().enumerate().filter(|t| *t.1 != 0) {
        all[i] = upscale::resource(&named.1[t - 1].texture, i == 6).unwrap();
    }
    call(named.0 as *mut c_void, &all);
    Ok(())
}

/// The same for a library that takes views. (The colour goes to it as it is: what it makes of a broken texel is to be seen.)
fn record_viewed(_: usize, textures: &[usize; 4], _healed: bool, call: &mut dyn FnMut(*mut c_void, &xess::vulkan::Views)) -> Result<(), &'static str> {
    let named = NAMED.lock().unwrap();
    let all = textures.map(|t| named.1[t - 1]);
    let (d, cb) = (&lgx_gpu::host::vk().unwrap().dev.raw, vk::CommandBuffer::from_raw(named.0));
    let inputs = [all[0].texture, all[1].texture, all[2].texture];
    foreign::sampled(d, cb, &inputs, true);
    call(named.0 as *mut c_void, &all.map(|v| upscale::view(&v)));
    foreign::sampled(d, cb, &inputs, false);
    Ok(())
}

/// The picture at a place of it (0 to 1): soft colours with a hard-edged disc.
fn picture(u: f32, v: f32) -> [f32; 3] {
    let disc = (u - 0.5).hypot((v - 0.5) * 9.0 / 16.0) < 0.15;
    if disc { [0.9, 0.2, 0.1] } else { [0.1 + 0.6 * u, 0.1 + 0.6 * v, 0.3] }
}

fn put<T>(desc: &mut [u8], at: usize, v: T) {
    // SAFETY: a field inside the description.
    unsafe { desc.as_mut_ptr().add(at).cast::<T>().write_unaligned(v) };
}

#[test]
#[ignore = "needs a Vulkan library of FSR (LARP_FSR_PATH) and an AMD card"]
fn a_still_picture_is_upscaled() {
    still_picture(dlss::FSR);
}

#[test]
#[ignore = "needs Intel's libxess.dll (LARP_XESS_PATH) and a card"]
fn a_still_picture_is_upscaled_by_xess() {
    still_picture(dlss::XESS);
}

fn still_picture(upscaler: u32) {
    let host = lgx_gpu::host::vk().expect("a card");
    let (dev, d) = (&host.dev, &host.dev.raw);
    ffx::on_vulkan(ffx::Vulkan { device: foreign::device, record, later: foreign::later, upscaled: |_, _, _| () });
    let line = if upscaler == dlss::XESS {
        xess::vulkan::on(xess::vulkan::Layer { device: foreign::handles, record: record_viewed, later: foreign::later, alone: foreign::alone });
        xess::prepare()
    } else {
        upscale::prepare()
    };
    println!("{} on {}", line.expect("the library"), dev.caps.name);
    dlss::ask_upscaler(Some(upscaler));

    // SAFETY: plain Vulkan on the card's own device, one submission at a time, each waited for.
    unsafe {
        let props = dev.instance.get_physical_device_memory_properties(dev.pd);
        let image = |format, [width, height]: [u32; 2], usage| {
            let ci = vk::ImageCreateInfo::default().image_type(vk::ImageType::TYPE_2D).format(format).extent(vk::Extent3D { width, height, depth: 1 }).mip_levels(1).array_layers(1);
            let image = d.create_image(&ci.samples(vk::SampleCountFlags::TYPE_1).usage(usage | vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::TRANSFER_SRC), None).unwrap();
            let req = d.get_image_memory_requirements(image);
            let ty = (0..props.memory_type_count).find(|&i| req.memory_type_bits >> i & 1 != 0 && props.memory_types[i as usize].property_flags.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)).unwrap();
            let memory = d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(ty), None).unwrap();
            d.bind_image_memory(image, memory, 0).unwrap();
            let depth = format == vk::Format::D32_SFLOAT_S8_UINT;
            let aspect_mask = if depth { vk::ImageAspectFlags::DEPTH } else { vk::ImageAspectFlags::COLOR };
            let ci = vk::ImageViewCreateInfo::default().image(image).view_type(vk::ImageViewType::TYPE_2D).format(format);
            let view = d.create_image_view(&ci.subresource_range(vk::ImageSubresourceRange { aspect_mask, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 }), None).unwrap();
            (image, Viewed { view: view.as_raw(), texture: Texture { image: image.as_raw(), format: format.as_raw(), extent: [width, height], layers: 1, mips: 1, sides: 2, depth, stencil: depth } })
        };
        let hdr = vk::Format::R16G16B16A16_SFLOAT;
        let colour = image(hdr, RENDER, vk::ImageUsageFlags::COLOR_ATTACHMENT);
        let depth = image(vk::Format::D32_SFLOAT_S8_UINT, RENDER, vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT);
        let vectors = image(vk::Format::R16G16_SFLOAT, RENDER, vk::ImageUsageFlags::COLOR_ATTACHMENT);
        let output = image(hdr, OUTPUT, vk::ImageUsageFlags::STORAGE);

        let texels = |[w, h]: [u32; 2]| u64::from(w) * u64::from(h) * 8;
        let up = HostBuffer::new(dev, texels(RENDER), vk::BufferUsageFlags::TRANSFER_SRC, false).unwrap();
        let back = HostBuffer::new(dev, texels(OUTPUT), vk::BufferUsageFlags::TRANSFER_DST, false).unwrap();
        let pool = d.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(dev.gfx.family).flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER), None).unwrap();
        let cb = d.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(pool).command_buffer_count(1)).unwrap()[0];
        let fence = d.create_fence(&vk::FenceCreateInfo::default(), None).unwrap();
        let times = d.create_query_pool(&vk::QueryPoolCreateInfo::default().query_type(vk::QueryType::TIMESTAMP).query_count(2), None).unwrap();
        let tick = f64::from(dev.instance.get_physical_device_properties(dev.pd).limits.timestamp_period);
        *NAMED.lock().unwrap() = (cb.as_raw(), vec![colour.1, depth.1, vectors.1, output.1]);

        let mut right = true;
        for broken in [false, true] {
            // The title's context: HDR, inverted depth, exposure found by itself.
            let mut create = vec![0u8; 0x30];
            put(&mut create, 0, 0x1_0000u64);
            put(&mut create, 0x10, 0x29u32);
            put(&mut create, 0x14, [RENDER, OUTPUT]);
            let mut context = std::ptr::null_mut();
            let started = std::time::Instant::now();
            assert_eq!(dlss::create_context(&mut context, create.as_ptr(), std::ptr::null()), 0, "the context");
            println!("context made in {} ms; runs {:?}", started.elapsed().as_millis(), if upscaler == dlss::XESS { xess::version() } else { larp_gpu::fsr::version() });

            let all = |cb| {
                let (stage, access) = (vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE);
                lgx_vk::submit::barrier(d, cb, stage, access, stage, access);
            };
            let whole = |aspect_mask, [width, height]: [u32; 2]| vk::BufferImageCopy {
                image_subresource: vk::ImageSubresourceLayers { aspect_mask, mip_level: 0, base_array_layer: 0, layer_count: 1 },
                image_extent: vk::Extent3D { width, height, depth: 1 },
                ..Default::default()
            };
            let range = |aspect_mask| vk::ImageSubresourceRange { aspect_mask, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 };
            const GENERAL: vk::ImageLayout = vk::ImageLayout::GENERAL;
            let mut card_ms = Vec::new();
            for frame in 0..FRAMES {
                let (mut phases, mut jitter) = (0i32, [0f32; 2]);
                let mut ask = vec![0u8; 0x28];
                put(&mut ask, 0, 0x1_0004u64);
                put(&mut ask, 0x10, [RENDER[0], OUTPUT[0]]);
                put(&mut ask, 0x18, &raw mut phases);
                assert_eq!(dlss::query(&mut context, ask.as_mut_ptr()), 0);
                put(&mut ask, 0, 0x1_0005u64);
                put(&mut ask, 0x10, [frame as i32, phases]);
                put(&mut ask, 0x18, [&raw mut jitter[0], &raw mut jitter[1]]);
                assert_eq!(dlss::query(&mut context, ask.as_mut_ptr()), 0);
                assert!(phases > 0 && jitter.iter().all(|j| j.abs() <= 0.5), "{phases} {jitter:?}");
                for i in 0..(RENDER[0] * RENDER[1]) as usize {
                    let (x, y) = (i as u32 % RENDER[0], i as u32 / RENDER[0]);
                    let [r, g, b] = picture((x as f32 + 0.5 - jitter[0]) / RENDER[0] as f32, (y as f32 + 0.5 - jitter[1]) / RENDER[1] as f32);
                    up.ptr.cast::<[u16; 4]>().add(i).write([r, g, b, 1.0].map(half));
                }
                if broken {
                    up.ptr.cast::<[u16; 4]>().add((RENDER[0] * RENDER[1] / 2 + RENDER[0] / 4) as usize).write([0x7E00; 4]);
                }
                d.begin_command_buffer(cb, &vk::CommandBufferBeginInfo::default()).unwrap();
                d.cmd_reset_query_pool(cb, times, 0, 2);
                if frame == 0 {
                    let first = [(&colour, false), (&depth, true), (&vectors, false), (&output, false)].map(|(i, depth)| {
                        let aspect = if depth { vk::ImageAspectFlags::DEPTH | vk::ImageAspectFlags::STENCIL } else { vk::ImageAspectFlags::COLOR };
                        vk::ImageMemoryBarrier::default().image(i.0).new_layout(GENERAL).subresource_range(range(aspect)).dst_access_mask(vk::AccessFlags::MEMORY_WRITE)
                    });
                    d.cmd_pipeline_barrier(cb, vk::PipelineStageFlags::TOP_OF_PIPE, vk::PipelineStageFlags::ALL_COMMANDS, vk::DependencyFlags::empty(), &[], &[], &first);
                    d.cmd_clear_depth_stencil_image(cb, depth.0, GENERAL, &vk::ClearDepthStencilValue { depth: 0.1, stencil: 0 }, &[range(vk::ImageAspectFlags::DEPTH | vk::ImageAspectFlags::STENCIL)]);
                    for i in [&vectors, &output] {
                        d.cmd_clear_color_image(cb, i.0, GENERAL, &vk::ClearColorValue::default(), &[range(vk::ImageAspectFlags::COLOR)]);
                    }
                }
                d.cmd_copy_buffer_to_image(cb, up.buffer, colour.0, GENERAL, &[whole(vk::ImageAspectFlags::COLOR, RENDER)]);
                all(cb);
                d.cmd_write_timestamp(cb, vk::PipelineStageFlags::BOTTOM_OF_PIPE, times, 0);

                let mut dispatch = vec![0u8; 0x1B0];
                put(&mut dispatch, 0, 0x1_0001u64);
                put(&mut dispatch, 0x10, 1usize);
                for (at, name) in [(0x18, 1usize), (0x48, 2), (0x78, 3), (0x138, 4)] {
                    put(&mut dispatch, at, name);
                }
                put(&mut dispatch, 0x168, jitter);
                put(&mut dispatch, 0x170, [RENDER[0] as f32, RENDER[1] as f32]);
                put(&mut dispatch, 0x178, [RENDER, OUTPUT]);
                put(&mut dispatch, 0x190, [16.6f32, 1.0]);
                put(&mut dispatch, 0x198, u8::from(frame == 0));
                put(&mut dispatch, 0x19C, [f32::MAX, 0.1f32, 1.0, 1.0]);
                assert_eq!(dlss::dispatch(&mut context, dispatch.as_ptr()), 0, "frame {frame}");

                d.cmd_write_timestamp(cb, vk::PipelineStageFlags::BOTTOM_OF_PIPE, times, 1);
                all(cb);
                if frame == FRAMES - 1 {
                    d.cmd_copy_image_to_buffer(cb, output.0, GENERAL, back.buffer, &[whole(vk::ImageAspectFlags::COLOR, OUTPUT)]);
                    all(cb);
                }
                d.end_command_buffer(cb).unwrap();
                d.queue_submit(*dev.gfx.raw.lock().unwrap(), &[vk::SubmitInfo::default().command_buffers(&[cb])], fence).unwrap();
                d.wait_for_fences(&[fence], true, 5_000_000_000).expect("the card is done");
                d.reset_fences(&[fence]).unwrap();
                let mut at = [0u64; 2];
                d.get_query_pool_results(times, 0, &mut at, vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT).unwrap();
                card_ms.push((at[1] - at[0]) as f64 * tick / 1e6);
            }
            assert_eq!(dlss::destroy_context(&mut context, std::ptr::null()), 0);
            d.device_wait_idle().unwrap();

            let texel = |x: u32, y: u32| back.ptr.cast::<[u16; 4]>().add((y * OUTPUT[0] + x) as usize).read().map(float);
            let (mut off, mut n, mut worst, mut mean, mut no_number) = (0f64, 0u32, 0f32, 0f64, 0u32);
            for y in (8..OUTPUT[1] - 8).step_by(3) {
                for x in (8..OUTPUT[0] - 8).step_by(3) {
                    let (got, want) = (texel(x, y), picture((x as f32 + 0.5) / OUTPUT[0] as f32, (y as f32 + 0.5) / OUTPUT[1] as f32));
                    for c in 0..3 {
                        if !got[c].is_finite() {
                            no_number += 1;
                            continue;
                        }
                        mean += f64::from(got[c]);
                        off += f64::from((got[c] - want[c]).abs());
                        worst = worst.max((got[c] - want[c]).abs());
                    }
                    n += 3;
                }
            }
            card_ms.sort_by(f64::total_cmp);
            println!("{RENDER:?} to {OUTPUT:?}, a texel that is no number: {broken}: off by {:.4} on average, {worst:.3} at most; its mean {:.4}, {no_number} of {n} no numbers; card {:.2} ms (middle of {FRAMES} frames)", off / f64::from(n), mean / f64::from(n), card_ms[card_ms.len() / 2]);
            right &= broken || no_number == 0 && off / f64::from(n) < 0.02;
        }
        assert!(right, "another picture came out");
    }
}

/// A positive value below 65504 as a half, cut.
fn half(v: f32) -> u16 {
    if v < 6.2e-5 { 0 } else { ((v.to_bits() >> 13) - (112 << 10)) as u16 }
}

fn float(h: u16) -> f32 {
    let (sign, e, m) = (if h >> 15 == 0 { 1.0 } else { -1.0 }, i32::from(h >> 10 & 31), f32::from(h & 1023));
    sign * match e {
        0 => m * 2f32.powi(-24),
        31 => f32::INFINITY,
        _ => (1.0 + m / 1024.0) * 2f32.powi(e - 15),
    }
}

#[test]
fn halves_go_there_and_back() {
    for v in [0.0, 0.25, 1.0, 3.5, 1000.0] {
        assert_eq!(float(half(v)), v);
    }
}
