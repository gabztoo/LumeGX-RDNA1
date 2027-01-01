//! End to end on the card: the title's own programs from its containers, translated by lgx-isa into real carrier
//! frames, made into pipelines by lgx-vk, run over title memory. Skips without a Vulkan device or the pipeline cache.

use ash::vk;
use larp_shader::dxbc::{Container, FourCC};
use larp_shader::gfx10::{self, Fields, Operand};
use larp_shader::native::{HwStage, MeshIo, NativeProgram, StageIo, native_programs};
use lgx_vk::HostBuffer;
use lgx_vk::desc::{BufferKind, Descriptors, ImageDesc};
use lgx_vk::frame::Stage;
use lgx_vk::mem::{Placement, TitleMemory};
use lgx_vk::pipeline::{Blend, CarrierKey, GraphicsState, Interface, Pipelines, StageSet};
use lgx_vk::records::{self, Capper, Kind, Pass, Row};
use lgx_vk::submit::{Submitter, image_barrier, user_data};
use lgx_vk::Device;
use std::sync::Arc;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};

/// The program whose container's blake3 starts with `id` (16 hex), from the title's containers.
fn program(id: &str) -> Option<NativeProgram> {
    let path = std::path::Path::new(&std::env::var("LOCALAPPDATA").ok()?).join(r"larp\cache\pipelines\created-shaders.bin");
    let bytes = std::fs::read(path).ok()?;
    let mut rest = bytes.strip_prefix(b"VICPSHD1")?;
    while rest.len() >= 4 {
        let n = u32::from_le_bytes(rest[..4].try_into().unwrap()) as usize;
        let c = rest.get(4..4 + n)?;
        rest = &rest[4 + n..];
        if blake3::hash(c).to_hex().starts_with(id) {
            let cont = Container::parse(c).ok()?;
            return native_programs(cont.part(FourCC(*b"DXIL"))?.data).ok()?.into_iter().next();
        }
    }
    None
}

