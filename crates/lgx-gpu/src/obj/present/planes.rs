//! The planes a present has over its first one. The title gives the display its picture and, where its settings ask for
//! an interface of a size of its own, a second plane that all of the interface is drawn into: start videos, title
//! cards, menus, map and HUD. Each covers the whole screen whatever its size; the console's display lays them over each
//! other in their order. A later plane's colours are weighted by its alpha already (interface elements blended into a
//! cleared target): one, one minus alpha.
//!
//! After a change of a program, here: `glslc --target-env=vulkan1.3 -O -o planes.<stage>.spv planes.<stage>` for `vert`
//! and `frag`, and `SOURCES` below. `planes.hlsl`, the same for a compute queue: `dxc -spirv -fspv-target-env=vulkan1.2
//! -fvk-use-dx-layout -O3 -T cs_6_0 -E main -Fo planes.comp.spv planes.hlsl`.

use std::sync::Arc;

use ash::vk;
use lgx_vk::Device;
use lgx_vk::present::Picture;

use crate::tex::image::{CardImage, ViewKey};

const VERTEX: &[u8] = include_bytes!("planes.vert.spv");
const FRAGMENT: &[u8] = include_bytes!("planes.frag.spv");
const COMPUTE: &[u8] = include_bytes!("planes.comp.spv");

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

/// [`Over`] for a compute queue: lays planes over pictures of R8G8B8A8_UNORM, all of sRGB values, from copies of its own, as
/// the title draws the next frame's into its planes meanwhile.
pub(super) struct Beside {
    dev: Arc<Device>,
    push: ash::khr::push_descriptor::Device,
    set: vk::DescriptorSetLayout,
    layout: vk::PipelineLayout,
    sampler: vk::Sampler,
    pipe: vk::Pipeline,
    /// The planes last kept, with the part of each to show.
    kept: Vec<(Arc<Picture>, [f32; 4])>,
}

