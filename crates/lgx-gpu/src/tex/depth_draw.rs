//! Copies into depth images as draws (`LGX_DEPTH_KEPT=1`, off by default). AMD's driver before RDNA 4 takes a depth image
//! in the GENERAL layout for the target of everything its usage allows. A copy's target may also be a resolve's, and with
//! both no way of compression is left to it: the image is drawn without compression, without the coarse depth that
//! keeps hidden pixels out, and without fast clears. So with the switch such images are not made to be copied into
//! ([`super::image::CardImage::kept`]): they are zeroed by passes that clear, and what copies would bring is drawn over the
//! part, a program writing each texel's depth or stencil. Of depth images these are the title's own of one sample;
//! streamed ones are filled by copies and stay as they are, and one of more samples loses nothing.
//!
//! The values stay what they are: 16-bit depth and stencil each of their values, 32-bit depth every value from 0 to 1.
//! What lies outside is held to that range, as at any draw.
//!
//! After a change of a program, here: `glslc --target-env=vulkan1.3 -O -o depth_draw.vert.spv depth_draw.vert`, and
//! `depth_draw.frag` as `.depth.spv`, with `-DSTENCIL` as `.stencil.spv`, with `-DROWS` as `.depth_rows.spv` and with both
//! as `.stencil_rows.spv`; then `SOURCES` below.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use ash::vk;

use super::image::{CardImage, ViewKey};
use crate::host::Host;
use crate::obj::once;

const VERTEX: &[u8] = include_bytes!("depth_draw.vert.spv");
/// For depth, for stencil: from an image, from rows.
const FRAGMENT: [[&[u8]; 2]; 2] = [
    [include_bytes!("depth_draw.depth.spv"), include_bytes!("depth_draw.depth_rows.spv")],
    [include_bytes!("depth_draw.stencil.spv"), include_bytes!("depth_draw.stencil_rows.spv")],
];

pub const KEPT: &str = "LGX_DEPTH_KEPT";

pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(KEPT))
}

/// Where the texels of a [`Piece`] come from.
#[derive(Debug, Clone, Copy)]
pub enum From {
    /// A view of one mip and slice, read as a float for depth and as an integer for stencil; and its first texel to take.
    Image(vk::ImageView, [u32; 2]),
    /// The card's address of the first texel, a multiple of a texel's bytes, and the bytes from one row to the next.
    Rows(u64, u32),
}

/// A rectangle of one plane of a mip and slice, and what goes there.
#[derive(Debug, Clone, Copy)]
pub struct Piece {
    pub stencil: bool,
    pub at: [u32; 2],
    pub size: [u32; 2],
    pub from: From,
}

/// `depth_draw.frag`'s push constants.
#[repr(C)]
#[derive(Clone, Copy)]
struct Push {
    from: [i32; 2],
    address: [u32; 2],
    pitch: u32,
    log: u32,
}

/// The programs for depth images of one format.
struct Pipes {
    push: ash::khr::push_descriptor::Device,
    layout: vk::PipelineLayout,
    /// As [`FRAGMENT`]; none for a stencil the format has not.
    of: [[vk::Pipeline; 2]; 2],
}

