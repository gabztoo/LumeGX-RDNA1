//! Pipelines from translated machine code (V1 §3.5).
//!
//! A carrier is a tiny GLSL pipeline per (stage set, interface, fixed-function state): its driver binary
//! (VK_KHR_pipeline_binary, a PAL ELF) gives the [`Frame`] each stage's code runs in, and is the template every
//! translated pipeline of that class is made from: `.text` replaced per stage symbol, register counts raised in the
//! PAL metadata, pipeline created from key + data in microseconds. Carriers are compiled once (glslc, then the
//! driver) and kept on disk tagged with the driver's pipeline cache UUID.

use crate::elf::{Elf, Value};
use crate::ffi::{self, Flags2, PbCreate, PbData, PbDataInfo, PbHandles, PbInfo, PbKey, PbKeysAndData};
use crate::frame::{Frame, FrameTemplate, Stage, SystemRegs, Translated};
use crate::device::Caps;
use crate::{Device, Error, Result};
use ash::vk;
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

fn perr(s: impl Into<String>) -> Error {
    Error::Pipeline(s.into())
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum StageSet {
    Compute,
    VsPs,
    MeshPs,
}

impl StageSet {
    pub fn stages(self) -> &'static [Stage] {
        match self {
            StageSet::Compute => &[Stage::Compute],
            StageSet::VsPs => &[Stage::Vertex, Stage::Pixel],
            StageSet::MeshPs => &[Stage::Mesh, Stage::Pixel],
        }
    }

    fn push_stages(self) -> vk::ShaderStageFlags {
        match self {
            StageSet::Compute => vk::ShaderStageFlags::COMPUTE,
            StageSet::VsPs => vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
            StageSet::MeshPs => vk::ShaderStageFlags::MESH_EXT | vk::ShaderStageFlags::FRAGMENT,
        }
    }
}

/// The shader interface a carrier matches.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Interface {
    /// Console user data dwords = push-constant dwords (the carrier uses every one so the driver keeps them in SGPRs).
    pub push_dwords: u8,
    /// vec4 attributes from the vertex/mesh stage to the pixel stage.
    pub attributes: u8,
    /// Compute workgroup size (mesh: output vertices / primitives use `local_size[1..]`).
    pub local_size: [u16; 3],
    /// Compute: ask for wave64 (graphics stages report what the driver chose).
    pub wave64: bool,
    /// Pixel inputs beyond the perspective-centre barycentrics, in console `SPI_PS_INPUT_ADDR` bits (lgx-isa
    /// `PsInputs::carrier_ena`): 5 linear centre, 8-11 position x/y/z/w, 12 front face.
    pub ps_inputs: u32,
    /// The pixel program stores to memory, or has no target to write: the carrier's stores too, so that the driver
    /// runs it for that alone and keeps the push constants in its registers.
    pub ps_stores: bool,
    /// A storing pixel program is marked to run after the depth test: hidden pixels store nothing. (One that does not
    /// store the driver orders by itself.)
    pub ps_early: bool,
}

impl Default for Interface {
    fn default() -> Self {
        Interface { push_dwords: 0, attributes: 0, local_size: [64, 1, 1], wave64: true, ps_inputs: 0, ps_stores: false, ps_early: false }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Blend {
    pub enable: bool,
    pub src_color: vk::BlendFactor,
    pub dst_color: vk::BlendFactor,
    pub color_op: vk::BlendOp,
    pub src_alpha: vk::BlendFactor,
    pub dst_alpha: vk::BlendFactor,
    pub alpha_op: vk::BlendOp,
    pub write_mask: vk::ColorComponentFlags,
}

impl Blend {
    pub const OPAQUE: Blend = Blend {
        enable: false,
        src_color: vk::BlendFactor::ONE,
        dst_color: vk::BlendFactor::ZERO,
        color_op: vk::BlendOp::ADD,
        src_alpha: vk::BlendFactor::ONE,
        dst_alpha: vk::BlendFactor::ZERO,
        alpha_op: vk::BlendOp::ADD,
        write_mask: vk::ColorComponentFlags::RGBA,
    };
    pub const ALPHA: Blend = Blend {
        enable: true,
        src_color: vk::BlendFactor::SRC_ALPHA,
        dst_color: vk::BlendFactor::ONE_MINUS_SRC_ALPHA,
        color_op: vk::BlendOp::ADD,
        src_alpha: vk::BlendFactor::ONE,
        dst_alpha: vk::BlendFactor::ONE_MINUS_SRC_ALPHA,
        alpha_op: vk::BlendOp::ADD,
        write_mask: vk::ColorComponentFlags::RGBA,
    };
}

/// Stencil operations, test and masks of one face. The reference is dynamic.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct StencilFace {
    pub fail: vk::StencilOp,
    pub depth_fail: vk::StencilOp,
    pub pass: vk::StencilOp,
    pub compare: vk::CompareOp,
    pub read: u8,
    pub write: u8,
}

/// Depth bias: constant factor, clamp and slope factor, as float bits.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct DepthBias {
    /// In D3D's units.
    pub constant: u32,
    pub clamp: u32,
    pub slope: u32,
}

impl DepthBias {
    pub fn new(constant: f32, clamp: f32, slope: f32) -> DepthBias {
        DepthBias { constant: constant.to_bits(), clamp: clamp.to_bits(), slope: slope.to_bits() }
    }
}

/// Whether depth format `f` has a stencil plane.
pub fn has_stencil(f: vk::Format) -> bool {
    matches!(f, vk::Format::D32_SFLOAT_S8_UINT | vk::Format::D24_UNORM_S8_UINT | vk::Format::D16_UNORM_S8_UINT | vk::Format::S8_UINT)
}

/// The constant factor that moves depth format `f` by one of D3D's units (1/2^16 for 16-bit depth). AMD's own driver
/// moves 16-bit depth by twice that a unit (measured, `depth_bias_and_clipping`), which Vulkan allows it; Mesa's, which
/// comes with us, by one. 32-bit float depth follows D3D's rule.
pub fn bias_unit(caps: &Caps, f: vk::Format) -> f32 {
    if caps.amd_driver && matches!(f, vk::Format::D16_UNORM | vk::Format::D16_UNORM_S8_UINT) { 0.5 } else { 1.0 }
}

/// Fixed-function state baked into a graphics carrier (and into every pipeline made from it). Viewport, scissor,
/// blend constants and stencil reference are dynamic.
///
/// Its `Debug` text names the pipelines stored on disk: what is added goes into [`Rare`], which leaves the text as it was
/// for every pipeline that asks for none of it.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct GraphicsState {
    pub topology: vk::PrimitiveTopology,
    pub cull: vk::CullModeFlags,
    pub front_ccw: bool,
    pub wireframe: bool,
    pub targets: Vec<(vk::Format, Blend)>,
    /// UNDEFINED: no depth.
    pub depth_format: vk::Format,
    pub depth_test: bool,
    pub depth_write: bool,
    pub depth_compare: vk::CompareOp,
    /// The stencil test, front and back; None: off.
    pub stencil: Option<[StencilFace; 2]>,
    pub depth_bias: Option<DepthBias>,
    /// Primitives are cut at the near and far planes. Off, they are not, and depth is held to the viewport's range (as
    /// it is with clipping on, D3D's rule).
    pub depth_clip: bool,
    /// Every pixel a primitive touches is covered, not only those whose centre it holds.
    pub conservative: bool,
    pub samples: u8,
    pub rare: Rare,
}