fn title_block(at: u64, len: u64) -> *mut u8 {
    let p = unsafe { VirtualAlloc(at as *const std::ffi::c_void, len as usize, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
    assert_eq!(p as u64, at, "title VA {at:#x} not free");
    p.cast()
}

/// ClearLuminanceFromHDRBinkCS (console 8d76311a): its table at user data 5 holds a card-native typed V# (as the view
/// call writes it); 3 elements, so the fourth store is dropped by the hardware.
#[test]
fn clear_luminance_translated_by_lgx_isa() {
    let Some(dev) = Device::shared() else { return };
    let Some(prog) = program("9d3ff491fc2f5d84") else { return println!("no pipeline cache: skipped") };
    let mem = TitleMemory::new(&dev).unwrap();
    let sub = Arc::new(Submitter::new(&dev).unwrap());
    let desc = Descriptors::new(&dev);
    let p = Pipelines::new(&dev, None, 0);
    let carrier = p.carrier(&CarrierKey { set: StageSet::Compute, iface: Interface { push_dwords: 15, ..Default::default() }, state: None }).unwrap();
    let t = lgx_isa::translate(&prog, carrier.frame(Stage::Compute).unwrap()).unwrap();
    println!("translated: {} bytes, {} user dwords", t.code.len(), t.uses.user_dwords);
    let pipe = p.make_pipeline(&carrier, &[(Stage::Compute, &t)]).unwrap();

    let base = 0x7200_0000u64;
    let _h = title_block(base, 4 << 20);
    mem.reserve(base, 4 << 20, Placement::Host).unwrap();
    mem.commit(base, 4 << 20).unwrap();
    let (table, out) = (base + 0x1000, base + 0x2000);
    let v = desc.texel(out, 48, vk::Format::R32G32B32A32_UINT, true);
    unsafe {
        std::ptr::copy_nonoverlapping(v.as_ptr(), table as *mut u8, v.len());
        for i in 0..20 {
            *(out as *mut u32).add(i) = 0xDEAD_BEEF;
        }
    }
    let mut ud = [0u32; 15];
    ud[5] = table as u32;
    let c = sub.begin().unwrap();
    unsafe { dev.raw.cmd_bind_pipeline(c.cb, pipe.bind_point, pipe.raw) };
    user_data(&dev.raw, c.cb, pipe.layout, pipe.push_stages, &ud);
    unsafe { dev.raw.cmd_dispatch(c.cb, 1, 1, 1) };
    sub.submit_wait(c).unwrap();
    let got: Vec<[u32; 4]> = (0..4).map(|e| std::array::from_fn(|k| unsafe { *(out as *const u32).add(e * 4 + k) })).collect();
    println!("{got:x?}");
    assert_eq!(got, vec![[0; 4], [0; 4], [!0; 4], [0xDEAD_BEEF; 4]]);
    p.destroy(pipe);
    mem.release(base).unwrap();
}

/// The UI pair VTexTG (19c6c5f9) + FTexTG (046f9948), both translated by lgx-isa. One root table at user data 8 (T# at
/// +0, constant V# at +0x20), the vertex-buffer V# table at user data 1, the sampler index at 9, the sampler heap at 11.
#[test]
fn ui_pair_translated_by_lgx_isa() {
    let Some(dev) = Device::shared() else { return };
    let (Some(vs), Some(ps)) = (program("2fa717a8f18d6064"), program("a45049dcdeafe7d9")) else { return println!("no pipeline cache: skipped") };
    const W: u32 = 64;
    let mem = TitleMemory::new(&dev).unwrap();
    let sub = Arc::new(Submitter::new(&dev).unwrap());
    let desc = Descriptors::new(&dev);
    let p = Pipelines::new(&dev, None, 0);
    let key = CarrierKey {
        set: StageSet::VsPs,
        iface: Interface { push_dwords: 12, attributes: 1, ..Default::default() },
        state: Some(GraphicsState::simple(vk::Format::R8G8B8A8_UNORM, Blend::OPAQUE)),
    };
    let carrier = p.carrier(&key).unwrap();
    let tv = lgx_isa::translate(&vs, carrier.frame(Stage::Vertex).unwrap()).unwrap();
    let tp = lgx_isa::translate(&ps, carrier.frame(Stage::Pixel).unwrap()).unwrap();
    println!("translated: VS {} bytes ({} user dwords), PS {} bytes ({} user dwords)", tv.code.len(), tv.uses.user_dwords, tp.code.len(), tp.uses.user_dwords);
    let pipe = p.make_pipeline(&carrier, &[(Stage::Vertex, &tv), (Stage::Pixel, &tp)]).unwrap();

    let base = 0x7300_0000u64;
    let _h = title_block(base, 4 << 20);
    mem.reserve(base, 4 << 20, Placement::Host).unwrap();
    mem.commit(base, 4 << 20).unwrap();
    let w32 = |a: u64, v: u32| unsafe { *(a as *mut u32) = v };
    let wf = |a: u64, v: f32| unsafe { *(a as *mut f32) = v };
    let put = |a: u64, b: &[u8]| unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), a as *mut u8, b.len()) };
    let (table, vbtab, sheap) = (base + 0x1000, base + 0x1100, base + 0x2100);
    let (consts, verts, tex) = (base + 0x1800, base + 0x1900, base + 0x1_0000);
    let c = [1.0 / 32.0, 0.0, 0.0, -1.0, 0.0, 1.0 / 32.0, 0.0, -1.0, 1.0 / 32.0, 0.0, 0.0, -0.5, 0.0, 1.0 / 32.0, 0.0, -0.5f32];
    for (i, v) in c.iter().enumerate() {
        wf(consts + 4 * i as u64, *v);
    }
    let quad = [(16.0, 16.0), (48.0, 16.0), (16.0, 48.0), (48.0, 16.0), (48.0, 48.0), (16.0, 48.0f32)];
    for (i, (x, y)) in quad.iter().enumerate() {
        wf(verts + 8 * i as u64, *x);
        wf(verts + 8 * i as u64 + 4, *y);
    }
    let texel = |x: u32, y: u32| (x * 4) | ((y * 4) << 8) | (if (x / 8 + y / 8).is_multiple_of(2) { 200 } else { 50 } << 16) | (255 << 24);
    for y in 0..64 {
        for x in 0..64 {
            w32(tex + (y * 256 + x * 4) as u64, texel(x, y));
        }
    }
    put(table, &desc.image(&ImageDesc::tex2d(vk::Format::R8G8B8A8_UNORM, 64, 64, 1, true), tex).unwrap());
    put(table + 0x20, &desc.buffer(consts, 64, BufferKind::Storage));
    put(vbtab, &desc.texel(verts, 6 * 8, vk::Format::R32G32_SFLOAT, false));
    let s = desc
        .sampler(&vk::SamplerCreateInfo::default().mag_filter(vk::Filter::NEAREST).min_filter(vk::Filter::NEAREST).address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE).address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE))
        .unwrap();
    let sidx = 3u32;
    put(sheap + 16 * sidx as u64, &s);
    let mut ud = [0u32; 12];
    ud[1] = vbtab as u32;
    ud[8] = table as u32;
    ud[9] = sidx;
    ud[11] = sheap as u32;

    let d = &dev.raw;
    let (rt, rmem, rview) = unsafe {
        let rt = d
            .create_image(
                &vk::ImageCreateInfo::default()
                    .image_type(vk::ImageType::TYPE_2D)
                    .format(vk::Format::R8G8B8A8_UNORM)
                    .extent(vk::Extent3D { width: W, height: W, depth: 1 })
                    .mip_levels(1)
                    .array_layers(1)
                    .samples(vk::SampleCountFlags::TYPE_1)
                    .usage(vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC),
                None,
            )
            .unwrap();
        let req = d.get_image_memory_requirements(rt);
        let m = d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(dev.caps.vram_type), None).unwrap();
        d.bind_image_memory(rt, m, 0).unwrap();
        let range = vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 };
        let v = d.create_image_view(&vk::ImageViewCreateInfo::default().image(rt).view_type(vk::ImageViewType::TYPE_2D).format(vk::Format::R8G8B8A8_UNORM).subresource_range(range), None).unwrap();
        (rt, m, v)
    };
    let rb = HostBuffer::new(&dev, (W * W * 4) as u64, vk::BufferUsageFlags::TRANSFER_DST, false).unwrap();
    let cmd = sub.begin().unwrap();
    let cb = cmd.cb;
    image_barrier(d, cb, rt, vk::ImageAspectFlags::COLOR, (vk::ImageLayout::UNDEFINED, vk::PipelineStageFlags2::TOP_OF_PIPE, vk::AccessFlags2::NONE), (vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL, vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT, vk::AccessFlags2::COLOR_ATTACHMENT_WRITE));
    let att = [vk::RenderingAttachmentInfo::default()
        .image_view(rview)
        .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
        .load_op(vk::AttachmentLoadOp::CLEAR)
        .store_op(vk::AttachmentStoreOp::STORE)
        .clear_value(vk::ClearValue { color: vk::ClearColorValue { float32: [10.0 / 255.0, 20.0 / 255.0, 30.0 / 255.0, 40.0 / 255.0] } })];
    let area = vk::Rect2D { offset: vk::Offset2D::default(), extent: vk::Extent2D { width: W, height: W } };
    unsafe {
        d.cmd_begin_rendering(cb, &vk::RenderingInfo::default().render_area(area).layer_count(1).color_attachments(&att));
        d.cmd_bind_pipeline(cb, pipe.bind_point, pipe.raw);
        d.cmd_set_viewport(cb, 0, &[vk::Viewport { x: 0.0, y: 0.0, width: W as f32, height: W as f32, min_depth: 0.0, max_depth: 1.0 }]);
        d.cmd_set_scissor(cb, 0, &[area]);
        d.cmd_set_primitive_topology(cb, vk::PrimitiveTopology::TRIANGLE_LIST);
        user_data(d, cb, pipe.layout, pipe.push_stages, &ud);
        d.cmd_draw(cb, 6, 1, 0, 0);
        d.cmd_end_rendering(cb);
    }
    image_barrier(d, cb, rt, vk::ImageAspectFlags::COLOR, (vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL, vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT, vk::AccessFlags2::COLOR_ATTACHMENT_WRITE), (vk::ImageLayout::TRANSFER_SRC_OPTIMAL, vk::PipelineStageFlags2::COPY, vk::AccessFlags2::TRANSFER_READ));
    let region = [vk::BufferImageCopy::default()
        .image_subresource(vk::ImageSubresourceLayers { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, base_array_layer: 0, layer_count: 1 })
        .image_extent(vk::Extent3D { width: W, height: W, depth: 1 })];
    unsafe { d.cmd_copy_image_to_buffer(cb, rt, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, rb.buffer, &region) };
    sub.submit_wait(cmd).unwrap();
    let px = |x: u32, y: u32| unsafe { *(rb.ptr as *const u32).add((y * W + x) as usize) };
    let clear = 10 | (20 << 8) | (30 << 16) | (40 << 24);
    let mut bad = 0;
    for y in 0..W {
        for x in 0..W {
            let inside = (16..48).contains(&x) && (16..48).contains(&y);
            let want = if inside { texel(2 * (x - 16) + 1, 2 * (y - 16) + 1) } else { clear };
            if px(x, y) != want {
                if bad < 6 {
                    println!("pixel ({x},{y}) = {:08x}, want {want:08x}", px(x, y));
                }
                bad += 1;
            }
        }
    }
    println!("pixels matching: {} of {}", W * W - bad, W * W);
    unsafe {
        d.destroy_image_view(rview, None);
        d.destroy_image(rt, None);
        d.free_memory(rmem, None);
    }
    p.destroy(pipe);
    mem.release(base).unwrap();
    assert_eq!(bad, 0);
}