impl Beside {
    pub(super) fn new(dev: &Arc<Device>) -> Result<Self, vk::Result> {
        use vk::DescriptorType as T;
        let d = &dev.raw;
        let push = ash::khr::push_descriptor::Device::new(&dev.instance, d);
        let mut o = Self { dev: dev.clone(), push, set: Default::default(), layout: Default::default(), sampler: Default::default(), pipe: Default::default(), kept: Vec::new() };
        // SAFETY: plain creation; what is made before an error goes with `o`, the module below.
        unsafe {
            let linear = vk::SamplerCreateInfo::default().mag_filter(vk::Filter::LINEAR).min_filter(vk::Filter::LINEAR);
            let edge = vk::SamplerAddressMode::CLAMP_TO_EDGE;
            o.sampler = d.create_sampler(&linear.address_mode_u(edge).address_mode_v(edge).address_mode_w(edge), None)?;
            let one = |at, ty| vk::DescriptorSetLayoutBinding::default().binding(at).descriptor_type(ty).descriptor_count(1).stage_flags(vk::ShaderStageFlags::COMPUTE);
            let binds = [one(0, T::COMBINED_IMAGE_SAMPLER), one(1, T::STORAGE_IMAGE)];
            o.set = d.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().flags(vk::DescriptorSetLayoutCreateFlags::PUSH_DESCRIPTOR_KHR).bindings(&binds), None)?;
            let (sets, range) = ([o.set], [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::COMPUTE).size(32)]);
            o.layout = d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&sets).push_constant_ranges(&range), None)?;
            let words: Vec<u32> = COMPUTE.chunks_exact(4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect();
            let module = d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None)?;
            let stage = vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::COMPUTE).module(module).name(c"main");
            let made = d.create_compute_pipelines(vk::PipelineCache::null(), &[vk::ComputePipelineCreateInfo::default().stage(stage).layout(o.layout)], None);
            d.destroy_shader_module(module, None);
            o.pipe = made.map_err(|(_, e)| e)?[0];
        }
        Ok(o)
    }

    /// Whether `planes` can be laid over from here: nothing in them is to be converted.
    pub(super) fn takes(planes: &[Shown]) -> bool {
        planes.iter().all(|p| !p.2 && matches!(read_in(p.0.format), vk::Format::R8G8B8A8_UNORM | vk::Format::B8G8R8A8_UNORM | vk::Format::A2B10G10R10_UNORM_PACK32 | vk::Format::R16G16B16A16_SFLOAT))
    }

    /// Copies `planes` (GENERAL, between full barriers) in the title's queue. The card is done with those kept before.
    pub(super) fn keep(&mut self, cb: vk::CommandBuffer, planes: &[Shown]) -> lgx_vk::Result<()> {
        use vk::{AccessFlags2 as A, ImageLayout as L, PipelineStageFlags2 as S};
        let d = &self.dev.raw;
        let colour = vk::ImageAspectFlags::COLOR;
        if self.kept.len() > planes.len() {
            let old = self.kept.split_off(planes.len());
            crate::rec::foreign::later(Box::new(move || drop(old)));
        }
        for (i, plane) in planes.iter().enumerate() {
            let (format, size) = (read_in(plane.0.format), vk::Extent2D { width: plane.0.extent.width, height: plane.0.extent.height });
            if !self.kept.get(i).is_some_and(|k| k.0.is(format, size)) {
                let made = (Arc::new(Picture::new(&self.dev, format, size)?), [0.0; 4]);
                if i < self.kept.len() {
                    let old = std::mem::replace(&mut self.kept[i], made);
                    crate::rec::foreign::later(Box::new(move || drop(old)));
                } else {
                    self.kept.push(made);
                }
            }
            let (to, shown) = &mut self.kept[i];
            *shown = part(plane);
            let layers = vk::ImageSubresourceLayers { aspect_mask: colour, mip_level: 0, base_array_layer: 0, layer_count: 1 };
            let copy = vk::ImageCopy { src_subresource: layers, dst_subresource: layers, extent: vk::Extent3D { width: size.width, height: size.height, depth: 1 }, ..Default::default() };
            let (dst, read) = ((L::TRANSFER_DST_OPTIMAL, S::ALL_TRANSFER, A::TRANSFER_WRITE), (L::GENERAL, S::ALL_COMMANDS, A::MEMORY_READ));
            lgx_vk::submit::image_barrier(d, cb, to.image, colour, (L::UNDEFINED, S::ALL_COMMANDS, A::NONE), dst);
            // SAFETY: a command buffer being recorded; the title's image lives as long as the present's own.
            unsafe { d.cmd_copy_image(cb, plane.0.image, L::GENERAL, to.image, L::TRANSFER_DST_OPTIMAL, &[copy]) };
            lgx_vk::submit::image_barrier(d, cb, to.image, colour, dst, read);
        }
        Ok(())
    }

    /// Lays the planes kept over `picture` (GENERAL, written before by programs).
    pub(super) fn record(&self, cb: vk::CommandBuffer, picture: &Picture) {
        use vk::{AccessFlags2 as A, PipelineStageFlags2 as S};
        let d = &self.dev.raw;
        let (w, h) = (picture.extent.width, picture.extent.height);
        for (plane, [l, t, r, b]) in &self.kept {
            let written = A::SHADER_STORAGE_READ | A::SHADER_STORAGE_WRITE;
            lgx_vk::submit::barrier(d, cb, S::COMPUTE_SHADER, A::SHADER_STORAGE_WRITE, S::COMPUTE_SHADER, written);
            let from = [vk::DescriptorImageInfo::default().sampler(self.sampler).image_view(plane.view).image_layout(vk::ImageLayout::GENERAL)];
            let to = [vk::DescriptorImageInfo::default().image_view(picture.view).image_layout(vk::ImageLayout::GENERAL)];
            let write = |at, ty| vk::WriteDescriptorSet::default().dst_binding(at).descriptor_type(ty);
            let writes = [write(0, vk::DescriptorType::COMBINED_IMAGE_SAMPLER).image_info(&from), write(1, vk::DescriptorType::STORAGE_IMAGE).image_info(&to)];
            let mut words = [*l, *t, *r, *b, (r - l) / w as f32, (b - t) / h as f32].map(f32::to_ne_bytes).as_flattened().to_vec();
            words.extend([w, h].map(u32::to_ne_bytes).as_flattened());
            // SAFETY: a command buffer being recorded; the objects are ours and live past it.
            unsafe {
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.pipe);
                self.push.cmd_push_descriptor_set(cb, vk::PipelineBindPoint::COMPUTE, self.layout, 0, &writes);
                d.cmd_push_constants(cb, self.layout, vk::ShaderStageFlags::COMPUTE, 0, &words);
                d.cmd_dispatch(cb, w.div_ceil(8), h.div_ceil(8), 1);
            }
        }
    }
}

