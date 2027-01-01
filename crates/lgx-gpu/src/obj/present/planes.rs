//! The planes a present has over its first one. The title gives the display its picture and, where its settings ask for
//! an interface of a size of its own, a second plane that all of the interface is drawn into: start videos, title
//! cards, menus, map and HUD. Each covers the whole screen whatever its size; the console's display lays them over each
//! other in their order. A later plane's colours are weighted by its alpha already (interface elements blended into a
//! cleared target): one, one minus alpha.
//!
//! After a change of a program, here: `glslc --target-env=vulkan1.3 -O -o planes.<stage>.spv planes.<stage>` for `vert`
//! and `frag`, and `SOURCES` below.

use std::sync::Arc;

use ash::vk;
use lgx_vk::Device;

use crate::tex::image::{CardImage, ViewKey};

const VERTEX: &[u8] = include_bytes!("planes.vert.spv");
const FRAGMENT: &[u8] = include_bytes!("planes.frag.spv");

/// A title texture handed to the display, the part of it to show (none: all), and whether its values are PQ in BT.2020
/// (the present said so), not sRGB.
pub(super) type Shown = (Arc<CardImage>, Option<[i32; 4]>, bool);

/// How the shader converts a plane's colours (planes.frag, `way`).
pub(super) const AS_IS: u32 = 0;
const SRGB_TO_PQ: u32 = 1;
const PQ_TO_SRGB: u32 = 2;
/// Nothing lies under the plane.
const BASE: u32 = 4;

/// For a plane that is `pq`, into a picture that is `hdr10`.
pub(super) fn way(pq: bool, hdr10: bool) -> u32 {
    match (pq, hdr10) {
        (false, true) => SRGB_TO_PQ,
        (true, false) => PQ_TO_SRGB,
        _ => AS_IS,
    }
}

/// The part of `plane` to show, inside it.
fn part((image, rect, _): &Shown) -> [f32; 4] {
    let (w, h) = (image.extent.width as i32, image.extent.height as i32);
    let [l, t, r, b] = rect.unwrap_or([0, 0, w, h]);
    let (l, t) = (l.clamp(0, w - 1), t.clamp(0, h - 1));
    [l, t, r.clamp(l + 1, w), b.clamp(t + 1, h)].map(|v| v as f32)
}

/// The format a plane is read in: its values as they are, as the display takes them.
fn read_in(format: vk::Format) -> vk::Format {
    match format {
        vk::Format::R8G8B8A8_SRGB => vk::Format::R8G8B8A8_UNORM,
        vk::Format::B8G8R8A8_SRGB => vk::Format::B8G8R8A8_UNORM,
        f => f,
    }
}

/// Draws planes over a picture, for pictures of one format.
pub(super) struct Over {
    dev: Arc<Device>,
    push: ash::khr::push_descriptor::Device,
    pub(super) format: vk::Format,
    set: vk::DescriptorSetLayout,
    layout: vk::PipelineLayout,
    sampler: vk::Sampler,
    pipe: vk::Pipeline,
}