/// The null guard: ClearLuminance with its table address (user data 5) at 0 reads the zero page (a zero V#), so the
/// card does not fault and every store is dropped; the device still works after.
#[test]
fn null_table_reads_the_zero_page() {
    let Some(dev) = Device::shared() else { return };
    let Some(prog) = program("9d3ff491fc2f5d84") else { return println!("no pipeline cache: skipped") };
    let mem = TitleMemory::new(&dev).unwrap();
    lgx_vk::desc::FormatTable::place_zero_page(&mem).unwrap();
    let sub = Arc::new(Submitter::new(&dev).unwrap());
    let p = Pipelines::new(&dev, None, 0);
    let carrier = p.carrier(&CarrierKey { set: StageSet::Compute, iface: Interface { push_dwords: 15, ..Default::default() }, state: None }).unwrap();
    let t = lgx_isa::translate(&prog, carrier.frame(Stage::Compute).unwrap()).unwrap();
    let pipe = p.make_pipeline(&carrier, &[(Stage::Compute, &t)]).unwrap();
    for _ in 0..2 {
        let c = sub.begin().unwrap();
        unsafe { dev.raw.cmd_bind_pipeline(c.cb, pipe.bind_point, pipe.raw) };
        user_data(&dev.raw, c.cb, pipe.layout, pipe.push_stages, &[0u32; 15]);
        unsafe { dev.raw.cmd_dispatch(c.cb, 1, 1, 1) };
        sub.submit_wait(c).unwrap();
    }
    let z = lgx_isa::frame::ZERO_PAGE_VA as *const u32;
    assert!((0..1024).all(|i| unsafe { *z.add(i) } == 0), "the zero page stays zero");
    p.destroy(pipe);
}

