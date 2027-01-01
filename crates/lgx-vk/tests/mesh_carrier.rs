//! The mesh carrier's frame as the driver builds it (diagnostic for lgx-isa's mesh frame): system registers and the
//! driver's disassembly. Skips without a Vulkan device with mesh shaders.

use ash::vk;
use lgx_vk::Device;
use lgx_vk::frame::Stage;
use lgx_vk::pipeline::{Blend, CarrierKey, GraphicsState, Interface, Pipelines, StageSet};

#[test]
fn mesh_carrier_frame() {
    let Some(dev) = Device::shared() else { return };
    if !dev.caps.mesh_shader {
        return println!("no mesh shaders: skipped");
    }
    let p = Pipelines::new(&dev, None, 0);
    let key = CarrierKey {
        set: StageSet::MeshPs,
        iface: Interface { push_dwords: 12, attributes: 2, local_size: [128, 128, 128], wave64: true, ..Default::default() },
        state: Some(GraphicsState::simple(vk::Format::R8G8B8A8_UNORM, Blend::OPAQUE)),
    };
    let c = p.carrier(&key).unwrap();
    let f = c.frame(Stage::Mesh).unwrap();
    println!("wave64 {} user_sgprs {:?}\nsys {:?}\nsgprs {} vgprs {} lds {}", f.wave64, f.user_sgprs, f.sys, f.sgprs, f.vgprs, f.lds_bytes);
    if std::env::var_os("LGX_MESH_DISASM").is_some() {
        println!("{}", f.template.disasm.as_deref().unwrap_or("(no disassembly)"));
    }
}