impl Over {
    pub(super) fn new(dev: &Arc<Device>, format: vk::Format) -> Result<Self, vk::Result> {
        let d = &dev.raw;
        let push = ash::khr::push_descriptor::Device::new(&dev.instance, d);
        let mut o = Self { dev: dev.clone(), push, format, set: Default::default(), layout: Default::default(), sampler: Default::default(), pipe: Default::default() };
        // SAFETY: plain creation; what is made before an error goes with `o`, the modules below.
        unsafe {
            let linear = vk::SamplerCreateInfo::default().mag_filter(vk::Filter::LINEAR).min_filter(vk::Filter::LINEAR);
            let edge = vk::SamplerAddressMode::CLAMP_TO_EDGE;
            o.sampler = d.create_sampler(&linear.address_mode_u(edge).address_mode_v(edge).address_mode_w(edge), None)?;
            let bind = [vk::DescriptorSetLayoutBinding::default().descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER).descriptor_count(1).stage_flags(vk::ShaderStageFlags::FRAGMENT)];
            o.set = d.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().flags(vk::DescriptorSetLayoutCreateFlags::PUSH_DESCRIPTOR_KHR).bindings(&bind), None)?;
            let (sets, range) = ([o.set], [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::FRAGMENT).size(32)]);
            o.layout = d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&sets).push_constant_ranges(&range), None)?;
            let module = |code: &[u8]| {
                let words: Vec<u32> = code.chunks_exact(4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect();
                d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None)
            };
            let vertex = module(VERTEX)?;
            let made = module(FRAGMENT).and_then(|fragment| {
                let made = o.pipeline(vertex, fragment);
                d.destroy_shader_module(fragment, None);
                made
            });
            d.destroy_shader_module(vertex, None);
            o.pipe = made?;
        }
        Ok(o)
    }

    /// # Safety
    /// Live modules of the two programs.
    unsafe fn pipeline(&self, vertex: vk::ShaderModule, fragment: vk::ShaderModule) -> Result<vk::Pipeline, vk::Result> {
        let stage = |stage, module| vk::PipelineShaderStageCreateInfo::default().stage(stage).module(module).name(c"main");
        let stages = [stage(vk::ShaderStageFlags::VERTEX, vertex), stage(vk::ShaderStageFlags::FRAGMENT, fragment)];
        let input = vk::PipelineVertexInputStateCreateInfo::default();
        let assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(vk::PrimitiveTopology::TRIANGLE_LIST);
        let view = vk::PipelineViewportStateCreateInfo::default().viewport_count(1).scissor_count(1);
        let raster = vk::PipelineRasterizationStateCreateInfo::default().polygon_mode(vk::PolygonMode::FILL).cull_mode(vk::CullModeFlags::NONE).line_width(1.0);
        let samples = vk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(vk::SampleCountFlags::TYPE_1);
        let (one, rest) = (vk::BlendFactor::ONE, vk::BlendFactor::ONE_MINUS_SRC_ALPHA);
        let blend = [vk::PipelineColorBlendAttachmentState::default()
            .blend_enable(true)
            .src_color_blend_factor(one)
            .dst_color_blend_factor(rest)
            .src_alpha_blend_factor(one)
            .dst_alpha_blend_factor(rest)
            .color_write_mask(vk::ColorComponentFlags::RGBA)];
        let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&blend);
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&[vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR]);
        let formats = [self.format];
        let mut rendering = vk::PipelineRenderingCreateInfo::default().color_attachment_formats(&formats);
        let ci = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&input)
            .input_assembly_state(&assembly)
            .viewport_state(&view)
            .rasterization_state(&raster)
            .multisample_state(&samples)
            .color_blend_state(&blend)
            .dynamic_state(&dynamic)
            .layout(self.layout)
            .push_next(&mut rendering);
        // SAFETY: as the caller says; everything named lives through the call.
        unsafe { self.dev.raw.create_graphics_pipelines(vk::PipelineCache::null(), &[ci], None) }.map(|p| p[0]).map_err(|(_, e)| e)
    }

    /// Draws `planes` (GENERAL, readable by fragment programs) in their order over all of the picture `to`, which is a
    /// colour attachment in `COLOR_ATTACHMENT_OPTIMAL`. `hdr10`: the picture is PQ, with SDR white at `white` nits.
    /// `base`: nothing is in the picture yet, and the first plane replaces it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn record(&self, cb: vk::CommandBuffer, to: vk::ImageView, extent: vk::Extent2D, planes: &[Shown], hdr10: bool, white: f32, base: bool) {
        let d = &self.dev.raw;
        let area = vk::Rect2D { offset: vk::Offset2D::default(), extent };
        let (w, h) = (extent.width as f32, extent.height as f32);
        let at = [vk::RenderingAttachmentInfo::default().image_view(to).image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL).load_op(vk::AttachmentLoadOp::LOAD).store_op(vk::AttachmentStoreOp::STORE)];
        // SAFETY: a command buffer being recorded; the objects are ours and live past it (`Drop`), the planes' images
        // as long as the present's own.
        unsafe {
            d.cmd_begin_rendering(cb, &vk::RenderingInfo::default().render_area(area).layer_count(1).color_attachments(&at));
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, self.pipe);
            d.cmd_set_viewport(cb, 0, &[vk::Viewport { x: 0.0, y: 0.0, width: w, height: h, min_depth: 0.0, max_depth: 1.0 }]);
            d.cmd_set_scissor(cb, 0, &[area]);
            for (i, plane) in planes.iter().enumerate() {
                let image = &plane.0;
                let key = ViewKey { format: read_in(image.format), view_type: vk::ImageViewType::TYPE_2D, mip: 0, mips: 1, layer: 0, layers: 1, depth_only: false, stencil: false };
                let Some(view) = image.view(key) else {
                    crate::obj::once!(warn, format = ?image.format, "lgx: a plane of a present that cannot be read; it is not shown");
                    continue;
                };
                let info = [vk::DescriptorImageInfo::default().sampler(self.sampler).image_view(view).image_layout(vk::ImageLayout::GENERAL)];
                let write = [vk::WriteDescriptorSet::default().descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER).image_info(&info)];
                self.push.cmd_push_descriptor_set(cb, vk::PipelineBindPoint::GRAPHICS, self.layout, 0, &write);
                let [l, t, r, b] = part(plane);
                let how = way(plane.2, hdr10) | if base && i == 0 { BASE } else { 0 };
                let words = [l, t, r, b, (r - l) / w, (b - t) / h].map(f32::to_ne_bytes);
                let mut words = words.as_flattened().to_vec();
                words.extend(how.to_ne_bytes());
                words.extend(white.to_ne_bytes());
                d.cmd_push_constants(cb, self.layout, vk::ShaderStageFlags::FRAGMENT, 0, &words);
                d.cmd_draw(cb, 3, 1, 0, 0);
            }
            d.cmd_end_rendering(cb);
        }
    }
}