/// State few pipelines ask for.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Rare {
    /// Only where the depth held is inside the bounds, which are set at the draw (needs `Caps::depth_bounds`).
    pub depth_bounds: bool,
    /// The samples that may be written; None: all.
    pub sample_mask: Option<u32>,
    pub alpha_to_coverage: bool,
    /// Depth bias on, its values set at the draw ([`bias_unit`]); `GraphicsState::depth_bias` is then None.
    pub bias_at_draw: bool,
}

impl std::fmt::Debug for GraphicsState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let GraphicsState { topology, cull, front_ccw, wireframe, targets, depth_format, depth_test, depth_write, depth_compare, stencil, depth_bias, depth_clip, conservative, samples, rare } = self;
        let mut d = f.debug_struct("GraphicsState");
        d.field("topology", topology).field("cull", cull).field("front_ccw", front_ccw).field("wireframe", wireframe).field("targets", targets);
        d.field("depth_format", depth_format).field("depth_test", depth_test).field("depth_write", depth_write).field("depth_compare", depth_compare);
        d.field("stencil", stencil).field("depth_bias", depth_bias).field("depth_clip", depth_clip).field("conservative", conservative).field("samples", samples);
        if *rare != Rare::default() {
            d.field("rare", rare);
        }
        d.finish()
    }
}