fn f16_to_f32(h: u16) -> f32 {
    let (s, e, m) = (u32::from(h >> 15), u32::from(h >> 10 & 31), u32::from(h & 0x3FF));
    let v = match e {
        0 => m as f32 * (2f32).powi(-24),
        31 => if m == 0 { f32::INFINITY } else { f32::NAN },
        _ => f32::from_bits((e + 112) << 23 | m << 13),
    };
    if s != 0 { -v } else { v }
}

/// The size of [`draw_blit`]'s target.
const W: u32 = 128;
const H: u32 = 48;

/// Pixel (px, py)'s corner in clip space.
fn ndc(px: u32, py: u32) -> (f32, f32) {
    (px as f32 / W as f32 * 2.0 - 1.0, py as f32 / H as f32 * 2.0 - 1.0)
}

/// The draw of [`draw_blit`]: vertices (or mesh groups) and the first vertex as the card takes them, or a title record,
/// capped on the card and drawn indirectly.
#[derive(Clone, Copy)]
enum Call {
    Direct(u32, u32),
    Record(Kind, [u32; 5]),
}

/// Draws `call` over `vertices` (position, colour) with the blit vertex program `vs`
/// and `ps` into a cleared W x H target, over title memory at `at`; its pixels.
fn draw_blit(dev: &Arc<Device>, (vs, rects): (&NativeProgram, bool), ps: &NativeProgram, at: u64, vertices: &[((f32, f32), [f32; 4])], call: Call) -> Vec<[f32; 4]> {
    let dev = dev.clone();
    let mem = TitleMemory::new(&dev).unwrap();
    let sub = Arc::new(Submitter::new(&dev).unwrap());
    let desc = Descriptors::new(&dev);
    let p = Pipelines::new(&dev, None, 0);
    let fmt = vk::Format::R16G16B16A16_SFLOAT;
    // A mesh program: `count` groups, no vertices.
    let mesh = vs.stage == HwStage::Ms;
    // A mesh stage has SGPRs for 26 (never push more than the layout holds: the driver's own values follow).
    let push = if mesh { 24 } else { 28 };
    let key = CarrierKey {
        set: if mesh { StageSet::MeshPs } else { StageSet::VsPs },
        iface: Interface { push_dwords: push as u8, attributes: 2, local_size: if mesh { [128, 128, 128] } else { Interface::default().local_size }, ..Default::default() },
        state: Some(GraphicsState::simple(fmt, Blend::OPAQUE)),
    };
    let carrier = p.carrier(&key).unwrap();
    let first_stage = if mesh { Stage::Mesh } else { Stage::Vertex };
    let tv = if mesh { lgx_isa::translate(vs, carrier.frame(Stage::Mesh).unwrap()) } else if rects { lgx_isa::translate_rect_list(vs, carrier.frame(Stage::Vertex).unwrap()) } else { lgx_isa::translate(vs, carrier.frame(Stage::Vertex).unwrap()) }.unwrap();
    let tp = lgx_isa::translate(ps, carrier.frame(Stage::Pixel).unwrap()).unwrap();
    println!("translated: VS {} bytes, {} VGPRs; PS {} bytes", tv.code.len(), tv.vgprs, tp.code.len());
    let pipe = p.make_pipeline(&carrier, &[(first_stage, &tv), (Stage::Pixel, &tp)]).unwrap();

    let base = at;
    let _h = title_block(base, 4 << 20);
    mem.reserve(base, 4 << 20, Placement::Host).unwrap();
    mem.commit(base, 4 << 20).unwrap();
    let wf = |a: u64, v: f32| unsafe { *(a as *mut f32) = v };
    let put = |a: u64, b: &[u8]| unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), a as *mut u8, b.len()) };
    let (table, vbtab, consts) = (base + 0x1000, base + 0x1100, base + 0x1800);
    let (pos, col, uv) = (base + 0x2000, base + 0x3000, base + 0x4000);
    for k in 0..4 {
        wf(consts + 0x20 + 4 * k, 1.0);
    }
    for (n, (at, c)) in vertices.iter().enumerate() {
        let n = n as u64;
        for (k, v) in [at.0, at.1, 0.5].into_iter().enumerate() {
            wf(pos + 12 * n + 4 * k as u64, v);
        }
        for (k, v) in c.iter().enumerate() {
            wf(col + 16 * n + 4 * k as u64, *v);
        }
        wf(uv + 8 * n, 0.0);
        wf(uv + 8 * n + 4, 0.0);
    }
    let n = vertices.len() as u64;
    put(table, &desc.buffer(consts, 0x40, BufferKind::Storage));
    put(vbtab, &desc.texel(pos, 12 * n, vk::Format::R32G32B32_SFLOAT, false));
    put(vbtab + 0x10, &desc.texel(col, 16 * n, vk::Format::R32G32B32A32_SFLOAT, false));
    put(vbtab + 0x20, &desc.texel(uv, 8 * n, vk::Format::R32G32_SFLOAT, false));
    let mut ud = [0u32; 28];
    ud[1] = vbtab as u32;
    ud[8] = table as u32;

    let d = &dev.raw;
    let (rt, rmem, rview) = unsafe {
        let rt = d
            .create_image(
                &vk::ImageCreateInfo::default()
                    .image_type(vk::ImageType::TYPE_2D)
                    .format(fmt)
                    .extent(vk::Extent3D { width: W, height: H, depth: 1 })
                    .mip_levels(1)
                    .array_layers(1)
                    .samples(vk::SampleCountFlags::TYPE_1)
                    .usage(vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC),
                None,
            )
            .unwrap();
        let req = d.get_image_memory_requirements(rt);
        let m = d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(dev.caps.vram_type), None).unwrap();
        d.bind_image_memory(rt, m, 0).unwrap();
        let range = vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 };
        let v = d.create_image_view(&vk::ImageViewCreateInfo::default().image(rt).view_type(vk::ImageViewType::TYPE_2D).format(fmt).subresource_range(range), None).unwrap();
        (rt, m, v)
    };
    let rb = HostBuffer::new(&dev, u64::from(W * H * 8), vk::BufferUsageFlags::TRANSFER_DST, false).unwrap();
    let cmd = sub.begin().unwrap();
    let cb = cmd.cb;
    // The record, its row, and the copy the draw reads.
    let args = HostBuffer::new(&dev, 0x1000, vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::INDIRECT_BUFFER, false).unwrap();
    let capper = Capper::new(&dev).unwrap();
    if let Call::Record(kind, words) = call {
        let row = Row { src: args.addr + 0x100, count: 0, index: 0, kind: kind as u32 };
        // SAFETY: a page of mapped memory, each part apart; the card is idle.
        unsafe {
            args.ptr.write_bytes(0, 0x1000);
            args.ptr.cast::<[u32; 4]>().write(records::head(1));
            args.ptr.add(records::HEAD).cast::<Row>().write(row);
            args.ptr.add(0x100).cast::<[u32; 5]>().write(words);
        }
        capper.budget(cb, args.buffer, 0x300, false);
        capper.record(cb, (args.buffer, 0), &Pass { table: args.addr, out: args.addr + 0x200, budget: args.addr + 0x300, stats: args.addr + 0x400 });
    }
    image_barrier(d, cb, rt, vk::ImageAspectFlags::COLOR, (vk::ImageLayout::UNDEFINED, vk::PipelineStageFlags2::TOP_OF_PIPE, vk::AccessFlags2::NONE), (vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL, vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT, vk::AccessFlags2::COLOR_ATTACHMENT_WRITE));
    let att = [vk::RenderingAttachmentInfo::default()
        .image_view(rview)
        .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
        .load_op(vk::AttachmentLoadOp::CLEAR)
        .store_op(vk::AttachmentStoreOp::STORE)
        .clear_value(vk::ClearValue { color: vk::ClearColorValue { float32: [0.0; 4] } })];
    let area = vk::Rect2D { offset: vk::Offset2D::default(), extent: vk::Extent2D { width: W, height: H } };
    unsafe {
        d.cmd_begin_rendering(cb, &vk::RenderingInfo::default().render_area(area).layer_count(1).color_attachments(&att));
        d.cmd_bind_pipeline(cb, pipe.bind_point, pipe.raw);
        d.cmd_set_viewport(cb, 0, &[vk::Viewport { x: 0.0, y: 0.0, width: W as f32, height: H as f32, min_depth: 0.0, max_depth: 1.0 }]);
        d.cmd_set_scissor(cb, 0, &[area]);
        user_data(d, cb, pipe.layout, pipe.push_stages, &ud[..push]);
        if !mesh {
            d.cmd_set_primitive_topology(cb, vk::PrimitiveTopology::TRIANGLE_LIST);
        }
        match (call, mesh) {
            (Call::Direct(count, _), true) => dev.mesh.as_ref().unwrap().cmd_draw_mesh_tasks(cb, count, 1, 1),
            (Call::Direct(count, first), false) => d.cmd_draw(cb, count, 1, first, 0),
            (Call::Record(..), true) => dev.mesh.as_ref().unwrap().cmd_draw_mesh_tasks_indirect(cb, args.buffer, 0x200, 1, records::RECORD),
            (Call::Record(..), false) => d.cmd_draw_indirect(cb, args.buffer, 0x200, 1, records::RECORD),
        }
        d.cmd_end_rendering(cb);
    }
    image_barrier(d, cb, rt, vk::ImageAspectFlags::COLOR, (vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL, vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT, vk::AccessFlags2::COLOR_ATTACHMENT_WRITE), (vk::ImageLayout::TRANSFER_SRC_OPTIMAL, vk::PipelineStageFlags2::COPY, vk::AccessFlags2::TRANSFER_READ));
    let region = [vk::BufferImageCopy::default()
        .image_subresource(vk::ImageSubresourceLayers { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, base_array_layer: 0, layer_count: 1 })
        .image_extent(vk::Extent3D { width: W, height: H, depth: 1 })];
    unsafe { d.cmd_copy_image_to_buffer(cb, rt, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, rb.buffer, &region) };
    sub.submit_wait(cmd).unwrap();
    // SAFETY: the read-back buffer holds W x H pixels of four halves.
    let px = |i: u32| -> [f32; 4] { std::array::from_fn(|c| f16_to_f32(unsafe { *(rb.ptr as *const u16).add(i as usize * 4 + c) })) };
    let out = (0..W * H).map(px).collect();
    unsafe {
        d.destroy_image_view(rview, None);
        d.destroy_image(rt, None);
        d.free_memory(rmem, None);
    }
    p.destroy(pipe);
    mem.release(base).unwrap();
    out
}

