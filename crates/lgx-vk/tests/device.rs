//! Device creation on the card (skips without a Vulkan device).

use lgx_vk::Device;

#[test]
fn device_comes_up_with_the_v1_set() {
    let Some(dev) = Device::shared() else { return };
    let c = &dev.caps;
    println!("{} driver {} ({:#x}); vram {} rebar {:?} host {}; import align {:#x}; max buffer {:#x}; mesh {} rq {} antilag {}; desc {:?}",
        c.name, c.driver_info, c.driver_version, c.vram_type, c.rebar_type, c.host_type, c.host_import_align, c.max_buffer_size,
        c.mesh_shader, c.ray_query, c.anti_lag, c.descriptor_sizes);
    assert!(c.host_import_align <= 0x10000);
    assert_eq!(c.descriptor_sizes.sampled_image, 32);
    assert_eq!(c.descriptor_sizes.sampler, 16);
    assert!(dev.transfer.is_some());
}