fn words(code: &[u8]) -> Vec<u32> {
    code.chunks_exact(4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect()
}

impl Pipes {
    /// (What a failure leaves behind stays until the process ends, as the programs do.)
    fn new(host: &Host, format: vk::Format) -> Result<Pipes, vk::Result> {
        let d = &host.dev.raw;
        let has_stencil = lgx_vk::pipeline::has_stencil(format);
        if has_stencil && !host.dev.stencil_export {
            return Err(vk::Result::ERROR_FEATURE_NOT_PRESENT);
        }
        // SAFETY: a live device; everything named lives through its call.
        unsafe {
            let bind = [vk::DescriptorSetLayoutBinding::default().descriptor_type(vk::DescriptorType::SAMPLED_IMAGE).descriptor_count(1).stage_flags(vk::ShaderStageFlags::FRAGMENT)];
            let sets = [d.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().flags(vk::DescriptorSetLayoutCreateFlags::PUSH_DESCRIPTOR_KHR).bindings(&bind), None)?];
            let range = [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::FRAGMENT).size(size_of::<Push>() as u32)];
            let layout = d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&sets).push_constant_ranges(&range), None)?;
            let module = |code: &[u8]| d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words(code)), None);
            let vertex = module(VERTEX)?;
            let mut of = [[vk::Pipeline::null(); 2]; 2];
            for stencil in [false, true].into_iter().take(1 + usize::from(has_stencil)) {
                for rows in 0..2 {
                    let fragment = module(FRAGMENT[usize::from(stencil)][rows])?;
                    let made = Self::pipeline(d, layout, format, stencil, vertex, fragment);
                    d.destroy_shader_module(fragment, None);
                    of[usize::from(stencil)][rows] = made?;
                }
            }
            d.destroy_shader_module(vertex, None);
            Ok(Pipes { push: ash::khr::push_descriptor::Device::new(&host.dev.instance, d), layout, of })
        }
    }

    /// # Safety
    /// Live modules of the two programs, and a layout made for them.
    unsafe fn pipeline(d: &ash::Device, layout: vk::PipelineLayout, format: vk::Format, stencil: bool, vertex: vk::ShaderModule, fragment: vk::ShaderModule) -> Result<vk::Pipeline, vk::Result> {
        let stage = |stage, module| vk::PipelineShaderStageCreateInfo::default().stage(stage).module(module).name(c"main");
        let stages = [stage(vk::ShaderStageFlags::VERTEX, vertex), stage(vk::ShaderStageFlags::FRAGMENT, fragment)];
        let input = vk::PipelineVertexInputStateCreateInfo::default();
        let assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(vk::PrimitiveTopology::TRIANGLE_LIST);
        let view = vk::PipelineViewportStateCreateInfo::default().viewport_count(1).scissor_count(1);
        // (Clamped: a depth outside the viewport's range is not defined otherwise.)
        let raster = vk::PipelineRasterizationStateCreateInfo::default().depth_clamp_enable(true).polygon_mode(vk::PolygonMode::FILL).cull_mode(vk::CullModeFlags::NONE).line_width(1.0);
        let samples = vk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(vk::SampleCountFlags::TYPE_1);
        let replace = vk::StencilOpState { fail_op: vk::StencilOp::REPLACE, pass_op: vk::StencilOp::REPLACE, depth_fail_op: vk::StencilOp::REPLACE, compare_op: vk::CompareOp::ALWAYS, compare_mask: 0xff, write_mask: 0xff, reference: 0 };
        let mut test = vk::PipelineDepthStencilStateCreateInfo::default().depth_compare_op(vk::CompareOp::ALWAYS);
        test = if stencil { test.stencil_test_enable(true).front(replace).back(replace) } else { test.depth_test_enable(true).depth_write_enable(true) };
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&[vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR]);
        let mut rendering = vk::PipelineRenderingCreateInfo::default().depth_attachment_format(format);
        if lgx_vk::pipeline::has_stencil(format) {
            rendering = rendering.stencil_attachment_format(format);
        }
        let ci = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&input)
            .input_assembly_state(&assembly)
            .viewport_state(&view)
            .rasterization_state(&raster)
            .multisample_state(&samples)
            .depth_stencil_state(&test)
            .dynamic_state(&dynamic)
            .layout(layout)
            .push_next(&mut rendering);
        // SAFETY: as the caller says; everything named lives through the call.
        unsafe { d.create_graphics_pipelines(vk::PipelineCache::null(), &[ci], None) }.map(|p| p[0]).map_err(|(_, e)| e)
    }
}

/// The programs for `format`, made when first asked for; `None` (said once): the card cannot, and images of the format
/// are to be copied into.
fn pipes(host: &Host, format: vk::Format) -> Option<&'static Pipes> {
    static MADE: Mutex<Option<HashMap<vk::Format, Option<&'static Pipes>>>> = Mutex::new(None);
    *MADE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().entry(format).or_insert_with(|| {
        let made = Pipes::new(host, format).inspect_err(|e| tracing::warn!(?format, error = %e, "lgx tex: depth images of this format are not drawn into in place of copies; they stay without compression"));
        // (For the run: a handful.)
        made.ok().map(|p| &*Box::leak(Box::new(p)))
    })
}

/// Whether copies into depth images of `format` can be drawn.
pub fn ready(host: &Host, format: vk::Format) -> bool {
    pipes(host, format).is_some()
}