/// A console rectangle list through the title's blit pair VS_Blit (58d92608: position, colour and uv from its vertex
/// table) + PS_BlitColour (edc1cad8: colour x a constant at +0x20 of the buffer its table at user data 8 holds),
/// translated by lgx-isa in the rectangle form. Three rectangles, one per corner vertex (0, 1, 2), from first vertex
/// 3: every pixel of each rectangle is drawn and none outside, and the colour (red and green affine in x and y, so
/// the fourth corner's must be a + b - corner for the second triangle to match) is the affine value at each pixel.
#[test]
fn rect_list_blit_translated_by_lgx_isa() {
    let Some(dev) = Device::shared() else { return };
    let (Some(vs), Some(ps)) = (program("58d926085fca4999"), program("edc1cad8ffb79bc9")) else { return println!("no pipeline cache: skipped") };
    // Rectangle r covers pixels x in [x0, x0 + 32), y in [8, 40).
    let x0 = |r: u32| 8 + 40 * r;
    // Corners (0, 0) top left .. (1, 1) bottom right; the corner vertex is vertex r of rectangle r.
    let order: [[(u32, u32); 3]; 3] = [[(0, 0), (1, 0), (0, 1)], [(1, 0), (0, 0), (0, 1)], [(1, 1), (0, 0), (0, 1)]];
    let mut vertices = Vec::new();
    let mut vertex = |px: u32, py: u32, c: [f32; 4]| vertices.push((ndc(px, py), c));
    for _ in 0..3 {
        vertex(0, 0, [9.0; 4]);
    }
    for r in 0..3 {
        for &(cx, cy) in &order[r as usize] {
            vertex(x0(r) + 32 * cx, 8 + 32 * cy, [cx as f32, cy as f32, 0.25 * (r + 1) as f32, 1.0]);
        }
    }
    // 3 rectangles: 9 console vertices from vertex 3, 18 card vertices.
    let got = draw_blit(&dev, (&vs, true), &ps, 0x7400_0000, &vertices, Call::Direct(18, 3));
    let record = |at, words| draw_blit(&dev, (&vs, true), &ps, at, &vertices, Call::Record(Kind::Rects, words));
    assert!(record(0x7440_0000, [9, 1, 3, 0, 0]) == got, "the console's record, capped, draws the same");
    assert!(record(0x7480_0000, [u32::MAX; 5]).iter().all(|p| *p == [0.0; 4]), "an unfilled record draws nothing");
    let px = |x: u32, y: u32| got[(y * W + x) as usize];
    let (mut bad, mut covered) = (0, 0);
    for y in 0..H {
        for x in 0..W {
            let rect = (0..3).find(|&r| (x0(r)..x0(r) + 32).contains(&x) && (8..40).contains(&y));
            let got = px(x, y);
            let ok = match rect {
                Some(r) => {
                    let want = [(x as f32 + 0.5 - x0(r) as f32) / 32.0, (y as f32 + 0.5 - 8.0) / 32.0, 0.25 * (r + 1) as f32, 1.0];
                    got.iter().zip(want).all(|(g, w)| (g - w).abs() <= 1.0 / 512.0)
                }
                None => got == [0.0; 4],
            };
            covered += u32::from(got[3] != 0.0);
            if !ok {
                if bad < 8 {
                    println!("pixel ({x},{y}) = {got:?} (rectangle {rect:?})");
                }
                bad += 1;
            }
        }
    }
    println!("fourth corners: {:?} {:?} {:?}", px(39, 39), px(79, 39), px(119, 8));
    println!("pixels drawn: {covered} (want {}), wrong: {bad}", 3 * 32 * 32);
    assert_eq!((covered, bad), (3 * 32 * 32, 0));
}

