use super::*;
use larp_formats::texture::{Desc, Swizzle};
use lgx_vk::HostBuffer;
use lgx_vk::submit::Submitter;

const MODES: [Swizzle; 7] =
    [Swizzle::LINEAR, Swizzle::SW_256B_S, Swizzle::SW_256B_D, Swizzle::SW_4KB_S, Swizzle::SW_4KB_D, Swizzle::SW_64KB_S, Swizzle::SW_64KB_D];

/// Layouts of every mode, element size and dimension, with sizes that end inside blocks and cells.
fn layouts() -> Vec<Layout> {
    let mut out = Vec::new();
    for swizzle in MODES {
        for element_bytes in [1, 2, 4, 8, 16] {
            for (dimension, [width, height, depth], mips) in [
                (Dimension::Tex2d, [61, 53, 1], 1),
                (Dimension::Tex2d, [300, 170, 3], 9),
                (Dimension::Tex2d, [7, 3, 2], 3),
                (Dimension::Tex3d, [37, 29, 21], 6),
                (Dimension::Tex3d, [9, 5, 40], 1),
            ] {
                for block in if element_bytes >= 8 && dimension == Dimension::Tex2d { &[1, 4][..] } else { &[1] } {
                    let desc = Desc { dimension, width: width * block, height: height * block, depth, mips, element_bytes, block: *block, samples: 1, swizzle };
                    out.extend(Layout::new(&desc));
                }
            }
        }
    }
    out
}

/// Every cell a dispatch reads is where the layout puts its elements, and they lie together.
#[test]
fn places_read_the_bytes_the_layout_names() {
    let (mut cells, all) = (0, layouts());
    assert!(all.len() > 150, "{}", all.len());
    for l in &all {
        let volume = l.desc.dimension == Dimension::Tex3d;
        for mip in 0..l.desc.mips {
            let m = l.mips[mip as usize];
            let p = place(l, 0x1000_0000, mip, 0).unwrap_or_else(|| panic!("{:?} mip {mip}", l.desc));
            let across = p.row / p.size[0] / l.desc.element_bytes;
            for z in 0..if volume { m.depth } else { l.slices } {
                for y in 0..m.height {
                    for x in 0..m.width {
                        let at = p.source(x / across, y, z) + u64::from(x % across * l.desc.element_bytes);
                        assert_eq!(at, 0x1000_0000 + l.offset(mip, x, y, z).unwrap(), "{:?} mip {mip} at {x},{y},{z}", l.desc);
                        cells += 1;
                    }
                }
            }
        }
    }
    assert!(cells > 1_000_000, "{cells}");
}

#[test]
fn modes_with_xor_stay_with_the_processor() {
    for swizzle in [Swizzle::SW_64KB_S_X, Swizzle::SW_64KB_R_X, Swizzle::SW_64KB_Z_X] {
        let l = Layout::new(&Desc { dimension: Dimension::Tex2d, width: 256, height: 256, depth: 1, mips: 1, element_bytes: 4, block: 1, samples: 1, swizzle }).unwrap();
        assert!(!reads(&l));
    }
}

#[test]
fn slices_of_a_mip_go_together() {
    assert_eq!(runs(vec![(0, 0), (1, 0), (0, 1), (1, 1), (0, 2), (1, 3)]), [(0, 0..3), (1, 0..2), (1, 3..4)]);
}

/// Pieces of a texture larger than the scratch memory: none above it, every row and slice once.
#[test]
fn large_mips_are_cut_to_the_scratch_memory() {
    for (width, height, depth, block, element_bytes, dimension) in
        [(8192, 4100, 1, 1, 8, Dimension::Tex2d), (4096, 4096, 5, 4, 16, Dimension::Tex2d), (2048, 1022, 40, 4, 8, Dimension::Tex2d), (512, 512, 64, 1, 4, Dimension::Tex3d)]
    {
        let l = Layout::new(&Desc { dimension, width, height, depth, mips: 1, element_bytes, block, samples: 1, swizzle: Swizzle::SW_64KB_S }).unwrap();
        let volume = dimension == Dimension::Tex3d;
        let extent = vk::Extent3D { width, height, depth: if volume { depth } else { 1 } };
        let slices = 0..if volume { 1 } else { depth };
        let got = pieces(&l, 0, vk::Image::null(), extent, vk::ImageAspectFlags::COLOR, &[(0, slices)]).unwrap();
        let mut seen = vec![0; (height.div_ceil(block) * depth) as usize];
        for p in &got {
            assert!(p.place.bytes() <= SCRATCH);
            let c = &p.copy;
            let (first, n) = if volume { (c.image_offset.z as u32, c.image_extent.depth) } else { (c.image_subresource.base_array_layer, c.image_subresource.layer_count) };
            assert_eq!([first, n], [p.place.from[2], p.place.size[2]]);
            assert!(c.image_offset.y as u32 + c.image_extent.height <= height);
            for z in first..first + n {
                for y in 0..p.place.size[1] {
                    seen[(z * height.div_ceil(block) + c.image_offset.y as u32 / block + y) as usize] += 1;
                }
            }
        }
        assert!(got.len() > 1 && seen.iter().all(|&n| n == 1));
    }
}