impl Drop for Over {
    /// (Only with the presenter, or for a swapchain of another format: the card is idle in both.)
    fn drop(&mut self) {
        let d = &self.dev.raw;
        // SAFETY: made by `new`, null where it failed; no work of the card uses them any more.
        unsafe {
            d.destroy_pipeline(self.pipe, None);
            d.destroy_pipeline_layout(self.layout, None);
            d.destroy_descriptor_set_layout(self.set, None);
            d.destroy_sampler(self.sampler, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use lgx_vk::HostBuffer;
    use lgx_vk::submit::{Submitter, image_barrier};
    use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

    use super::*;

    #[test]
    fn the_compiled_programs_are_the_sources() {
        const SOURCES: u64 = 0x9fb8_377d_c6d3_b2c0;
        let src = [include_str!("planes.vert"), include_str!("planes.frag")].map(|s| s.replace("\r\n", "\n"));
        assert_eq!(lgx_vk::pipeline::fnv(&[src[0].as_bytes(), src[1].as_bytes()]), SOURCES, "compile the programs again (the head says how), then set SOURCES");
    }

    /// A plane of half the picture's size, and one of twice its size, over a grey picture: opaque, half covering and
    /// empty texels.
    #[test]
    fn a_plane_is_laid_over_all_of_the_picture_by_its_alpha() {
        use vk::{AccessFlags2 as A, ImageLayout as L, PipelineStageFlags2 as S};
        let Some(host) = crate::host::vk() else { return println!("skipped: no Vulkan card") };
        let dev = &host.dev;
        let colour = vk::ImageAspectFlags::COLOR;
        let make = |side: u32, format| {
            CardImage::streamed(&D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: side.into(),
                Height: side,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                ..Default::default()
            })
            .unwrap()
        };
        let all = vk::BufferImageCopy::default().image_subresource(vk::ImageSubresourceLayers::default().aspect_mask(colour).layer_count(1));
        let cube = |side| vk::Extent3D { width: side, height: side, depth: 1 };
        for side in [32u32, 128] {
            let (picture, plane) = (make(64, DXGI_FORMAT_B8G8R8A8_UNORM), make(side, DXGI_FORMAT_R8G8B8A8_UNORM));
            let mut up = HostBuffer::new(dev, u64::from(side * side) * 4, vk::BufferUsageFlags::TRANSFER_SRC, false).unwrap();
            // Left half: opaque red above, half covering blue below. Right half: empty.
            for (i, px) in up.bytes_mut().chunks_exact_mut(4).take((side * side) as usize).enumerate() {
                let (x, y) = (i as u32 % side, i as u32 / side);
                px.copy_from_slice(&if x >= side / 2 { [0; 4] } else if y < side / 2 { [255, 0, 0, 255] } else { [0, 0, 128, 128] });
            }
            let read = HostBuffer::new(dev, 64 * 64 * 4, vk::BufferUsageFlags::TRANSFER_DST, false).unwrap();
            let over = Over::new(dev, picture.format).unwrap();
            let submit = Submitter::new(dev).unwrap();
            let cmd = submit.begin().unwrap();
            let none = (L::UNDEFINED, S::ALL_COMMANDS, A::NONE);
            let general = (L::GENERAL, S::ALL_COMMANDS, A::MEMORY_READ | A::MEMORY_WRITE);
            let target = (L::COLOR_ATTACHMENT_OPTIMAL, S::COLOR_ATTACHMENT_OUTPUT, A::COLOR_ATTACHMENT_READ | A::COLOR_ATTACHMENT_WRITE);
            let whole = vk::ImageSubresourceRange { aspect_mask: colour, level_count: 1, layer_count: 1, ..Default::default() };
            let key = ViewKey { format: picture.format, view_type: vk::ImageViewType::TYPE_2D, mip: 0, mips: 1, layer: 0, layers: 1, depth_only: false, stencil: false };
            image_barrier(&dev.raw, cmd.cb, picture.image, colour, none, general);
            image_barrier(&dev.raw, cmd.cb, plane.image, colour, none, general);
            // SAFETY: images and buffers of this test, of the sizes named, alive until the card is done.
            unsafe {
                dev.raw.cmd_clear_color_image(cmd.cb, picture.image, L::GENERAL, &vk::ClearColorValue { float32: [0.4, 0.4, 0.4, 1.0] }, &[whole]);
                dev.raw.cmd_copy_buffer_to_image(cmd.cb, up.buffer, plane.image, L::GENERAL, &[all.image_extent(cube(side))]);
            }
            image_barrier(&dev.raw, cmd.cb, plane.image, colour, general, general);
            image_barrier(&dev.raw, cmd.cb, picture.image, colour, general, target);
            over.record(cmd.cb, picture.view(key).unwrap(), vk::Extent2D { width: 64, height: 64 }, &[(plane.clone(), None, false)], false, 150.0, false);
            image_barrier(&dev.raw, cmd.cb, picture.image, colour, target, general);
            // SAFETY: as above.
            unsafe { dev.raw.cmd_copy_image_to_buffer(cmd.cb, picture.image, L::GENERAL, read.buffer, &[all.image_extent(cube(64))]) };
            submit.submit_wait(cmd).unwrap();
            let px = |x: usize, y: usize| <[u8; 4]>::try_from(&read.bytes()[(y * 64 + x) * 4..][..4]).unwrap();
            // (Blue, green, red, alpha.)
            assert_eq!([px(0, 0), px(29, 29)], [[0, 0, 255, 255]; 2], "opaque, {side}");
            assert_eq!([px(34, 0), px(63, 63)], [[102, 102, 102, 255]; 2], "empty, {side}");
            let half = px(8, 50);
            assert!(half[0].abs_diff(179) <= 1 && half[1].abs_diff(51) <= 1 && half[2].abs_diff(51) <= 1, "{half:?}, {side}");
        }
    }

    #[test]
    fn a_plane_is_converted_only_between_sdr_and_pq() {
        assert_eq!([way(false, false), way(true, true), way(false, true), way(true, false)], [AS_IS, AS_IS, SRGB_TO_PQ, PQ_TO_SRGB]);
    }

    #[test]
    fn the_part_shown_lies_in_the_plane() {
        if crate::host::vk().is_none() {
            return println!("skipped: no Vulkan card");
        }
        let image = CardImage::streamed(&D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 64,
            Height: 32,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        })
        .unwrap();
        let of = |rect| part(&(image.clone(), rect, false));
        assert_eq!(of(None), [0.0, 0.0, 64.0, 32.0]);
        assert_eq!(of(Some([8, 4, 40, 99])), [8.0, 4.0, 40.0, 32.0]);
        assert_eq!(of(Some([0; 4])), [0.0, 0.0, 1.0, 1.0]);
    }
}
