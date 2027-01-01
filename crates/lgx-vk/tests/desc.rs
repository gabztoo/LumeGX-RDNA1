//! Card-native descriptor writers and the format table (skip without a Vulkan device).

use ash::vk;
use lgx_vk::Device;
use lgx_vk::desc::{BufferKind, Descriptors, FormatTable, ImageDesc, dword, gfx10_to_gfx12_rule, gfx10_vulkan, image_base};

#[test]
fn buffer_descriptors_carry_the_title_address() {
    let Some(dev) = Device::shared() else { return };
    let d = Descriptors::new(&dev);
    let at = 0x45_1234_5600u64;
    for kind in [BufferKind::Storage, BufferKind::Uniform] {
        let v = d.buffer(at, 4096, kind);
        assert_eq!(dword(&v, 0) as u64 | ((dword(&v, 1) & 0xffff) as u64) << 32, at, "{kind:?}");
        assert_eq!(dword(&v, 2), 4096, "{kind:?} NUM_RECORDS in bytes");
    }
    let t = d.texel(at, 6 * 8, vk::Format::R32G32_SFLOAT, false);
    assert_eq!(dword(&t, 0) as u64 | ((dword(&t, 1) & 0xffff) as u64) << 32, at);
    assert_eq!((dword(&t, 1) >> 16) & 0x3fff, 8, "stride");
}

/// The words we make for a buffer are the driver's, for every kind and format, at sizes and addresses it was not asked
/// about when they were learnt.
#[test]
fn our_buffer_words_are_the_drivers() {
    let Some(dev) = Device::shared() else { return };
    let d = Descriptors::new(&dev);
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut random = |below: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % below
    };
    let mut views: Vec<(u64, u64)> = (0..2000).map(|_| (0x1_0000 + random(1 << 46) / 16 * 16, 1 + random(1 << 12))).collect();
    views.extend((0..500).map(|_| (0x1_0000 + random(1 << 46) / 16 * 16, 48 * (1 + random(1 << 22)))));
    views.extend([(0x1_0000, 0xFFFF_FFFC), (0x40_0000_0000, 1 << 28)]);
    for &(at, bytes) in &views {
        for kind in [BufferKind::Storage, BufferKind::Uniform] {
            assert_eq!(d.buffer(at, bytes, kind), d.driver_buffer(at, bytes, kind), "{kind:?}, {bytes} bytes at {at:#x}");
        }
    }
    for f in (0..128u32).filter_map(gfx10_vulkan) {
        for storage in [false, true] {
            if dword(&d.driver_texel(0x40_0000_0000, 256, f, storage), 3) >> 12 & 0x7F == 0 {
                continue; // no such view on this driver
            }
            for &(at, bytes) in views.iter().step_by(7).filter(|v| v.1 >= 16) {
                assert_eq!(d.texel(at, bytes, f, storage), d.driver_texel(at, bytes, f, storage), "{f:?}, storage {storage}, {bytes} bytes at {at:#x}");
            }
        }
    }
}

/// Every typed buffer descriptor the layer writes passes the typed access rule as it stands: the programs' own test
/// must not refuse a good view.
#[test]
fn texel_descriptors_are_safe_to_access() {
    let Some(dev) = Device::shared() else { return };
    let d = Descriptors::new(&dev);
    let mut seen = 0;
    for n in 0..128u32 {
        let Some(f) = gfx10_vulkan(n) else { continue };
        for storage in [false, true] {
            let v = d.texel(0x45_1234_5600, 4800, f, storage);
            let w = [0, 1, 2, 3].map(|k| dword(&v, k));
            if w[3] >> 12 & 0x7F == 0 {
                continue; // no such view on this driver
            }
            assert!(lgx_isa::typed::safe(w, 0), "{f:?} storage {storage}: {w:08x?}");
            let bytes = lgx_isa::typed::element_bytes(w[3] >> 12 & 0x7F).unwrap();
            assert_eq!((w[1] >> 16 & 0x3FFF, w[2]), (bytes, 4800 / bytes), "{f:?}: stride and records");
            seen += 1;
        }
    }
    println!("{seen} typed views");
    assert!(seen >= 50);
}

