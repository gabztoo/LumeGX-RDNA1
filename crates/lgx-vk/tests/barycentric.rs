//! The two ways to a pixel's barycentrics on the card: `VK_AMD_shader_explicit_vertex_parameter` gives the weights and
//! the corners in the same order as `VK_KHR_fragment_shader_barycentric` (skips on a card without both).

use ash::vk;
use lgx_vk::Device;
use lgx_vk::device::HostBuffer;
use lgx_vk::pipeline::glslc;
use lgx_vk::submit::Submitter;

/// Two triangles that share no corner values, each corner with a depth of its own.
const CORNERS: &str = r"#version 460
layout(location = 0) out vec4 a;
layout(location = 1) out vec4 b;
void main() {
    vec2 at[6] = vec2[](vec2(-1, -1), vec2(1, -1), vec2(-1, 1), vec2(-1, 1), vec2(1, -1), vec2(1, 1));
    float w = 1 + 0.75 * gl_VertexIndex;
    a = b = vec4(gl_VertexIndex, 10 + gl_VertexIndex, -3.5 * gl_VertexIndex, 1e-3 * gl_VertexIndex);
    gl_Position = vec4(at[gl_VertexIndex] * w, 0.5 * w, w);
}";

const BOTH: &str = r"#version 460
#extension GL_EXT_fragment_shader_barycentric : require
#extension GL_AMD_shader_explicit_vertex_parameter : require
#extension GL_EXT_buffer_reference : require
layout(location = 0) pervertexEXT in vec4 a[];
layout(location = 1) __explicitInterpAMD in vec4 b;
layout(buffer_reference, std430, buffer_reference_align = 16) writeonly buffer Out { vec4 v[]; };
layout(push_constant) uniform P { Out o; };
void main() {
    uint k = 8 * (uint(gl_FragCoord.y) * 64 + uint(gl_FragCoord.x));
    o.v[k] = vec4(gl_BaryCoordEXT.yz, gl_BaryCoordNoPerspEXT.yz);
    o.v[k + 1] = vec4(gl_BaryCoordSmoothAMD, gl_BaryCoordNoPerspAMD);
    for (int i = 0; i < 3; i++) o.v[k + 2 + i] = a[i];
    o.v[k + 5] = interpolateAtVertexAMD(b, 0);
    o.v[k + 6] = interpolateAtVertexAMD(b, 1);
    o.v[k + 7] = interpolateAtVertexAMD(b, 2);
}";

#[test]
fn both_barycentrics_have_one_order() {
    let Some(dev) = Device::shared() else { return };
    let d = &dev.raw;
    // SAFETY: a query.
    let have = unsafe { dev.instance.enumerate_device_extension_properties(dev.pd) }.unwrap();
    let has = |name: &std::ffi::CStr| have.iter().any(|e| e.extension_name_as_c_str() == Ok(name));
    if !dev.caps.card.fragment_barycentric || !has(c"VK_AMD_shader_explicit_vertex_parameter") {
        return println!("skipped: the card has one of them only");
    }
    let (Ok(vs), Ok(ps)) = (glslc(CORNERS, "vert"), glslc(BOTH, "frag")) else { return println!("skipped: no glslc") };
    let mut out = HostBuffer::new(&dev, 64 * 64 * 8 * 16, vk::BufferUsageFlags::STORAGE_BUFFER, false).unwrap();
    out.bytes_mut().fill(0xFF);
    let push = [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::FRAGMENT).size(8)];
    let input = vk::PipelineVertexInputStateCreateInfo::default();
    let assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(vk::PrimitiveTopology::TRIANGLE_LIST);
    let view = [vk::Viewport { x: 0.0, y: 0.0, width: 64.0, height: 64.0, min_depth: 0.0, max_depth: 1.0 }];
    let area = vk::Rect2D::default().extent(vk::Extent2D { width: 64, height: 64 });
    let cut = [area];
    let viewport = vk::PipelineViewportStateCreateInfo::default().viewports(&view).scissors(&cut);
    let raster = vk::PipelineRasterizationStateCreateInfo::default().line_width(1.0);
    let samples = vk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(vk::SampleCountFlags::TYPE_1);
    let mut no_targets = vk::PipelineRenderingCreateInfo::default();
    let sub = Submitter::new(&dev).unwrap();
    // SAFETY: plain creations on a live device, left to the process; the buffer has room for every pixel's eight vectors.
    unsafe {
        let layout = d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().push_constant_ranges(&push), None).unwrap();
        let module = |code: &[u32]| d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(code), None).unwrap();
        let stages = [(vk::ShaderStageFlags::VERTEX, module(&vs)), (vk::ShaderStageFlags::FRAGMENT, module(&ps))]
            .map(|(stage, module)| vk::PipelineShaderStageCreateInfo::default().stage(stage).module(module).name(c"main"));
        let ci = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&input)
            .input_assembly_state(&assembly)
            .viewport_state(&viewport)
            .rasterization_state(&raster)
            .multisample_state(&samples)
            .layout(layout)
            .push_next(&mut no_targets);
        let pipeline = d.create_graphics_pipelines(vk::PipelineCache::null(), &[ci], None).unwrap()[0];
        let cmd = sub.begin().unwrap();
        d.cmd_begin_rendering(cmd.cb, &vk::RenderingInfo::default().render_area(area).layer_count(1));
        d.cmd_bind_pipeline(cmd.cb, vk::PipelineBindPoint::GRAPHICS, pipeline);
        d.cmd_push_constants(cmd.cb, layout, vk::ShaderStageFlags::FRAGMENT, 0, &out.addr.to_le_bytes());
        d.cmd_draw(cmd.cb, 6, 1, 0, 0);
        d.cmd_end_rendering(cmd.cb);
        sub.submit_wait(cmd).unwrap();
    }
    let values: Vec<f32> = out.bytes().chunks_exact(4).map(|w| f32::from_le_bytes(w.try_into().unwrap())).collect();
    let mut firsts = [0; 2];
    for (at, v) in values.chunks_exact(32).enumerate() {
        assert!(v[0].is_finite(), "pixel {at} was not drawn");
        for k in 0..4 {
            assert!((v[k] - v[4 + k]).abs() < 1e-4, "pixel {at}: weights {:?} and {:?}", &v[..4], &v[4..8]);
        }
        assert_eq!(v[8..20], v[20..32], "pixel {at}: the corners");
        firsts[usize::from(v[8] >= 3.0)] += 1;
    }
    assert!(firsts[0] > 1000 && firsts[1] > 1000, "{firsts:?}");
}