/// On the card, from RAM and from mapped card memory: each layout's bytes come out of the image as the processor
/// detiles them.
#[test]
fn the_card_untiles_as_the_processor_does() {
    let Some(host) = crate::host::vk() else { return eprintln!("skipped: no Vulkan card") };
    let d = &host.dev.raw;
    let (untiler, sub) = (Untiler::new(&host.dev).unwrap(), Submitter::new(&host.dev).unwrap());
    let format = |l: &Layout| match (l.desc.element_bytes, l.desc.block) {
        (1, _) => vk::Format::R8_UINT,
        (2, _) => vk::Format::R16_UINT,
        (4, _) => vk::Format::R32_UINT,
        (8, 1) => vk::Format::R32G32_UINT,
        (8, _) => vk::Format::BC1_RGBA_UNORM_BLOCK,
        (_, 1) => vk::Format::R32G32B32A32_UINT,
        _ => vk::Format::BC7_UNORM_BLOCK,
    };
    let mut done = 0;
    for (n, l) in layouts().iter().chain(&large()).enumerate() {
        let volume = l.desc.dimension == Dimension::Tex3d;
        let layers = if volume { 1 } else { l.desc.depth };
        let src = HostBuffer::new(&host.dev, l.size, vk::BufferUsageFlags::STORAGE_BUFFER, n % 2 == 1).unwrap();
        let tiled: Vec<u8> = (0..l.size).map(|i| (i.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56) as u8).collect();
        // SAFETY: the buffer holds `l.size` bytes; the card does not use it yet.
        unsafe { std::ptr::copy_nonoverlapping(tiled.as_ptr(), src.ptr, tiled.len()) };
        let extent = vk::Extent3D { width: l.desc.width, height: l.desc.height, depth: if volume { l.desc.depth } else { 1 } };
        // SAFETY: an image of this test, destroyed at its end.
        let (image, memory) = unsafe {
            let ci = vk::ImageCreateInfo::default()
                .image_type(if volume { vk::ImageType::TYPE_3D } else { vk::ImageType::TYPE_2D })
                .format(format(l))
                .extent(extent)
                .mip_levels(l.desc.mips)
                .array_layers(layers)
                .samples(vk::SampleCountFlags::TYPE_1)
                .usage(vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::TRANSFER_SRC);
            let image = d.create_image(&ci, None).unwrap();
            let req = d.get_image_memory_requirements(image);
            let kind = host.dev.mem_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL).unwrap();
            let memory = d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(kind), None).unwrap();
            d.bind_image_memory(image, memory, 0).unwrap();
            (image, memory)
        };
        // Where each subresource is read back to, and what the processor makes of it.
        let (mut back, mut total) = (Vec::new(), 0u64);
        for mip in 0..l.desc.mips {
            for slice in 0..layers {
                let m = l.mips[mip as usize];
                let pitch = (m.width * l.desc.element_bytes) as usize;
                let plane = pitch * m.height as usize;
                let mut want = vec![0; plane * m.depth as usize];
                l.detile(&tiled, mip, slice, &mut want, pitch, plane).unwrap();
                let copy = vk::BufferImageCopy::default()
                    .buffer_offset(total)
                    .image_subresource(vk::ImageSubresourceLayers { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: mip, base_array_layer: slice, layer_count: 1 })
                    .image_extent(vk::Extent3D { width: (extent.width >> mip).max(1), height: (extent.height >> mip).max(1), depth: (extent.depth >> mip).max(1) });
                total = (total + want.len() as u64).next_multiple_of(16);
                back.push((copy, want));
            }
        }
        let out = HostBuffer::new(&host.dev, total, vk::BufferUsageFlags::TRANSFER_DST, false).unwrap();
        let mips: Vec<_> = (0..l.desc.mips).map(|m| (m, 0..layers)).collect();
        let mut pieces = pieces(l, src.addr, image, extent, vk::ImageAspectFlags::COLOR, &mips).unwrap();
        let cmd = sub.begin().unwrap();
        lgx_vk::submit::new_images(d, cmd.cb, [(image, vk::ImageAspectFlags::COLOR)].into_iter());
        untiler.record(cmd.cb, &mut pieces);
        crate::tex::image::full_barrier(d, cmd.cb);
        let regions: Vec<_> = back.iter().map(|b| b.0).collect();
        // SAFETY: a recording command buffer; the buffer holds every region.
        unsafe { d.cmd_copy_image_to_buffer(cmd.cb, image, vk::ImageLayout::GENERAL, out.buffer, &regions) };
        crate::tex::image::full_barrier(d, cmd.cb);
        sub.submit_wait(cmd).unwrap();
        for (copy, want) in &back {
            let at = copy.buffer_offset as usize;
            assert!(out.bytes()[at..at + want.len()] == want[..], "{:?} mip {} slice {}", l.desc, copy.image_subresource.mip_level, copy.image_subresource.base_array_layer);
            done += 1;
        }
        // SAFETY: the card is done with them.
        unsafe {
            d.destroy_image(image, None);
            d.free_memory(memory, None);
        }
    }
    println!("{done} subresources the same");
    assert!(done > 1000, "{done}");
}