#[test]
fn image_and_sampler_descriptors() {
    let Some(dev) = Device::shared() else { return };
    let d = Descriptors::new(&dev);
    let at = 0x46_0001_0000u64;
    let desc = ImageDesc::tex2d(vk::Format::R8G8B8A8_UNORM, 64, 64, 1, true);
    let t = d.image(&desc, at).unwrap();
    assert_eq!(image_base(&t), at);
    let t2 = d.image(&desc, at + 0x100).unwrap();
    assert_eq!(t[8..], t2[8..], "only the base differs");
    let s = d.sampler(&vk::SamplerCreateInfo::default().mag_filter(vk::Filter::LINEAR)).unwrap();
    assert!(s.iter().any(|&b| b != 0));
    let opt = ImageDesc::tex2d(vk::Format::BC1_RGBA_UNORM_BLOCK, 256, 256, 9, false);
    let t3 = d.image(&opt, at).unwrap();
    assert_eq!(image_base(&t3), at);
}

#[test]
fn format_table_from_the_driver_agrees_with_the_rule() {
    let Some(dev) = Device::shared() else { return };
    let d = Descriptors::new(&dev);
    let mut from_driver = 0;
    for n in 0..128u32 {
        if let Some(f) = gfx10_vulkan(n) {
            let g = d.gfx12_format(f);
            if g != 0 {
                from_driver += 1;
                assert_eq!(g, gfx10_to_gfx12_rule(n), "GFX10 {n} ({f:?})");
            }
        }
    }
    println!("{from_driver} entries confirmed by the driver");
    assert!(from_driver >= 50);
    let mem = lgx_vk::mem::TitleMemory::new(&dev).unwrap();
    let table = FormatTable::place(&d, &mem).unwrap();
    assert_eq!((table.values[56], table.values[75], table.values[20], table.values[22]), (42, 61, 20, 22), "probe values");
    assert_eq!(unsafe { *(table.addr as *const u32).add(56) }, 42);
}

/// Where a view's mip range is in the card's T# (lgx-isa points the title's own reads there): BASE_LEVEL word 1 bits
/// 25-29, LAST_LEVEL word 3 bits 15-19.
#[test]
fn mip_fields_of_a_view() {
    let Some(dev) = Device::shared() else { return };
    let desc = Descriptors::new(&dev);
    let d = &dev.raw;
    // SAFETY: plain creation on a live device, destroyed below; the memory outlives the views.
    unsafe {
        let ci = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(vk::Format::R8G8B8A8_UNORM)
            .extent(vk::Extent3D { width: 256, height: 256, depth: 1 })
            .mip_levels(9)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .usage(vk::ImageUsageFlags::SAMPLED);
        let image = d.create_image(&ci, None).unwrap();
        let req = d.get_image_memory_requirements(image);
        let mem = d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(dev.caps.vram_type), None).unwrap();
        d.bind_image_memory(image, mem, 0).unwrap();
        for (first, count) in [(0, 9), (0, 1), (2, 3), (5, 4), (8, 1)] {
            let range = vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, base_mip_level: first, level_count: count, base_array_layer: 0, layer_count: 1 };
            let view = d.create_image_view(&vk::ImageViewCreateInfo::default().image(image).view_type(vk::ImageViewType::TYPE_2D).format(vk::Format::R8G8B8A8_UNORM).subresource_range(range), None).unwrap();
            let t = desc.image_of_view(view, false);
            assert_eq!((lgx_vk::desc::dword(&t, 1) >> 25 & 31, lgx_vk::desc::dword(&t, 3) >> 15 & 31), (first, first + count - 1));
            d.destroy_image_view(view, None);
        }
        d.destroy_image(image, None);
        d.free_memory(mem, None);
    }
}
