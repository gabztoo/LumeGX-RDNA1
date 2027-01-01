//! A program of ours from one picture into another of the same size, before or behind another library's work.

use std::sync::{Arc, Mutex, OnceLock};

use ash::vk;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC};

use crate::host::Host;
use crate::tex::CardImage;
use crate::tex::image::ViewKey;

/// A picture in halves of `extent`, kept in `kept` until another size is asked for. `what`: for the log, as one is made.
pub fn halves(kept: &Mutex<Option<Arc<CardImage>>>, extent: vk::Extent3D, what: &str) -> Result<Arc<CardImage>, &'static str> {
    let mut kept = kept.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(img) = kept.as_ref().filter(|i| i.extent == extent) {
        return Ok(img.clone());
    }
    if let Some(old) = kept.take() {
        // (Lists not yet handed in may name it.)
        super::later(Box::new(move || drop(old)));
    }
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(extent.width),
        Height: extent.height,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let img = CardImage::new(&desc).map_err(|_| "no image for a picture in halves")?;
    tracing::info!(width = extent.width, height = extent.height, "lgx: {what}");
    Ok(kept.insert(img).clone())
}

/// A program that reads the picture at its binding 0 and writes the one at 1 (for the run).
pub struct Pass {
    push: ash::khr::push_descriptor::Device,
    layout: vk::PipelineLayout,
    pipe: vk::Pipeline,
    from: vk::DescriptorType,
}

impl Pass {
    fn new(host: &Host, code: &[u8], from: vk::DescriptorType) -> Result<Pass, vk::Result> {
        let d = &host.dev.raw;
        let code: Vec<u32> = code.chunks_exact(4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect();
        let binds = [from, vk::DescriptorType::STORAGE_IMAGE].map(|ty| vk::DescriptorSetLayoutBinding::default().descriptor_type(ty).descriptor_count(1).stage_flags(vk::ShaderStageFlags::COMPUTE));
        let binds = [binds[0].binding(0), binds[1].binding(1)];
        // SAFETY: a live device; everything named lives through its call. (What a failure leaves stays until the process ends.)
        unsafe {
            let sets = [d.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().flags(vk::DescriptorSetLayoutCreateFlags::PUSH_DESCRIPTOR_KHR).bindings(&binds), None)?];
            let layout = d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&sets), None)?;
            let module = d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None)?;
            let stage = vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::COMPUTE).module(module).name(c"main");
            let made = d.create_compute_pipelines(vk::PipelineCache::null(), &[vk::ComputePipelineCreateInfo::default().stage(stage).layout(layout)], None);
            d.destroy_shader_module(module, None);
            Ok(Pass { push: ash::khr::push_descriptor::Device::new(&host.dev.instance, d), layout, pipe: made.map_err(|(_, e)| e)?[0], from })
        }
    }
}

/// A program and the two pictures it is to run on.
pub struct Work {
    pass: &'static Pass,
    views: [vk::ImageView; 2],
    groups: [u32; 2],
}

impl Work {
    /// `code`, made once into `pass`, from the first picture to the second, each seen in its format (UNDEFINED: its own).
    pub fn new(host: &Host, pass: &'static OnceLock<Option<Pass>>, code: &[u8], pictures: [(&CardImage, vk::Format); 2]) -> Result<Work, &'static str> {
        Self::with(host, pass, code, vk::DescriptorType::STORAGE_IMAGE, pictures)
    }

    /// The same for a program that samples the first picture, which need not be one that programs can write.
    pub fn sampling(host: &Host, pass: &'static OnceLock<Option<Pass>>, code: &[u8], pictures: [(&CardImage, vk::Format); 2]) -> Result<Work, &'static str> {
        Self::with(host, pass, code, vk::DescriptorType::SAMPLED_IMAGE, pictures)
    }

    fn with(host: &Host, pass: &'static OnceLock<Option<Pass>>, code: &[u8], from: vk::DescriptorType, pictures: [(&CardImage, vk::Format); 2]) -> Result<Work, &'static str> {
        let made = || Pass::new(host, code, from).inspect_err(|e| tracing::warn!(error = %e, "lgx: no program for an upscaler's pictures")).ok();
        let pass = pass.get_or_init(made).as_ref().ok_or("no program for its pictures")?;
        let [from, to] = pictures.map(|(img, format)| img.view(ViewKey { format, view_type: vk::ImageViewType::TYPE_2D, mip: 0, mips: 1, layer: 0, layers: 1, depth_only: false, stencil: false }));
        let extent = pictures[1].0.extent;
        Ok(Work { pass, views: [from.ok_or("no view of a picture to read")?, to.ok_or("no view of a picture to write")?], groups: [extent.width, extent.height].map(|n| n.div_ceil(8)) })
    }

    /// Outside a pass, both images in GENERAL. The caller has full barriers before and behind it, and what was bound is gone.
    pub fn record(&self, host: &Host, cb: vk::CommandBuffer) {
        let d = &host.dev.raw;
        let images = self.views.map(|v| [vk::DescriptorImageInfo::default().image_view(v).image_layout(vk::ImageLayout::GENERAL)]);
        let types = [self.pass.from, vk::DescriptorType::STORAGE_IMAGE];
        let writes = [0, 1].map(|i| vk::WriteDescriptorSet::default().dst_binding(i as u32).descriptor_type(types[i]).image_info(&images[i]));
        // SAFETY: a recording command buffer; the program lives for the run, the views as long as their images, which the
        // caller answers for.
        unsafe {
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.pass.pipe);
            self.pass.push.cmd_push_descriptor_set(cb, vk::PipelineBindPoint::COMPUTE, self.pass.layout, 0, &writes);
            d.cmd_dispatch(cb, self.groups[0], self.groups[1], 1);
        }
    }
}