/// Textures that do not fit the scratch memory whole.
fn large() -> Vec<Layout> {
    [([4096, 2100, 1], 4, 1, Dimension::Tex2d), ([4096, 4096, 3], 16, 4, Dimension::Tex2d), ([256, 256, 80], 4, 1, Dimension::Tex3d)]
        .into_iter()
        .map(|([width, height, depth], element_bytes, block, dimension)| {
            Layout::new(&Desc { dimension, width, height, depth, mips: 3, element_bytes, block, samples: 1, swizzle: Swizzle::SW_64KB_S }).unwrap()
        })
        .collect()
}

/// What it costs: `cargo test --release -p lgx-gpu untile_times -- --ignored --nocapture` on an idle machine.
#[test]
#[ignore = "a measurement"]
fn untile_times() {
    let Some(host) = crate::host::vk() else { return };
    let d = &host.dev.raw;
    let (untiler, sub) = (Untiler::new(&host.dev).unwrap(), Submitter::new(&host.dev).unwrap());
    // SAFETY: plain creation and queries on a live device, for this test alone.
    unsafe {
        let pool = d.create_query_pool(&vk::QueryPoolCreateInfo::default().query_type(vk::QueryType::TIMESTAMP).query_count(2), None).unwrap();
        let period = f64::from(host.dev.instance.get_physical_device_properties(host.dev.pd).limits.timestamp_period);
        for (what, size, count) in [("2048 BC7", 2048u32, 8usize), ("256 BC7", 256, 256), ("64 BC7", 64, 512)] {
            let l = Layout::new(&Desc { dimension: Dimension::Tex2d, width: size, height: size, depth: 1, mips: size.ilog2() + 1, element_bytes: 16, block: 4, samples: 1, swizzle: Swizzle::SW_64KB_S }).unwrap();
            let ci = vk::ImageCreateInfo::default()
                .image_type(vk::ImageType::TYPE_2D)
                .format(vk::Format::BC7_UNORM_BLOCK)
                .extent(vk::Extent3D { width: size, height: size, depth: 1 })
                .mip_levels(l.desc.mips)
                .array_layers(count as u32)
                .samples(vk::SampleCountFlags::TYPE_1)
                .usage(vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::SAMPLED);
            let image = d.create_image(&ci, None).unwrap();
            let req = d.get_image_memory_requirements(image);
            let kind = host.dev.mem_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL).unwrap();
            let memory = d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(kind), None).unwrap();
            d.bind_image_memory(image, memory, 0).unwrap();
            for vram in [false, true] {
                let src = HostBuffer::new(&host.dev, l.size * count as u64, vk::BufferUsageFlags::STORAGE_BUFFER, vram).unwrap();
                std::ptr::write_bytes(src.ptr, 0x5A, src.len as usize);
                let mut times = Vec::new();
                for _ in 0..9 {
                    let mut all = Vec::new();
                    for i in 0..count {
                        let mips: Vec<_> = (0..l.desc.mips).map(|m| (m, 0..1)).collect();
                        let mut p = pieces(&l, src.addr + l.size * i as u64, image, vk::Extent3D { width: size, height: size, depth: 1 }, vk::ImageAspectFlags::COLOR, &mips).unwrap();
                        p.iter_mut().for_each(|p| p.copy.image_subresource.base_array_layer = i as u32);
                        all.extend(p);
                    }
                    let cmd = sub.begin().unwrap();
                    lgx_vk::submit::new_images(d, cmd.cb, [(image, vk::ImageAspectFlags::COLOR)].into_iter());
                    d.cmd_reset_query_pool(cmd.cb, pool, 0, 2);
                    crate::tex::image::full_barrier(d, cmd.cb);
                    d.cmd_write_timestamp2(cmd.cb, vk::PipelineStageFlags2::ALL_COMMANDS, pool, 0);
                    let start = std::time::Instant::now();
                    untiler.record(cmd.cb, &mut all);
                    let cpu = start.elapsed().as_secs_f64() * 1e3;
                    crate::tex::image::full_barrier(d, cmd.cb);
                    d.cmd_write_timestamp2(cmd.cb, vk::PipelineStageFlags2::ALL_COMMANDS, pool, 1);
                    sub.submit_wait(cmd).unwrap();
                    let mut t = [0u64; 2];
                    d.get_query_pool_results(pool, 0, &mut t, vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT).unwrap();
                    times.push(((t[1] - t[0]) as f64 * period / 1e6, cpu, all.len()));
                }
                times.sort_by(|a, b| a.0.total_cmp(&b.0));
                let (card, cpu, n) = times[4];
                let mib = (l.size * count as u64) as f64 / 1048576.0;
                println!("{count} x {what}, {mib:.1} MiB in {}: card {card:.3} ms ({:.1} GB/s), recorded in {cpu:.3} ms, {n} dispatches", if vram { "mapped VRAM" } else { "RAM" }, mib / 1024.0 * 1.0737 / (card / 1e3));
            }
            let tiled = vec![0x5Au8; l.size as usize];
            let mut rows = vec![0u8; l.size as usize];
            let start = std::time::Instant::now();
            for _ in 0..count {
                for mip in 0..l.desc.mips {
                    let m = l.mips[mip as usize];
                    l.detile(&tiled, mip, 0, &mut rows, m.width as usize * 16, (m.width * m.height) as usize * 16).unwrap();
                }
            }
            println!("    the processor, one thread, cached memory: {:.3} ms", start.elapsed().as_secs_f64() * 1e3);
            d.destroy_image(image, None);
            d.free_memory(memory, None);
        }
        d.destroy_query_pool(pool, None);
    }
}

