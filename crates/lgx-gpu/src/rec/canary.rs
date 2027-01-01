//! `LGX_CANARY`: a small draw of our own after every pass and before every next one, into an image nothing else uses, each
//! with its mark in the trail. A card that hangs in a plain draw may have been left in a bad state by a pass before it: the
//! first of these draws that does not finish then stands right behind that pass. When all finish and the title's draw
//! does not, the fault is in what that draw reads or where it draws. For finding a hang only.
//!
//! The vertex program is that of the planes of a present. After a change of the other one, here:
//! `glslc --target-env=vulkan1.3 -O -o canary.frag.spv canary.frag`.

use std::sync::{Arc, OnceLock};

use ash::vk;
use lgx_vk::Device;

use super::state::ListState;

const VERTEX: &[u8] = include_bytes!("../obj/present/planes.vert.spv");
const FRAGMENT: &[u8] = include_bytes!("canary.frag.spv");
const FORMAT: vk::Format = vk::Format::R8G8B8A8_UNORM;
const SIDE: u32 = 64;

/// Whether the draws are made (read once).
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on("LGX_CANARY"))
}

struct Canary {
    view: vk::ImageView,
    pipe: vk::Pipeline,
}

impl Canary {
    /// (What a failure leaves behind stays until the process ends, as the canary itself does.)
    fn new(dev: &Arc<Device>) -> lgx_vk::Result<Canary> {
        let d = &dev.raw;
        // SAFETY: a live device; everything named lives through its call.
        unsafe {
            let ci = vk::ImageCreateInfo::default()
                .image_type(vk::ImageType::TYPE_2D)
                .format(FORMAT)
                .extent(vk::Extent3D { width: SIDE, height: SIDE, depth: 1 })
                .mip_levels(1)
                .array_layers(1)
                .samples(vk::SampleCountFlags::TYPE_1)
                .usage(vk::ImageUsageFlags::COLOR_ATTACHMENT);
            let image = d.create_image(&ci, None)?;
            let needs = d.get_image_memory_requirements(image);
            let ty = dev.mem_type(needs.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL).ok_or(vk::Result::ERROR_OUT_OF_DEVICE_MEMORY)?;
            let memory = d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(needs.size).memory_type_index(ty), None)?;
            d.bind_image_memory(image, memory, 0)?;
            let range = vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 };
            let view = d.create_image_view(&vk::ImageViewCreateInfo::default().image(image).view_type(vk::ImageViewType::TYPE_2D).format(FORMAT).subresource_range(range), None)?;
            let submitter = lgx_vk::submit::Submitter::new(dev)?;
            let cmd = submitter.begin()?;
            lgx_vk::submit::new_images(d, cmd.cb, [(image, vk::ImageAspectFlags::COLOR)]);
            submitter.submit_wait(cmd)?;

            let module = |code: &[u8]| {
                let words: Vec<u32> = code.chunks_exact(4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect();
                d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None)
            };
            let stage = |stage, module| vk::PipelineShaderStageCreateInfo::default().stage(stage).module(module).name(c"main");
            let stages = [stage(vk::ShaderStageFlags::VERTEX, module(VERTEX)?), stage(vk::ShaderStageFlags::FRAGMENT, module(FRAGMENT)?)];
            let layout = d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default(), None)?;
            let input = vk::PipelineVertexInputStateCreateInfo::default();
            let assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(vk::PrimitiveTopology::TRIANGLE_LIST);
            let area = [vk::Rect2D { offset: vk::Offset2D::default(), extent: vk::Extent2D { width: SIDE, height: SIDE } }];
            let whole = [vk::Viewport { x: 0.0, y: 0.0, width: SIDE as f32, height: SIDE as f32, min_depth: 0.0, max_depth: 1.0 }];
            let view_state = vk::PipelineViewportStateCreateInfo::default().viewports(&whole).scissors(&area);
            let raster = vk::PipelineRasterizationStateCreateInfo::default().polygon_mode(vk::PolygonMode::FILL).cull_mode(vk::CullModeFlags::NONE).line_width(1.0);
            let samples = vk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(vk::SampleCountFlags::TYPE_1);
            let blend = [vk::PipelineColorBlendAttachmentState::default().color_write_mask(vk::ColorComponentFlags::RGBA)];
            let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&blend);
            let formats = [FORMAT];
            let mut rendering = vk::PipelineRenderingCreateInfo::default().color_attachment_formats(&formats);
            let ci = vk::GraphicsPipelineCreateInfo::default()
                .stages(&stages)
                .vertex_input_state(&input)
                .input_assembly_state(&assembly)
                .viewport_state(&view_state)
                .rasterization_state(&raster)
                .multisample_state(&samples)
                .color_blend_state(&blend)
                .layout(layout)
                .push_next(&mut rendering);
            let pipe = d.create_graphics_pipelines(vk::PipelineCache::null(), &[ci], None).map_err(|(_, e)| e)?[0];
            Ok(Canary { view, pipe })
        }
    }

    /// Draws into the image, in GENERAL; what is there does not matter.
    fn draw(&self, d: &ash::Device, cb: vk::CommandBuffer) {
        let area = vk::Rect2D { offset: vk::Offset2D::default(), extent: vk::Extent2D { width: SIDE, height: SIDE } };
        let at = [vk::RenderingAttachmentInfo::default().image_view(self.view).image_layout(vk::ImageLayout::GENERAL).load_op(vk::AttachmentLoadOp::LOAD).store_op(vk::AttachmentStoreOp::STORE)];
        // SAFETY: a recording command buffer of this thread, outside a pass; the objects live for the run.
        unsafe {
            d.cmd_begin_rendering(cb, &vk::RenderingInfo::default().render_area(area).layer_count(1).color_attachments(&at));
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, self.pipe);
            d.cmd_draw(cb, 3, 1, 0, 0);
            d.cmd_end_rendering(cb);
        }
    }
}

impl ListState {
    /// One draw in `cb`, outside a pass, marked `what`; the list's own state goes out again at its next draw.
    pub(super) fn canary(&mut self, cb: vk::CommandBuffer, what: &'static str) {
        if !on() {
            return;
        }
        static MADE: OnceLock<Option<Canary>> = OnceLock::new();
        let Some(host) = crate::host::vk() else { return };
        let made = MADE.get_or_init(|| Canary::new(&host.dev).inspect_err(|e| tracing::error!(error = %e, "lgx: no canary draws")).ok());
        let Some(c) = made else { return };
        c.draw(&host.dev.raw, cb);
        super::trail::past(cb, what);
        self.drew_outside();
    }
}