impl GraphicsState {
    /// The menu's common case: one target, triangle list, no depth, no culling.
    pub fn simple(format: vk::Format, blend: Blend) -> GraphicsState {
        GraphicsState {
            topology: vk::PrimitiveTopology::TRIANGLE_LIST,
            cull: vk::CullModeFlags::NONE,
            front_ccw: false,
            wireframe: false,
            targets: vec![(format, blend)],
            depth_format: vk::Format::UNDEFINED,
            depth_test: false,
            depth_write: false,
            depth_compare: vk::CompareOp::ALWAYS,
            stencil: None,
            depth_bias: None,
            depth_clip: true,
            conservative: false,
            samples: 1,
            rare: Rare::default(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct CarrierKey {
    pub set: StageSet,
    pub iface: Interface,
    /// None for compute.
    pub state: Option<GraphicsState>,
}

pub struct Carrier {
    pub key: CarrierKey,
    pub layout: vk::PipelineLayout,
    modules: Vec<(vk::ShaderStageFlags, vk::ShaderModule)>,
    binary_key: PbKey,
    /// The driver's binary data (a PAL ELF).
    pub elf: Vec<u8>,
    pub frames: Vec<Frame>,
}

// SAFETY: the binary key's p_next is always null; the rest are Vulkan handles and plain data.
unsafe impl Send for Carrier {}
unsafe impl Sync for Carrier {}

impl Carrier {
    pub fn frame(&self, stage: Stage) -> Option<&Frame> {
        self.frames.iter().find(|f| f.stage == stage)
    }
}

/// A pipeline made from translated code; the layout is the carrier's.
pub struct Pipeline {
    pub raw: vk::Pipeline,
    pub layout: vk::PipelineLayout,
    pub bind_point: vk::PipelineBindPoint,
    pub push_stages: vk::ShaderStageFlags,
}

pub struct Pipelines {
    dev: Arc<Device>,
    cache_dir: Option<PathBuf>,
    carriers: Mutex<HashMap<CarrierKey, Arc<Carrier>>>,
    format_table: u64,
}

/// FNV-1a 64.
pub fn fnv(parts: &[&[u8]]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for p in parts {
        for &b in *p {
            h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
        }
    }
    h
}

const BUFREF: &str = "#extension GL_EXT_buffer_reference : require\n#extension GL_EXT_buffer_reference_uvec2 : require\nlayout(buffer_reference, std430, buffer_reference_align = 4) buffer W { uint w[]; };\n";

fn push_use(n: u8) -> String {
    if n == 0 {
        "    uint acc = 0u;\n".into()
    } else {
        // every dword named on its own: a loop over an array makes the driver read them from its spill table
        let terms: Vec<String> = (0..n).map(|i| format!("p.d{i} * {}u", 2 * i + 1)).collect();
        format!("    uint acc = {};\n", terms.join(" + "))
    }
}

fn push_decl(n: u8) -> String {
    if n == 0 {
        String::new()
    } else {
        let members: String = (0..n).map(|i| format!(" uint d{i};")).collect();
        format!("layout(push_constant) uniform P {{{members} }} p;\n")
    }
}

fn is_int_format(f: vk::Format) -> Option<&'static str> {
    use vk::Format as F;
    match f {
        F::R8_UINT | F::R8G8_UINT | F::R8G8B8A8_UINT | F::R16_UINT | F::R16G16_UINT | F::R16G16B16A16_UINT | F::R32_UINT | F::R32G32_UINT | F::R32G32B32A32_UINT | F::A2B10G10R10_UINT_PACK32 => Some("uvec4"),
        F::R8_SINT | F::R8G8_SINT | F::R8G8B8A8_SINT | F::R16_SINT | F::R16G16_SINT | F::R16G16B16A16_SINT | F::R32_SINT | F::R32G32_SINT | F::R32G32B32A32_SINT => Some("ivec4"),
        _ => None,
    }
}

/// The carrier's GLSL per stage.
fn carrier_glsl(key: &CarrierKey) -> Vec<(vk::ShaderStageFlags, &'static str, String)> {
    let i = &key.iface;
    let n = i.push_dwords;
    let head = "#version 460\n";
    match key.set {
        StageSet::Compute => {
            let [x, y, z] = i.local_size;
            let src = format!(
                "{head}{BUFREF}layout(local_size_x = {x}, local_size_y = {y}, local_size_z = {z}) in;\n{}void main() {{\n{}    acc ^= gl_WorkGroupID.x ^ (gl_WorkGroupID.y << 10) ^ (gl_WorkGroupID.z << 20) ^ gl_LocalInvocationID.x ^ (gl_LocalInvocationID.y << 10) ^ (gl_LocalInvocationID.z << 20);\n    if (acc == 0x9e3779b9u) W(uvec2({}, 0u)).w[gl_LocalInvocationIndex] = acc;\n}}\n",
                push_decl(n),
                push_use(n),
                if n > 0 { "p.d0" } else { "0x10000u" }
            );
            vec![(vk::ShaderStageFlags::COMPUTE, "comp", src)]
        }
        StageSet::VsPs | StageSet::MeshPs => {
            let state = key.state.as_ref().expect("graphics carrier without state");
            let linear = i.ps_inputs >> 5 & 1 != 0;
            let mut outs: String = (0..i.attributes).map(|k| format!("layout(location = {k}) out vec4 o{k};\n")).collect();
            let mut sets: String = (0..i.attributes).map(|k| format!("    o{k} = vec4(f + {k}.0, f * {}.0, 0.5, 1.0);\n", k + 2)).collect();
            if linear {
                let k = i.attributes;
                outs += &format!("layout(location = {k}) noperspective out vec4 o{k};\n");
                sets += &format!("    o{k} = vec4(f, f * 3.0, 0.25, 1.0);\n");
            }
            let first = if key.set == StageSet::VsPs {
                let src = format!(
                    "{head}{}{outs}void main() {{\n{}    float f = float(gl_VertexIndex) + float(gl_InstanceIndex) * 3.0 + uintBitsToFloat(acc & 0x3fffffffu);\n    gl_Position = vec4(f, f * 2.0, 0.0, 1.0);\n{sets}}}\n",
                    push_decl(n),
                    push_use(n)
                );
                (vk::ShaderStageFlags::VERTEX, "vert", src)
            } else {
                let [x, verts, prims] = i.local_size;
                let outs: String = (0..i.attributes).map(|k| format!("layout(location = {k}) out vec4 o{k}[];\n")).collect();
                let mut sets: String = (0..i.attributes).map(|k| format!("        o{k}[t] = vec4(f + {k}.0, f, 0.5, 1.0);\n")).collect();
                let mut outs = outs;
                if linear {
                    let k = i.attributes;
                    outs += &format!("layout(location = {k}) noperspective out vec4 o{k}[];\n");
                    sets += &format!("        o{k}[t] = vec4(f, f * 3.0, 0.25, 1.0);\n");
                }
                let src = format!(
                    "{head}#extension GL_EXT_mesh_shader : require\nlayout(local_size_x = {x}) in;\nlayout(triangles, max_vertices = {verts}, max_primitives = {prims}) out;\n{}{outs}void main() {{\n{}    uint t = gl_LocalInvocationIndex;\n    SetMeshOutputsEXT({verts}, {prims});\n    float f = float(t + gl_WorkGroupID.x) + uintBitsToFloat(acc & 0x3fffffffu);\n    if (t < {verts}) {{\n        gl_MeshVerticesEXT[t].gl_Position = vec4(f, f, 0.0, 1.0);\n{sets}    }}\n    if (t < {prims}) gl_PrimitiveTriangleIndicesEXT[t] = uvec3(t, (t + 1) % {verts}, (t + 2) % {verts});\n}}\n",
                    push_decl(n),
                    push_use(n)
                );
                (vk::ShaderStageFlags::MESH_EXT, "mesh", src)
            };
            let mut ins: String = (0..i.attributes).map(|k| format!("layout(location = {k}) in vec4 i{k};\n")).collect();
            let mut sum: String = (0..i.attributes).map(|k| format!(" + i{k}")).collect();
            if i.ps_inputs >> 5 & 1 != 0 {
                let k = i.attributes;
                ins += &format!("layout(location = {k}) noperspective in vec4 i{k};\n");
                sum += &format!(" + i{k}");
            }
            for (bit, c) in [(8, 'x'), (9, 'y'), (10, 'z'), (11, 'w')] {
                if i.ps_inputs >> bit & 1 != 0 {
                    sum += &format!(" + vec4(gl_FragCoord.{c})");
                }
            }
            if i.ps_inputs >> 12 & 1 != 0 {
                sum += " + vec4(gl_FrontFacing ? 1.0 : 0.0)";
            }
            let mut outs = String::new();
            let mut writes = String::new();
            for (m, (f, _)) in state.targets.iter().enumerate() {
                match is_int_format(*f) {
                    Some(t) => {
                        outs += &format!("layout(location = {m}) out {t} c{m};\n");
                        writes += &format!("    c{m} = {t}(s * 255.0) + {t}({m});\n");
                    }
                    None => {
                        outs += &format!("layout(location = {m}) out vec4 c{m};\n");
                        writes += &format!("    c{m} = s + vec4({m}.0);\n");
                    }
                }
            }
            let refs = match (i.ps_stores, i.ps_early) {
                (true, true) => format!("{BUFREF}layout(early_fragment_tests) in;\n"),
                (true, false) => BUFREF.to_string(),
                _ => String::new(),
            };
            if i.ps_stores {
                writes += &format!("    if (s.x + s.y == 0.7134) W(uvec2({}, 0u)).w[uint(s.z)] = acc;\n", if n > 0 { "p.d0" } else { "0x10000u" });
            }
            let ps = format!(
                "{head}{refs}{}{ins}{outs}void main() {{\n{}    vec4 s = vec4(uintBitsToFloat(acc & 0x3fffffffu)){sum};\n{writes}}}\n",
                push_decl(n),
                push_use(n)
            );
            vec![first, (vk::ShaderStageFlags::FRAGMENT, "frag", ps)]
        }
    }
}

/// glslc from the Vulkan SDK (or PATH).
pub fn glslc(src: &str, stage: &str) -> Result<Vec<u32>> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let exe = std::env::var_os("VULKAN_SDK").map(|s| PathBuf::from(s).join("Bin").join("glslc.exe")).filter(|p| p.exists()).unwrap_or_else(|| PathBuf::from("glslc"));
    let dir = std::env::temp_dir().join(format!("lgx-vk-glslc-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&dir)?;
    let (i, o) = (dir.join(format!("c.{stage}")), dir.join("c.spv"));
    std::fs::write(&i, src)?;
    let out = std::process::Command::new(&exe)
        .args(["--target-env=vulkan1.3", "-O"])
        .arg(&i)
        .arg("-o")
        .arg(&o)
        .output()
        .map_err(|e| perr(format!("glslc ({}) not runnable: {e}", exe.display())))?;
    if !out.status.success() {
        return Err(perr(format!("glslc: {}\n{src}", String::from_utf8_lossy(&out.stderr))));
    }
    let b = std::fs::read(&o)?;
    let _ = std::fs::remove_dir_all(&dir);
    Ok(b.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect())
}

/// Builds the graphics pipeline create info for a state and calls `f` with it: the carrier and every pipeline made
/// from it use the same state, and so can a pipeline whose `stages` are SPIR-V modules (its own `layout`, or none with
/// a flags structure in `next`).
pub fn with_graphics_ci<R>(
    caps: &Caps,
    state: &GraphicsState,
    stages: &[vk::PipelineShaderStageCreateInfo],
    layout: vk::PipelineLayout,
    mesh: bool,
    next: *const c_void,
    f: impl FnOnce(&vk::GraphicsPipelineCreateInfo) -> R,
) -> R {
    let vi = vk::PipelineVertexInputStateCreateInfo::default();
    let ia = vk::PipelineInputAssemblyStateCreateInfo::default().topology(state.topology);
    let vps = vk::PipelineViewportStateCreateInfo::default().viewport_count(1).scissor_count(1);
    let bias = state.depth_bias.unwrap_or(DepthBias::new(0.0, 0.0, 0.0));
    let mut clip = vk::PipelineRasterizationDepthClipStateCreateInfoEXT::default().depth_clip_enable(state.depth_clip);
    let mut touched = vk::PipelineRasterizationConservativeStateCreateInfoEXT::default().conservative_rasterization_mode(vk::ConservativeRasterizationModeEXT::OVERESTIMATE);
    let mut rs = vk::PipelineRasterizationStateCreateInfo::default()
        // (Without the extension the clamp decides the clipping too.)
        .depth_clamp_enable(caps.depth_clip || !state.depth_clip)
        .depth_bias_enable(state.depth_bias.is_some() || state.rare.bias_at_draw)
        .depth_bias_constant_factor(f32::from_bits(bias.constant) * bias_unit(caps, state.depth_format))
        .depth_bias_clamp(f32::from_bits(bias.clamp))
        .depth_bias_slope_factor(f32::from_bits(bias.slope))
        .line_width(1.0)
        .cull_mode(state.cull)
        .front_face(if state.front_ccw { vk::FrontFace::COUNTER_CLOCKWISE } else { vk::FrontFace::CLOCKWISE })
        .polygon_mode(if state.wireframe { vk::PolygonMode::LINE } else { vk::PolygonMode::FILL });
    if caps.depth_clip {
        rs = rs.push_next(&mut clip);
    }
    if state.conservative && caps.conservative {
        rs = rs.push_next(&mut touched);
    }
    let ms = vk::PipelineMultisampleStateCreateInfo::default()
        .rasterization_samples(vk::SampleCountFlags::from_raw(state.samples.max(1) as u32))
        .sample_mask(state.rare.sample_mask.as_slice())
        .alpha_to_coverage_enable(state.rare.alpha_to_coverage);
    let att: Vec<_> = state
        .targets
        .iter()
        .map(|(_, b)| {
            vk::PipelineColorBlendAttachmentState::default()
                .blend_enable(b.enable)
                .src_color_blend_factor(b.src_color)
                .dst_color_blend_factor(b.dst_color)
                .color_blend_op(b.color_op)
                .src_alpha_blend_factor(b.src_alpha)
                .dst_alpha_blend_factor(b.dst_alpha)
                .alpha_blend_op(b.alpha_op)
                .color_write_mask(b.write_mask)
        })
        .collect();
    let cb = vk::PipelineColorBlendStateCreateInfo::default().attachments(&att);
    let face = |f: StencilFace| {
        vk::StencilOpState::default()
            .fail_op(f.fail)
            .depth_fail_op(f.depth_fail)
            .pass_op(f.pass)
            .compare_op(f.compare)
            .compare_mask(u32::from(f.read))
            .write_mask(u32::from(f.write))
    };
    let stencilled = has_stencil(state.depth_format);
    let faces = state.stencil.filter(|_| stencilled);
    let [front, back] = faces.map_or_else(Default::default, |f| f.map(face));
    let ds = vk::PipelineDepthStencilStateCreateInfo::default()
        .stencil_test_enable(faces.is_some())
        .front(front)
        .back(back)
        .depth_test_enable(state.depth_test)
        .depth_write_enable(state.depth_write)
        .depth_compare_op(state.depth_compare)
        .depth_bounds_test_enable(state.rare.depth_bounds);
    // The topology within its class (list or strip) is set at the draw, so one pipeline serves both; a mesh
    // pipeline has none.
    let mut dyns = vec![vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR, vk::DynamicState::BLEND_CONSTANTS, vk::DynamicState::STENCIL_REFERENCE];
    if !mesh {
        dyns.push(vk::DynamicState::PRIMITIVE_TOPOLOGY);
    }
    if state.rare.depth_bounds {
        dyns.push(vk::DynamicState::DEPTH_BOUNDS);
    }
    if state.rare.bias_at_draw {
        dyns.push(vk::DynamicState::DEPTH_BIAS);
    }
    let dy = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dyns);
    let fmts: Vec<vk::Format> = state.targets.iter().map(|t| t.0).collect();
    let mut rend = vk::PipelineRenderingCreateInfo::default().color_attachment_formats(&fmts).depth_attachment_format(state.depth_format);
    if stencilled {
        rend = rend.stencil_attachment_format(state.depth_format);
    }
    rend.p_next = next;
    let mut ci = vk::GraphicsPipelineCreateInfo::default()
        .stages(stages)
        .rasterization_state(&rs)
        .multisample_state(&ms)
        .color_blend_state(&cb)
        .viewport_state(&vps)
        .dynamic_state(&dy)
        .layout(layout);
    if !mesh {
        ci = ci.vertex_input_state(&vi).input_assembly_state(&ia);
    }
    if state.depth_format != vk::Format::UNDEFINED {
        ci = ci.depth_stencil_state(&ds);
    }
    ci.p_next = (&raw const rend).cast();
    f(&ci)
}

const CACHE_MAGIC: &[u8; 8] = b"LGXCARR1";

impl Pipelines {
    /// `cache_dir`: where carriers are kept between runs (None: memory only). `format_table`: the table's GPU address
    /// handed to frames.
    pub fn new(dev: &Arc<Device>, cache_dir: Option<PathBuf>, format_table: u64) -> Pipelines {
        if let Some(d) = &cache_dir {
            let _ = std::fs::create_dir_all(d);
        }
        Pipelines { dev: dev.clone(), cache_dir, carriers: Mutex::new(HashMap::new()), format_table }
    }

    /// The carrier for `key`: from memory, from disk, or compiled now.
    pub fn carrier(&self, key: &CarrierKey) -> Result<Arc<Carrier>> {
        if let Some(c) = self.carriers.lock().unwrap().get(key) {
            return Ok(c.clone());
        }
        let c = Arc::new(self.build_carrier(key)?);
        self.carriers.lock().unwrap().insert(key.clone(), c.clone());
        Ok(c)
    }

    fn layout(&self, key: &CarrierKey) -> Result<vk::PipelineLayout> {
        let pcr = [vk::PushConstantRange::default().stage_flags(key.set.push_stages()).size(key.iface.push_dwords as u32 * 4)];
        let ci = if key.iface.push_dwords > 0 { vk::PipelineLayoutCreateInfo::default().push_constant_ranges(&pcr) } else { vk::PipelineLayoutCreateInfo::default() };
        Ok(unsafe { self.dev.raw.create_pipeline_layout(&ci, None)? })
    }

    fn cache_path(&self, key: &CarrierKey, glsl: &[(vk::ShaderStageFlags, &'static str, String)]) -> Option<PathBuf> {
        let dbg = format!("{key:?}");
        let mut parts: Vec<&[u8]> = vec![dbg.as_bytes()];
        parts.extend(glsl.iter().map(|g| g.2.as_bytes()));
        Some(self.cache_dir.as_ref()?.join(format!("{:016x}.carrier", fnv(&parts))))
    }

    fn load_cached(&self, path: &PathBuf) -> Option<(PbKey, Vec<u8>, Vec<Vec<u32>>)> {
        let b = std::fs::read(path).ok()?;
        let mut r = b.strip_prefix(CACHE_MAGIC)?;
        let take = |r: &mut &[u8], n: usize| -> Option<Vec<u8>> {
            let (a, rest) = (r.get(..n)?, r.get(n..)?);
            *r = rest;
            Some(a.to_vec())
        };
        let u32_ = |r: &mut &[u8]| -> Option<u32> { Some(u32::from_le_bytes(take(r, 4)?.try_into().ok()?)) };
        if take(&mut r, 16)? != self.dev.caps.cache_uuid {
            return None;
        }
        let mut key = PbKey { key_size: u32_(&mut r)?, ..Default::default() };
        key.key.copy_from_slice(&take(&mut r, 32)?);
        let n = u32_(&mut r)?;
        let mut spv = Vec::new();
        for _ in 0..n {
            let len = u32_(&mut r)? as usize;
            spv.push(take(&mut r, len)?.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect());
        }
        let len = u32_(&mut r)? as usize;
        Some((key, take(&mut r, len)?, spv))
    }

    fn store_cached(&self, path: &PathBuf, key: &PbKey, elf: &[u8], spv: &[Vec<u32>]) {
        let mut b = CACHE_MAGIC.to_vec();
        b.extend_from_slice(&self.dev.caps.cache_uuid);
        b.extend_from_slice(&key.key_size.to_le_bytes());
        b.extend_from_slice(&key.key);
        b.extend_from_slice(&(spv.len() as u32).to_le_bytes());
        for s in spv {
            b.extend_from_slice(&((s.len() * 4) as u32).to_le_bytes());
            b.extend(s.iter().flat_map(|w| w.to_le_bytes()));
        }
        b.extend_from_slice(&(elf.len() as u32).to_le_bytes());
        b.extend_from_slice(elf);
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, &b).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }

    fn build_carrier(&self, key: &CarrierKey) -> Result<Carrier> {
        let d = &self.dev.raw;
        if key.set == StageSet::MeshPs && !self.dev.caps.mesh_shader {
            return Err(perr("mesh shaders not supported"));
        }
        let glsl = carrier_glsl(key);
        let path = self.cache_path(key, &glsl);
        let cached = path.as_ref().and_then(|p| self.load_cached(p));
        let from_disk = cached.is_some();
        let spv: Vec<Vec<u32>> = match &cached {
            Some((_, _, s)) => s.clone(),
            None => glsl.iter().map(|(_, st, src)| glslc(src, st)).collect::<Result<_>>()?,
        };
        let layout = self.layout(key)?;
        let modules: Vec<(vk::ShaderStageFlags, vk::ShaderModule)> = glsl
            .iter()
            .zip(&spv)
            .map(|((st, _, _), words)| Ok((*st, unsafe { d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(words), None)? })))
            .collect::<Result<_>>()?;
        let mut carrier = Carrier { key: key.clone(), layout, modules, binary_key: PbKey::default(), elf: Vec::new(), frames: Vec::new() };
        let (binary_key, elf, disasm_pipe) = match cached {
            Some((k, e, _)) => {
                let p = self.create(&carrier, &k, &e)?;
                (k, e, p)
            }
            None => {
                let f2 = Flags2 { s_type: ffi::ST_PIPELINE_CREATE_FLAGS_2, p_next: std::ptr::null(), flags: ffi::CREATE_2_CAPTURE_DATA };
                let p = self.create_raw(&carrier, (&raw const f2).cast())?;
                let (k, e) = capture(&self.dev, p)?;
                (k, e, p)
            }
        };
        if !from_disk && let Some(p) = &path {
            self.store_cached(p, &binary_key, &elf, &spv);
        }
        let parsed = Elf::parse(&elf)?;
        let meta = parsed.metadata()?;
        let disasm = |s: vk::ShaderStageFlags| -> Option<String> {
            let si = self.dev.shader_info.as_ref()?;
            unsafe { si.get_shader_info_disassembly(disasm_pipe, s).ok().map(|t| String::from_utf8_lossy(&t).into_owned()) }
        };
        carrier.frames = frames(key, &parsed, &meta, &disasm, self.format_table)?;
        unsafe { d.destroy_pipeline(disasm_pipe, None) };
        carrier.binary_key = binary_key;
        carrier.elf = elf;
        Ok(carrier)
    }

    /// Creates the carrier's pipeline from its shaders with `next` chained (capture flags or binaries).
    fn create_raw(&self, c: &Carrier, next: *const c_void) -> Result<vk::Pipeline> {
        let d = &self.dev.raw;
        let sg = vk::PipelineShaderStageRequiredSubgroupSizeCreateInfo::default().required_subgroup_size(if c.key.iface.wave64 { 64 } else { 32 });
        let stages: Vec<_> = c
            .modules
            .iter()
            .map(|(st, m)| {
                let mut s = vk::PipelineShaderStageCreateInfo::default().stage(*st).module(*m).name(c"main");
                if *st == vk::ShaderStageFlags::COMPUTE || *st == vk::ShaderStageFlags::MESH_EXT {
                    s.p_next = (&raw const sg).cast();
                }
                s
            })
            .collect();
        match &c.key.state {
            None => {
                let mut ci = vk::ComputePipelineCreateInfo::default().stage(stages[0]).layout(c.layout);
                ci.p_next = next;
                unsafe { d.create_compute_pipelines(vk::PipelineCache::null(), &[ci], None) }.map(|v| v[0]).map_err(|(_, e)| e.into())
            }
            Some(state) => with_graphics_ci(&self.dev.caps, state, &stages, c.layout, c.key.set == StageSet::MeshPs, next, |ci| {
                unsafe { d.create_graphics_pipelines(vk::PipelineCache::null(), std::slice::from_ref(ci), None) }.map(|v| v[0]).map_err(|(_, e)| e.into())
            }),
        }
    }

    /// A pipeline of the carrier's class from binary `data` under `key`.
    fn create(&self, c: &Carrier, key: &PbKey, data: &[u8]) -> Result<vk::Pipeline> {
        with_binary(&self.dev, key, data, |bi| self.create_raw(c, std::ptr::from_ref(bi).cast()))
    }

    /// The pipeline for translated stage codes in `carrier`'s class (V1-contracts `make_pipeline`).
    pub fn make_pipeline(&self, carrier: &Carrier, stages: &[(Stage, &Translated)]) -> Result<Pipeline> {
        let data = edit_binary(&carrier.elf, stages)?;
        // A key of our own per code: the driver must never take one translated pipeline for another.
        let mut key = carrier.binary_key;
        let h = fnv(&[&data]);
        for (k, b) in key.key.iter_mut().zip(h.to_le_bytes().iter().chain(h.rotate_left(32).to_le_bytes().iter())) {
            *k ^= *b;
        }
        let raw = self.create(carrier, &key, &data)?;
        Ok(Pipeline {
            raw,
            layout: carrier.layout,
            bind_point: if carrier.key.set == StageSet::Compute { vk::PipelineBindPoint::COMPUTE } else { vk::PipelineBindPoint::GRAPHICS },
            push_stages: carrier.key.set.push_stages(),
        })
    }

    pub fn destroy(&self, p: Pipeline) {
        unsafe { self.dev.raw.destroy_pipeline(p.raw, None) };
    }
}

/// Before the data of several binaries kept as one.
const SET: [u8; 8] = *b"lgx-set1";

/// The binaries of a pipeline as one key and one data. AMD's driver gives one for a pipeline, as it is; ours one for each
/// program, of which none is any good without the others.
fn joined(mut all: Vec<(PbKey, Vec<u8>)>) -> (PbKey, Vec<u8>) {
    if all.len() == 1 {
        return all.remove(0);
    }
    let mut data = SET.to_vec();
    data.extend((all.len() as u32).to_le_bytes());
    for (key, one) in &all {
        data.extend(key.key_size.to_le_bytes());
        data.extend(key.key);
        data.extend((one.len() as u32).to_le_bytes());
        data.extend(one);
    }
    (PbKey { key_size: 32, key: *blake3::hash(&data).as_bytes(), ..PbKey::default() }, data)
}

/// What [`joined`] made one; None if it is not whole.
fn parted<'a>(key: &PbKey, data: &'a [u8]) -> Option<Vec<(PbKey, &'a [u8])>> {
    let Some(mut rest) = data.strip_prefix(&SET) else { return Some(vec![(*key, data)]) };
    let mut take = |n: usize| {
        let (one, after) = rest.split_at_checked(n)?;
        rest = after;
        Some(one)
    };
    let word = |b: &[u8]| u32::from_le_bytes(b.try_into().unwrap());
    let n = word(take(4)?);
    let mut all = Vec::new();
    for _ in 0..n {
        let key = PbKey { key_size: word(take(4)?), key: take(32)?.try_into().unwrap(), ..PbKey::default() };
        let len = word(take(4)?) as usize;
        all.push((key, take(len)?));
    }
    (rest.is_empty() && !all.is_empty()).then_some(all)
}

/// The pipeline's binary, or its binaries as one ([`joined`]): key and data.
pub(crate) fn capture(dev: &Device, p: vk::Pipeline) -> Result<(PbKey, Vec<u8>)> {
    let dh = dev.raw.handle();
    // (One for each stage at most, and two more a driver of ours may add.)
    let mut h = [0u64; 8];
    let mut hi = PbHandles { s_type: ffi::ST_PIPELINE_BINARY_HANDLES_INFO, p_next: std::ptr::null(), count: h.len() as u32, binaries: h.as_mut_ptr() };
    let pc = PbCreate { s_type: ffi::ST_PIPELINE_BINARY_CREATE_INFO, p_next: std::ptr::null(), keys_and_data: std::ptr::null(), pipeline: p, pipeline_ci: std::ptr::null() };
    unsafe {
        let r = (dev.pb.create)(dh, &pc, std::ptr::null(), &mut hi);
        // (More than there is room for is no error to the driver: it gives the first ones.)
        let got = &h[..hi.count as usize];
        let one = |&binary: &u64| -> Result<(PbKey, Vec<u8>)> {
            let di = PbDataInfo { s_type: ffi::ST_PIPELINE_BINARY_DATA_INFO, p_next: std::ptr::null_mut(), binary };
            let mut key = PbKey::default();
            let mut size = 0usize;
            (dev.pb.get_data)(dh, &di, &mut key, &mut size, std::ptr::null_mut()).result()?;
            let mut data = vec![0u8; size];
            (dev.pb.get_data)(dh, &di, &mut key, &mut size, data.as_mut_ptr().cast()).result()?;
            Ok((key, data))
        };
        let all: Result<Vec<_>> = if r == vk::Result::SUCCESS { got.iter().map(one).collect() } else { Err(r.into()) };
        if r == vk::Result::SUCCESS || r == vk::Result::INCOMPLETE {
            got.iter().filter(|b| **b != 0).for_each(|&b| (dev.pb.destroy)(dh, b, std::ptr::null()));
        }
        all.and_then(|all| if all.is_empty() { Err(perr("no binary for a pipeline")) } else { Ok(joined(all)) })
    }
}

/// What `make` makes with the binary `data` under `key` chained, or the binaries in it: a pipeline the driver does not
/// compile.
pub(crate) fn with_binary(dev: &Device, key: &PbKey, data: &[u8], make: impl FnOnce(&PbInfo) -> Result<vk::Pipeline>) -> Result<vk::Pipeline> {
    let dh = dev.raw.handle();
    let all = parted(key, data).ok_or_else(|| perr("the kept binaries are not whole"))?;
    let keys: Vec<PbKey> = all.iter().map(|(k, _)| *k).collect();
    let pd: Vec<PbData> = all.iter().map(|(_, d)| PbData { size: d.len(), data: d.as_ptr() as *mut c_void }).collect();
    let n = all.len() as u32;
    let kd = PbKeysAndData { count: n, keys: keys.as_ptr(), data: pd.as_ptr() };
    let mut hs = vec![0u64; all.len()];
    let mut hi = PbHandles { s_type: ffi::ST_PIPELINE_BINARY_HANDLES_INFO, p_next: std::ptr::null(), count: n, binaries: hs.as_mut_ptr() };
    let pc = PbCreate { s_type: ffi::ST_PIPELINE_BINARY_CREATE_INFO, p_next: std::ptr::null(), keys_and_data: &kd, pipeline: vk::Pipeline::null(), pipeline_ci: std::ptr::null() };
    // SAFETY: a live device; all that is pointed to outlives the calls; the binaries go after their one use.
    unsafe {
        (dev.pb.create)(dh, &pc, std::ptr::null(), &mut hi).result().map_err(|e| perr(format!("binary refused: {e}")))?;
        let r = make(&PbInfo { s_type: ffi::ST_PIPELINE_BINARY_INFO, p_next: std::ptr::null(), count: n, binaries: hs.as_ptr() });
        hs.iter().for_each(|&b| (dev.pb.destroy)(dh, b, std::ptr::null()));
        r
    }
}

impl Drop for Pipelines {
    fn drop(&mut self) {
        for c in self.carriers.lock().unwrap().values() {
            unsafe {
                for (_, m) in &c.modules {
                    self.dev.raw.destroy_shader_module(*m, None);
                }
                self.dev.raw.destroy_pipeline_layout(c.layout, None);
            }
        }
    }
}

/// The carrier binary with `.text` replaced by the stages' code and the metadata raised to what the code needs.
pub fn edit_binary(carrier_elf: &[u8], stages: &[(Stage, &Translated)]) -> Result<Vec<u8>> {
    let mut elf = Elf::parse(carrier_elf)?;
    let mut order: Vec<(Stage, &Translated, u64)> = Vec::new();
    for (s, t) in stages {
        let sym = elf.symbol(s.hardware().1).ok_or_else(|| perr(format!("carrier has no {} stage", s.hardware().1)))?;
        order.push((*s, t, sym.value));
    }
    order.sort_by_key(|o| o.2);
    let codes: Vec<(&str, &[u8])> = order.iter().map(|(s, t, _)| (s.hardware().1, t.code.as_slice())).collect();
    elf.set_code(&codes)?;
    let mut meta = elf.metadata()?;
    let h = fnv(&codes.iter().map(|c| c.1).collect::<Vec<_>>());
    let pipe = meta.at_mut(&["amdpal.pipelines", "0"]).ok_or_else(|| perr("metadata: no pipeline"))?;
    if let Some(Value::Array(a)) = pipe.get_mut(".internal_pipeline_hash") {
        for (i, v) in a.iter_mut().enumerate() {
            *v = Value::Uint(h.rotate_left(i as u32 * 17));
        }
    }
    for (s, t, _) in &order {
        let hw = pipe.at_mut(&[".hardware_stages", s.hardware().0]).ok_or_else(|| perr(format!("metadata: no {}", s.hardware().0)))?;
        let raise = |hw: &mut Value, k: &str, v: u64| {
            if let Some(x) = hw.get_mut(k) {
                let old = x.as_u64().unwrap_or(0);
                *x = Value::Uint(old.max(v));
            }
        };
        raise(hw, ".sgpr_count", t.sgprs as u64);
        raise(hw, ".vgpr_count", t.vgprs as u64);
        raise(hw, ".lds_size", t.lds_bytes as u64);
        if t.scratch_bytes > 0 {
            raise(hw, ".scratch_memory_size", t.scratch_bytes as u64);
            if let Some(x) = hw.get_mut(".scratch_en") {
                *x = Value::Bool(true);
            }
        }
    }
    for (_, t, _) in &order {
        if t.uses.half_attrs != 0 {
            halves(pipe, t.uses.half_attrs)?;
        }
    }
    elf.set_metadata(&meta)?;
    Ok(elf.write())
}

/// Marks the pixel inputs of `attrs` (bit per attribute) as two halves a channel in `SPI_PS_INPUT_CNTL_n`: the card
/// takes the differences between the vertices per half.
fn halves(pipe: &mut Value, attrs: u32) -> Result<()> {
    let cntl = pipe.at_mut(&[".graphics_registers", ".spi_ps_input_cntl"]);
    let Some(Value::Array(cntl)) = cntl else { return Err(perr("metadata: no pixel inputs")) };
    if attrs >> cntl.len().min(31) != 0 {
        return Err(perr("a pixel input the carrier does not have"));
    }
    for (_, c) in cntl.iter_mut().enumerate().filter(|(k, _)| attrs >> k & 1 != 0) {
        for (key, v) in [(".fp16_interp_mode", Value::Bool(true)), (".attr0_valid", Value::Uint(1)), (".attr1_valid", Value::Uint(1))] {
            *c.get_mut(key).ok_or_else(|| perr(format!("metadata: no {key}")))? = v;
        }
    }
    Ok(())
}

const GLOBAL_TABLE: u64 = 0x1000_0000;
const BASE_VERTEX: u64 = 0x1000_0003;
const BASE_INSTANCE: u64 = 0x1000_0004;
const DRAW_INDEX: u64 = 0x1000_0005;
/// gfx12 operand encoding of ttmp0 (workgroup ids live in architected ttmp registers).
pub const TTMP0: u8 = 108;

/// The frames of a carrier, from its PAL metadata (and, for NGG's fixed inputs, the hardware's conventions as the
/// carrier's code shows them).
fn frames(key: &CarrierKey, elf: &Elf, meta: &Value, disasm: &dyn Fn(vk::ShaderStageFlags) -> Option<String>, format_table: u64) -> Result<Vec<Frame>> {
    let pipe = meta.at(&["amdpal.pipelines", "0"]).ok_or_else(|| perr("metadata: no pipeline"))?;
    let n = key.iface.push_dwords as u64;
    // user data dword of push-constant dword 0: the lowest plain index any stage maps
    let plain = key
        .set
        .stages()
        .iter()
        .filter_map(|s| pipe.at(&[".hardware_stages", s.hardware().0, ".user_data_reg_map"]))
        .flat_map(|m| m.items().iter().filter_map(Value::as_u64).filter(|&v| v < GLOBAL_TABLE))
        .min()
        .unwrap_or(0);
    let mut out = Vec::new();
    for &stage in key.set.stages() {
        let (hwk, sym) = stage.hardware();
        let hw = pipe.at(&[".hardware_stages", hwk]).ok_or_else(|| perr(format!("metadata: no {hwk}")))?;
        let map: Vec<u64> = hw.get(".user_data_reg_map").map(|m| m.items().iter().map(|v| v.as_u64().unwrap_or(u64::MAX)).collect()).unwrap_or_default();
        let base = stage.user_base();
        let reg_of = |want: u64| map.iter().position(|&v| v == want).map(|j| base + j as u8);
        let mut user_sgprs = Vec::new();
        // A pixel stage that writes nothing keeps no push constants, and no program is put in it: the pipeline has none.
        let idle = stage == Stage::Pixel && !key.iface.ps_stores && key.state.as_ref().is_some_and(|s| s.targets.is_empty());
        for i in 0..if idle { 0 } else { n } {
            user_sgprs.push(reg_of(plain + i).ok_or_else(|| perr(format!("{hwk}: push dword {i} not in an SGPR (spilled; {n} dwords is too many); map {map:x?}, plain base {plain}")))?);
        }
        let user_count = hw.get(".user_sgprs").and_then(Value::as_u64).unwrap_or(map.iter().filter(|&&v| v != 0xffff_ffff).count() as u64) as u8;
        let mut sys = SystemRegs { global_table: reg_of(GLOBAL_TABLE), base_vertex: reg_of(BASE_VERTEX), base_instance: reg_of(BASE_INSTANCE), draw_index: reg_of(DRAW_INDEX), format_table, ..Default::default() };
        match stage {
            Stage::Vertex | Stage::Mesh | Stage::Geometry => {
                // gfx12 NGG system SGPRs/VGPRs (the UI carrier's code reads s2 counts, s3 wave info, s5 attribute
                // ring offset, v0 primitive data, v3 vertex index).
                sys.ngg_counts = Some(2);
                sys.ngg_wave_info = Some(3);
                sys.attr_ring_offset = Some(5);
                sys.prim_data = Some(0);
                if stage == Stage::Vertex {
                    sys.vertex_index = Some(3);
                }
                if stage == Stage::Mesh {
                    // The group's number (x) in the low half (the driver's code for gl_WorkGroupID.x).
                    sys.workgroup_id = [Some(4), None, None];
                }
            }
            Stage::Pixel => {
                sys.prim_mask = Some(base + user_count);
                let ena = pipe.at(&[".graphics_registers", ".spi_ps_input_ena"]);
                let on = |k: &str| ena.and_then(|e| e.get(k)).and_then(Value::as_u64).unwrap_or(0) != 0;
                let mut v = 0u8;
                let mut slot = |k: &str, width: u8| -> Option<u8> {
                    if on(k) {
                        let at = v;
                        v += width;
                        Some(at)
                    } else {
                        None
                    }
                };
                let _ = slot(".persp_sample_ena", 2);
                sys.persp_center = slot(".persp_center_ena", 2);
                let _ = slot(".persp_centroid_ena", 2);
                let _ = slot(".persp_pull_model_ena", 3);
                let _ = slot(".linear_sample_ena", 2);
                sys.linear_center = slot(".linear_center_ena", 2);
                let _ = slot(".linear_centroid_ena", 2);
                let _ = slot(".line_stipple_tex_ena", 1);
                sys.pos_xyzw = [slot(".pos_x_float_ena", 1), slot(".pos_y_float_ena", 1), slot(".pos_z_float_ena", 1), slot(".pos_w_float_ena", 1)];
                sys.front_face = slot(".front_face_ena", 1);
            }
            Stage::Compute | Stage::Task => {
                // gfx12: workgroup ids in architected ttmp registers (x ttmp9, y ttmp7[15:0], z ttmp7[31:16]);
                // thread ids packed in v0.
                sys.workgroup_id = [Some(TTMP0 + 9), Some(TTMP0 + 7), Some(TTMP0 + 7)];
                sys.thread_id = Some(0);
            }
        }
        let vk_stage = match stage {
            Stage::Compute | Stage::Task => vk::ShaderStageFlags::COMPUTE,
            Stage::Vertex => vk::ShaderStageFlags::VERTEX,
            Stage::Mesh => vk::ShaderStageFlags::MESH_EXT,
            Stage::Geometry => vk::ShaderStageFlags::GEOMETRY,
            Stage::Pixel => vk::ShaderStageFlags::FRAGMENT,
        };
        out.push(Frame {
            stage,
            wave64: hw.get(".wavefront_size").and_then(Value::as_u64) == Some(64),
            user_sgprs,
            sys,
            template: FrameTemplate { code: elf.code(sym).unwrap_or_default(), disasm: disasm(vk_stage) },
            sgprs: hw.get(".sgpr_count").and_then(Value::as_u64).unwrap_or(0) as u8,
            vgprs: hw.get(".vgpr_count").and_then(Value::as_u64).unwrap_or(0) as u16,
            lds_bytes: hw.get(".lds_size").and_then(Value::as_u64).unwrap_or(0) as u32,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn several_binaries_are_kept_as_one_and_come_back() {
        let one = |k: u8, n: usize| (PbKey { key_size: 32, key: [k; 32], ..PbKey::default() }, vec![k; n]);
        let back = |(key, data): &(PbKey, Vec<u8>)| parted(key, data).map(|all| all.iter().map(|(k, d)| (k.key_size, k.key, d.to_vec())).collect::<Vec<_>>());
        for all in [vec![one(1, 5)], vec![one(1, 5), one(2, 0)], vec![one(3, 9), one(4, 70), one(5, 1), one(3, 9)]] {
            let want: Vec<_> = all.iter().map(|(k, d)| (k.key_size, k.key, d.clone())).collect();
            let kept = joined(all.clone());
            assert_eq!(back(&kept).unwrap(), want);
            if all.len() == 1 {
                assert_eq!((kept.0.key, &kept.1), (all[0].0.key, &all[0].1), "one alone stays as it is");
            } else {
                assert!((SET.len()..kept.1.len()).all(|n| parted(&kept.0, &kept.1[..n]).is_none()), "one cut short is none");
                assert!(parted(&kept.0, &[&kept.1[..], &[0]].concat()).is_none());
            }
        }
    }

    /// The text that names a stored pipeline is the one it was stored under before there was rare state: that of the
    /// same fields, derived. A pipeline with any of it has another.
    #[test]
    fn stored_pipelines_keep_their_names() {
        mod before {
            use super::super::*;

            #[allow(dead_code)]
            #[derive(Debug)]
            pub struct GraphicsState {
                pub topology: vk::PrimitiveTopology,
                pub cull: vk::CullModeFlags,
                pub front_ccw: bool,
                pub wireframe: bool,
                pub targets: Vec<(vk::Format, Blend)>,
                pub depth_format: vk::Format,
                pub depth_test: bool,
                pub depth_write: bool,
                pub depth_compare: vk::CompareOp,
                pub stencil: Option<[StencilFace; 2]>,
                pub depth_bias: Option<DepthBias>,
                pub depth_clip: bool,
                pub conservative: bool,
                pub samples: u8,
            }
        }
        let face = StencilFace { fail: vk::StencilOp::KEEP, depth_fail: vk::StencilOp::ZERO, pass: vk::StencilOp::REPLACE, compare: vk::CompareOp::LESS, read: 1, write: 2 };
        let simple = GraphicsState::simple(vk::Format::R8G8B8A8_UNORM, Blend::ALPHA);
        let full = GraphicsState { stencil: Some([face; 2]), depth_bias: Some(DepthBias::new(1.0, 0.0, 2.0)), depth_format: vk::Format::D32_SFLOAT, ..simple.clone() };
        for s in [simple, full] {
            let old = before::GraphicsState {
                topology: s.topology,
                cull: s.cull,
                front_ccw: s.front_ccw,
                wireframe: s.wireframe,
                targets: s.targets.clone(),
                depth_format: s.depth_format,
                depth_test: s.depth_test,
                depth_write: s.depth_write,
                depth_compare: s.depth_compare,
                stencil: s.stencil,
                depth_bias: s.depth_bias,
                depth_clip: s.depth_clip,
                conservative: s.conservative,
                samples: s.samples,
            };
            assert_eq!(format!("{s:?}"), format!("{old:?}"));
            for rare in [Rare { depth_bounds: true, ..Default::default() }, Rare { sample_mask: Some(1), ..Default::default() }, Rare { alpha_to_coverage: true, ..Default::default() }] {
                assert_ne!(format!("{:?}", GraphicsState { rare, ..s.clone() }), format!("{old:?}"));
            }
        }
    }
}