/// Through the upload path: a texture in the title's heap goes up from its own bytes in the next prologue, again when
/// the title writes it again, and not once the title let it go.
#[test]
fn a_written_texture_goes_up_from_the_heap_in_the_next_prologue() {
    use crate::tex::image::{CardImage, Source, ViewKey, track, untrack, upload};
    use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};
    let Some(card) = crate::tex::on_card::Card::get() else { return };
    let title = crate::mem::title();
    let heap = title.reserve_heap(8 << 20, crate::mem::WINDOW.start, crate::mem::WINDOW.end - 1, 2 << 20).unwrap();
    let va = heap + (1 << 20);
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 100,
        Height: 60,
        DepthOrArraySize: 1,
        MipLevels: 5,
        Format: DXGI_FORMAT_R32_UINT,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    };
    let l = crate::tex::image::console_layout(&desc).unwrap().planes[0].layout.clone();
    assert!(!title.permanent(va, l.size), "nothing handed out yet");
    assert!(title.handed_out(va, l.size) && title.permanent(va, l.size));
    title.flush_remaps();
    let img = CardImage::new(&desc).unwrap();
    track(va, l.size, &img);
    let texel = |round: u32, mip: u32, i: u32| round << 24 | mip << 20 | i;
    let write = |round: u32| {
        // SAFETY: `l.size` bytes of the heap, handed out above.
        let tiled = unsafe { std::slice::from_raw_parts_mut(va as *mut u8, l.size as usize) };
        for mip in 0..5 {
            let m = l.mips[mip as usize];
            let rows: Vec<u8> = (0..m.width * m.height).flat_map(|i| texel(round, mip, i).to_le_bytes()).collect();
            l.tile(tiled, mip, 0, &rows, m.width as usize * 4, rows.len()).unwrap();
        }
    };
    let holds = |round: u32| {
        for mip in 0..5 {
            let m = l.mips[mip as usize];
            let view = img.view(ViewKey { format: vk::Format::R32_UINT, view_type: vk::ImageViewType::TYPE_2D, mip, mips: 1, layer: 0, layers: 1, depth_only: false, stencil: false }).unwrap();
            let got = card.texels(view, true, [m.width, m.height]);
            assert!(got.iter().enumerate().all(|(i, t)| t[0] == texel(round, mip, i as u32)), "round {round} mip {mip}: {:x?}", &got[..4]);
        }
    };
    let before = TEXTURES.load(Ordering::Relaxed);
    write(1);
    assert!(upload(&img, va, Source::Create, None));
    // Written after it was announced and before the prologue: the card reads what is there when it runs.
    write(2);
    assert!(upload(&img, va, Source::Unmap, None));
    holds(2);
    assert_eq!(TEXTURES.load(Ordering::Relaxed), before + 1, "announced twice, sent once");
    write(3);
    assert!(upload(&img, va, Source::Unmap, None));
    holds(3);
    // Let go between the write and the prologue: its address may be another's by then.
    write(4);
    assert!(upload(&img, va, Source::Unmap, None));
    untrack(va, &img);
    holds(3);
    assert_eq!(TEXTURES.load(Ordering::Relaxed), before + 2);
}