/// 16-bit interpolation (`v_interp_p1ll_f16`, `v_interp_p2_f16`): a quad whose colour channels hold two halves each,
/// drawn by the title's blit vertex program and a pixel program that interpolates x's low half (red), x's high half
/// (green) and y's low half (blue). Each must be the affine value at every pixel.
#[test]
fn packed_halves_interpolated_by_lgx_isa() {
    let Some(dev) = Device::shared() else { return };
    let (Some(vs), Some(blit)) = (program("58d926085fca4999"), program("edc1cad8ffb79bc9")) else { return println!("no pipeline cache: skipped") };
    // The attribute the title's own pixel program takes the colour from.
    let attr = gfx10::decode(&blit.code).unwrap().iter().find_map(|i| match i.fields(false) {
        Fields::Vintrp { attr: Operand::Attr { index, .. }, .. } => Some(u32::from(index)),
        _ => None,
    });
    let attr = attr.expect("the blit reads its colour");
    let p1 = |d: u32, a: u32| [0xD742_0000 | d, a | 256 << 9];
    let p2 = |d: u32, a: u32, x: u32| [0xD75A_0000 | d, a | 257 << 9 | (256 + x) << 18];
    let (low, high, y) = (attr, attr | 1 << 8, attr | 1 << 6);
    let mut words = Vec::new();
    for (k, a) in [(0, low), (1, high), (2, y)] {
        words.extend(p1(2 + 2 * k, a));
        words.extend(p2(3 + 2 * k, a, 2 + 2 * k));
        // v_cvt_f32_f16 v[3 + 2k], v[3 + 2k]
        words.push(0x7E00_0000 | (3 + 2 * k) << 17 | 0x0B << 9 | (256 + 3 + 2 * k));
    }
    // v_mov_b32 v8, 1.0; v_cvt_pkrtz_f16_f32 v9, v3, v5 and v10, v7, v8 (the target takes halves);
    // exp mrt0 v9, v10 compr done vm; s_endpgm
    words.extend([0x7E00_0000 | 8 << 17 | 1 << 9 | 242, 0x5E00_0000 | 9 << 17 | 5 << 9 | 259, 0x5E00_0000 | 10 << 17 | 8 << 9 | 263]);
    words.extend([0xF800_1C0F, 0x0000_0A09, 0xBF81_0000]);
    let names: Vec<_> = gfx10::decode(&words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>()).unwrap().iter().map(|i| i.name().unwrap_or("?").to_string()).collect();
    assert_eq!(names[..3], ["v_interp_p1ll_f16", "v_interp_p2_f16", "v_cvt_f32_f16"]);
    let ps = NativeProgram {
        vgprs: 12,
        layout: Vec::new(),
        used: Vec::new(),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        io: StageIo::Ps { inputs: Vec::new(), input_addr: 1 << 1, db_shader_control: 0, patches: Vec::new() },
        ..blit.clone()
    };
    // Two halves in a channel: 0 or 1 below, 0.25 or 0.75 above (so the whole is a normal float the blit keeps).
    let pack = |lo: u32, hi: u32| f32::from_bits(hi << 16 | lo);
    let one = |on: u32| if on != 0 { 0x3C00 } else { 0 };
    let vertices: Vec<_> = [(0, 0), (1, 0), (0, 1), (1, 0), (1, 1), (0, 1)]
        .into_iter()
        .map(|(cx, cy)| (ndc(8 + 32 * cx, 8 + 32 * cy), [pack(one(cx), if cy != 0 { 0x3A00 } else { 0x3400 }), pack(one(cy), 0x3C00), 1.0, 1.0]))
        .collect();
    let got = draw_blit(&dev, (&vs, false), &ps, 0x7600_0000, &vertices, Call::Direct(6, 0));
    let mut bad = 0;
    for y in 0..H {
        for x in 0..W {
            let g = got[(y * W + x) as usize];
            let want = if (8..40).contains(&x) && (8..40).contains(&y) {
                let (u, v) = ((x as f32 + 0.5 - 8.0) / 32.0, (y as f32 + 0.5 - 8.0) / 32.0);
                [u, 0.25 + 0.5 * v, v, 1.0]
            } else {
                [0.0; 4]
            };
            if g.iter().zip(want).any(|(g, w)| !((g - w).abs() <= 1.0 / 512.0)) {
                if bad < 6 {
                    println!("pixel ({x},{y}) = {g:?}, want {want:?}");
                }
                bad += 1;
            }
        }
    }
    assert_eq!(bad, 0);
}