impl Drop for Beside {
    /// (Only with the presenter: the card is idle.)
    fn drop(&mut self) {
        let d = &self.dev.raw;
        // SAFETY: as for [`Over`].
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
        const COMPUTE_SOURCE: u64 = 0x4a9c_2072_a34f_213b;
        let src = include_str!("planes.hlsl").replace("\r\n", "\n");
        assert_eq!(lgx_vk::pipeline::fnv(&[src.as_bytes()]), COMPUTE_SOURCE, "compile it again (the head says how), then set COMPUTE_SOURCE");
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

    /// The compute queue's program gives what the drawing gives, for planes smaller and larger than the picture.
    #[test]
    fn beside_the_titles_work_a_plane_looks_the_same() {
        use vk::{AccessFlags2 as A, ImageLayout as L, PipelineStageFlags2 as S};
        let Some(host) = crate::host::vk() else { return println!("skipped: no Vulkan card") };
        let dev = &host.dev;
        let (colour, size) = (vk::ImageAspectFlags::COLOR, vk::Extent2D { width: 96, height: 64 });
        for (w, h) in [(96u32, 64u32), (48, 40), (250, 170)] {
            let plane = CardImage::streamed(&D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D, Width: w.into(), Height: h, DepthOrArraySize: 1, MipLevels: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, ..Default::default()
            }).unwrap();
            let mut up = HostBuffer::new(dev, u64::from(w * h) * 4, vk::BufferUsageFlags::TRANSFER_SRC, false).unwrap();
            for (i, px) in up.bytes_mut().chunks_exact_mut(4).take((w * h) as usize).enumerate() {
                let (x, y) = (i as u32 % w, i as u32 / w);
                let a = if x / 7 % 3 == 0 { 0 } else { (x * 5 + y * 3) % 256 };
                px.copy_from_slice(&[a * (x % 9) / 8, a * (y % 5) / 4, a / 2, a].map(|v| v as u8));
            }
            let shown = [(plane.clone(), None, false)];
            let pictures = [0, 1].map(|_| Picture::new(dev, vk::Format::R8G8B8A8_UNORM, size).unwrap());
            let reads = [0, 1].map(|_| HostBuffer::new(dev, 96 * 64 * 4, vk::BufferUsageFlags::TRANSFER_DST, false).unwrap());
            let (over, mut beside) = (Over::new(dev, vk::Format::R8G8B8A8_UNORM).unwrap(), Beside::new(dev).unwrap());
            assert!(Beside::takes(&shown));
            let submit = Submitter::new(dev).unwrap();
            let cmd = submit.begin().unwrap();
            let none = (L::UNDEFINED, S::ALL_COMMANDS, A::NONE);
            let general = (L::GENERAL, S::ALL_COMMANDS, A::MEMORY_READ | A::MEMORY_WRITE);
            let target = (L::COLOR_ATTACHMENT_OPTIMAL, S::COLOR_ATTACHMENT_OUTPUT, A::COLOR_ATTACHMENT_READ | A::COLOR_ATTACHMENT_WRITE);
            let range = vk::ImageSubresourceRange { aspect_mask: colour, level_count: 1, layer_count: 1, ..Default::default() };
            let all = |w, h| vk::BufferImageCopy::default().image_subresource(vk::ImageSubresourceLayers::default().aspect_mask(colour).layer_count(1)).image_extent(vk::Extent3D { width: w, height: h, depth: 1 });
            image_barrier(&dev.raw, cmd.cb, plane.image, colour, none, general);
            // SAFETY: images and buffers of this test, of the sizes named, alive until the card is done.
            unsafe {
                dev.raw.cmd_copy_buffer_to_image(cmd.cb, up.buffer, plane.image, L::GENERAL, &[all(w, h)]);
                for p in &pictures {
                    image_barrier(&dev.raw, cmd.cb, p.image, colour, none, general);
                    dev.raw.cmd_clear_color_image(cmd.cb, p.image, L::GENERAL, &vk::ClearColorValue { float32: [0.3, 0.6, 0.9, 1.0] }, &[range]);
                }
            }
            image_barrier(&dev.raw, cmd.cb, plane.image, colour, general, general);
            image_barrier(&dev.raw, cmd.cb, pictures[0].image, colour, general, target);
            over.record(cmd.cb, pictures[0].view, size, &shown, false, 150.0, false);
            image_barrier(&dev.raw, cmd.cb, pictures[0].image, colour, target, general);
            beside.keep(cmd.cb, &shown).unwrap();
            image_barrier(&dev.raw, cmd.cb, pictures[1].image, colour, general, general);
            beside.record(cmd.cb, &pictures[1]);
            for (p, read) in pictures.iter().zip(&reads) {
                image_barrier(&dev.raw, cmd.cb, p.image, colour, general, general);
                // SAFETY: as above.
                unsafe { dev.raw.cmd_copy_image_to_buffer(cmd.cb, p.image, L::GENERAL, read.buffer, &[all(96, 64)]) };
            }
            submit.submit_wait(cmd).unwrap();
            let bytes = reads.each_ref().map(|r| &r.bytes()[..96 * 64 * 4]);
            let off = bytes[0].iter().zip(bytes[1]).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            let changed = bytes[1].chunks_exact(4).filter(|px| *px != &bytes[1][..4]).count();
            println!("{w}x{h}: at most {off} of 255 apart, {changed} of 6144 pixels changed");
            assert!(off <= 1 && changed > 2000, "{w}x{h}: {off}, {changed}");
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