/// Draws `pieces` into `mip` and `layer` of `img`, in a pass of its own that keeps the rest. The caller has barriers for
/// all commands before and behind it, and the command buffer's drawing state and descriptors are gone after. False:
/// nothing was drawn.
pub fn record(cb: vk::CommandBuffer, img: &CardImage, mip: u32, layer: u32, pieces: &[Piece]) -> bool {
    let Some(host) = crate::host::vk() else { return false };
    if lgx_vk::queues::is_compute(cb) {
        once!(error, format = ?img.format, "lgx tex: a compute list writes a depth texture, which only drawing can; it stays as it was");
        return false;
    }
    let key = ViewKey { format: vk::Format::UNDEFINED, view_type: vk::ImageViewType::TYPE_2D, mip, mips: 1, layer, layers: 1, depth_only: false, stencil: false };
    let (Some(pipes), Some(view)) = (pipes(host, img.format), img.view(key)) else { return false };
    let d = &host.dev.raw;
    let [w, h] = [img.extent.width, img.extent.height].map(|v| (v >> mip).max(1));
    let area = vk::Rect2D { offset: vk::Offset2D::default(), extent: vk::Extent2D { width: w, height: h } };
    let at = vk::RenderingAttachmentInfo::default().image_view(view).image_layout(vk::ImageLayout::GENERAL).load_op(vk::AttachmentLoadOp::LOAD).store_op(vk::AttachmentStoreOp::STORE);
    let mut info = vk::RenderingInfo::default().render_area(area).layer_count(1).depth_attachment(&at);
    if lgx_vk::pipeline::has_stencil(img.format) {
        info = info.stencil_attachment(&at);
    }
    // SAFETY: a recording command buffer of this thread, outside a pass; the programs live for the run, the views as long
    // as their images, which the caller answers for as for a copy's.
    unsafe {
        d.cmd_begin_rendering(cb, &info);
        d.cmd_set_viewport(cb, 0, &[vk::Viewport { x: 0.0, y: 0.0, width: w as f32, height: h as f32, min_depth: 0.0, max_depth: 1.0 }]);
        for p in pieces {
            let (rows, from) = match p.from {
                From::Image(_, from) => (false, from),
                From::Rows(..) => (true, [0; 2]),
            };
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, pipes.of[usize::from(p.stencil)][usize::from(rows)]);
            let mut push = Push { from: std::array::from_fn(|i| from[i] as i32 - p.at[i] as i32), address: [0; 2], pitch: 0, log: 0 };
            match p.from {
                From::Image(source, _) => {
                    let image = [vk::DescriptorImageInfo::default().image_view(source).image_layout(vk::ImageLayout::GENERAL)];
                    let write = [vk::WriteDescriptorSet::default().descriptor_type(vk::DescriptorType::SAMPLED_IMAGE).image_info(&image)];
                    pipes.push.cmd_push_descriptor_set(cb, vk::PipelineBindPoint::GRAPHICS, pipes.layout, 0, &write);
                }
                From::Rows(address, pitch) => {
                    let narrow = matches!(img.format, vk::Format::D16_UNORM | vk::Format::D16_UNORM_S8_UINT);
                    push.log = if p.stencil { 0 } else if narrow { 1 } else { 2 };
                    // (The program reads whole words: from the one the first texel is in.)
                    push.from[0] += ((address & 3) >> push.log) as i32;
                    let address = address & !3;
                    (push.address, push.pitch) = ([address as u32, (address >> 32) as u32], pitch);
                }
            }
            d.cmd_push_constants(cb, pipes.layout, vk::ShaderStageFlags::FRAGMENT, 0, std::slice::from_raw_parts((&raw const push).cast::<u8>(), size_of::<Push>()));
            d.cmd_set_scissor(cb, 0, &[vk::Rect2D { offset: vk::Offset2D { x: p.at[0] as i32, y: p.at[1] as i32 }, extent: vk::Extent2D { width: p.size[0], height: p.size[1] } }]);
            d.cmd_draw(cb, 3, 1, 0, 0);
        }
        d.cmd_end_rendering(cb);
    }
    true
}

/// The view a [`From::Image`] reads of `mip` and `layer` of `img`, for the plane of a depth image of `into`: its own such
/// plane, or a colour image's texels of the same bits. `None`: they cannot be read so.
pub fn source(img: &CardImage, mip: u32, layer: u32, into: vk::Format, stencil: bool) -> Option<vk::ImageView> {
    let format = match into {
        _ if super::image::is_depth(img.format) => vk::Format::UNDEFINED,
        _ if stencil => vk::Format::R8_UINT,
        vk::Format::D16_UNORM | vk::Format::D16_UNORM_S8_UINT => vk::Format::R16_UNORM,
        _ => vk::Format::R32_SFLOAT,
    };
    img.view(ViewKey { format, view_type: vk::ImageViewType::TYPE_2D, mip, mips: 1, layer, layers: 1, depth_only: !stencil, stencil })
}

#[cfg(test)]
mod tests;