/// A mesh program written as the console's compiler writes them (lane number from s3 and the wave, group from v5, the
/// counts sent by lane 0, then a primitive and three vertices exported), with the title's blit pixel program. Group g
/// draws a triangle that covers the target from its middle x g on; its colour is (red, green) affine over the triangle
/// and blue = g. So every pixel shows the primitive's vertex order, both parameters and the group number.
#[test]
fn mesh_program_translated_by_lgx_isa() {
    let Some(dev) = Device::shared() else { return };
    let Some(ps) = program("edc1cad8ffb79bc9") else { return println!("no pipeline cache: skipped") };
    if dev.mesh.is_none() {
        return println!("no mesh shaders: skipped");
    }
    let words: Vec<u32> = vec![
        0xBEFE_04C1, // s_mov_b64 exec, -1
        0xD765_0000, 0x0001_00C1, // v_mbcnt_lo_u32_b32 v0, -1, 0
        0x7E00_0505, // v_readfirstlane_b32 s0, v5
        0x9381_FF03, 0x0004_0018, // s_bfe_u32 s1, s3, 0x40018
        0xD766_0000, 0x0002_00C1, // v_mbcnt_hi_u32_b32 v0, -1, v0
        0x900C_8700, // s_lshr_b32 s12, s0, 7
        0xD746_0000, 0x0401_0C01, // v_lshl_add_u32 v0, s1, 6, v0
        0x7DA4_0080, // v_cmpx_eq_u32 0, v0
        0xBF88_0003, // s_cbranch_execz past the message (one per group, as every title program has it)
        0xBEFC_03FF, 0x0000_1003, // s_mov_b32 m0, 3 vertices, 1 primitive
        0xBF90_0009, // s_sendmsg GS_ALLOC_REQ
        0xBEFE_04C1, // s_mov_b64 exec, -1
        0xBF8A_0000, // s_barrier
        0x7DA4_0080, // v_cmpx_eq_u32 0, v0
        0xBF88_0004, // s_cbranch_execz past the export
        0x7E0A_02FF, 0x0020_0400, // v_mov_b32 v5, vertices 0, 1, 2
        0xF800_0941, 0x0000_0005, // exp prim v5 done
        0xBF8C_FF0F, // s_waitcnt expcnt(0)
        0xBEFE_04C1, // s_mov_b64 exec, -1
        0x7DA8_0083, // v_cmpx_gt_u32 3, v0
        0xBF88_0012, // s_cbranch_execz to the end
        0x3602_0081, // v_and_b32 v1, 1, v0
        0x2C04_0081, // v_lshrrev_b32 v2, 1, v0
        0x7E02_0D01, // v_cvt_f32_u32 v1, v1
        0x7E04_0D02, // v_cvt_f32_u32 v2, v2
        0x7E0C_0C0C, // v_cvt_f32_u32 v6, s12
        0xD54B_0007, 0x03CD_ED01, // v_fma_f32 v7, v1, 4.0, -1.0
        0xD54B_0008, 0x03CD_ED02, // v_fma_f32 v8, v2, 4.0, -1.0
        0x060E_0F06, // v_add_f32 v7, v6, v7
        0x7E06_0280, // v_mov_b32 v3, 0
        0x7E08_02F2, // v_mov_b32 v4, 1.0
        0xF800_08CF, 0x0403_0807, // exp pos0 v7, v8, v3, v4 done
        0xF800_020F, 0x0406_0201, // exp param0 v1, v2, v6, v4
        0xF800_021F, 0x0406_0201, // exp param1 v1, v2, v6, v4
        0xBF81_0000, // s_endpgm
    ];
    let code: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let names: Vec<_> = gfx10::decode(&code).unwrap().iter().map(|i| i.name().unwrap_or("?").to_string()).collect();
    assert_eq!(names.iter().filter(|n| *n == "exp").count(), 4);
    assert_eq!((names[10].as_str(), names[26].as_str(), names[29].as_str()), ("s_sendmsg", "v_fma_f32", "v_mov_b32"), "{names:?}");
    let ms = NativeProgram {
        stage: HwStage::Ms,
        wave64: true,
        vgprs: 9,
        layout: Vec::new(),
        used: Vec::new(),
        code,
        io: StageIo::Ms(MeshIo { outputs: Vec::new(), clip_cntl: 0, threads: 128, max_vertices: 128, max_primitives: 128, topology: 2, lds_bytes: 0 }),
    };
    let got = draw_blit(&dev, (&ms, false), &ps, 0x7700_0000, &[], Call::Direct(2, 0));
    let record = |at, words| draw_blit(&dev, (&ms, false), &ps, at, &[], Call::Record(Kind::Mesh, words));
    assert!(record(0x7740_0000, [2, 0, 0, 0, 0]) == got, "the console's record, y and z unset, draws the same");
    assert!(record(0x7780_0000, [u32::MAX; 5]).iter().all(|p| *p == [0.0; 4]), "an unfilled record draws nothing");
    let mut bad = 0;
    for y in 0..H {
        for x in 0..W {
            let (u, v) = (2.0 * (x as f32 + 0.5) / W as f32, 2.0 * (y as f32 + 0.5) / H as f32);
            let g = if x >= W / 2 { 1.0 } else { 0.0 };
            let want = [(u - g) / 4.0, v / 4.0, g, 1.0];
            let p = got[(y * W + x) as usize];
            if p.iter().zip(want).any(|(p, w)| !((p - w).abs() <= 1.0 / 512.0)) {
                if bad < 6 {
                    println!("pixel ({x},{y}) = {p:?}, want {want:?}");
                }
                bad += 1;
            }
        }
    }
    assert_eq!(bad, 0);
}
