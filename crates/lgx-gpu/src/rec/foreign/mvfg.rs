//! Runs MVFG's passes (`larp_gpu::mvfg_vulkan`, which says what they are) in a present: the programs, the textures and the
//! buffer they share, and the frame before's picture, depth and motion vectors, kept in textures of our own.

use std::sync::{Arc, OnceLock};

use ash::vk::{self, Handle};
use lgx_vk::{Device, HostBuffer};

use super::{Texture, Viewed};

/// The constants' bytes.
pub const CONSTANTS: usize = 244;
/// The most dispatches of one frame, and the frames whose constants are kept: more than the card is ever behind.
const DISPATCHES: u64 = 128;
const FRAMES: u64 = 16;
/// From one dispatch's constants to the next: a multiple of every card's `minUniformBufferOffsetAlignment`.
const STEP: u64 = 256;

/// The programs' bindings (`mvfg/compile.sh`): the textures read from 16 on, those written from 32 on.
const READ: u32 = 16;
const DILATED: u32 = 32;
const KEYS: u32 = 33;
const LEVELS: u32 = 34;
const OUTPUT: u32 = 41;
const SAMPLER: u32 = 64;

/// One dispatch, with the output it goes with.
pub struct Work<'a> {
    pub pass: usize,
    pub picture: usize,
    pub constants: &'a [u32; CONSTANTS / 4],
    pub groups: [u32; 2],
}

struct Programs {
    push: ash::khr::push_descriptor::Device,
    layout: vk::PipelineLayout,
    pipes: Vec<vk::Pipeline>,
}

/// Made once, for the run.
static PROGRAMS: OnceLock<Result<Programs, String>> = OnceLock::new();

impl Programs {
    fn new(dev: &Device, codes: &[&[u8]], levels: u32) -> Result<Programs, vk::Result> {
        use vk::DescriptorType as T;
        let d = &dev.raw;
        let linear = vk::SamplerCreateInfo::default().mag_filter(vk::Filter::LINEAR).min_filter(vk::Filter::LINEAR);
        let edge = vk::SamplerAddressMode::CLAMP_TO_EDGE;
        // SAFETY: a live device; everything named lives through its call. (What a failure leaves stays until the process ends.)
        unsafe {
            let sampler = [d.create_sampler(&linear.address_mode_u(edge).address_mode_v(edge).address_mode_w(edge), None)?];
            let one = |at, ty| vk::DescriptorSetLayoutBinding::default().binding(at).descriptor_type(ty).descriptor_count(1).stage_flags(vk::ShaderStageFlags::COMPUTE);
            let mut binds = vec![one(0, T::UNIFORM_BUFFER), one(DILATED, T::STORAGE_IMAGE), one(KEYS, T::STORAGE_TEXEL_BUFFER), one(LEVELS, T::STORAGE_IMAGE).descriptor_count(levels), one(OUTPUT, T::STORAGE_IMAGE), one(SAMPLER, T::SAMPLER).immutable_samplers(&sampler)];
            binds.extend((0..7).map(|i| one(READ + i, T::SAMPLED_IMAGE)));
            let sets = [d.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().flags(vk::DescriptorSetLayoutCreateFlags::PUSH_DESCRIPTOR_KHR).bindings(&binds), None)?];
            let layout = d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&sets), None)?;
            let pipe = |code: &[u8]| {
                let code: Vec<u32> = code.chunks_exact(4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect();
                let module = d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None)?;
                let stage = vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::COMPUTE).module(module).name(c"main");
                let made = d.create_compute_pipelines(vk::PipelineCache::null(), &[vk::ComputePipelineCreateInfo::default().stage(stage).layout(layout)], None);
                d.destroy_shader_module(module, None);
                made.map(|p| p[0]).map_err(|(_, e)| e)
            };
            // (The longest sets the time, not the sum.)
            let pipes = std::thread::scope(|s| {
                let running: Vec<_> = codes.iter().map(|code| s.spawn(|| pipe(code))).collect();
                running.into_iter().map(|t| t.join().unwrap_or(Err(vk::Result::ERROR_UNKNOWN))).collect::<Result<_, _>>()
            })?;
            Ok(Programs { push: ash::khr::push_descriptor::Device::new(&dev.instance, d), layout, pipes })
        }
    }
}

/// A texture of ours in card memory.
struct Own {
    dev: Arc<Device>,
    image: vk::Image,
    memory: vk::DeviceMemory,
    view: vk::ImageView,
    format: vk::Format,
    extent: [u32; 2],
    aspect: vk::ImageAspectFlags,
}

impl Own {
    fn new(dev: &Arc<Device>, format: vk::Format, extent: [u32; 2], depth: bool, usage: vk::ImageUsageFlags) -> Result<Own, lgx_vk::Error> {
        let d = &dev.raw;
        let aspect = if depth { vk::ImageAspectFlags::DEPTH } else { vk::ImageAspectFlags::COLOR };
        let mut own = Own { dev: dev.clone(), image: vk::Image::null(), memory: vk::DeviceMemory::null(), view: vk::ImageView::null(), format, extent, aspect };
        let size = vk::Extent3D { width: extent[0], height: extent[1], depth: 1 };
        let mut ci = vk::ImageCreateInfo::default().image_type(vk::ImageType::TYPE_2D).format(format).extent(size).mip_levels(1).array_layers(1).samples(vk::SampleCountFlags::TYPE_1).usage(usage);
        let families: Vec<u32> = std::iter::once(dev.gfx.family).chain(dev.makes.as_ref().map(|q| q.family)).collect();
        if families.len() > 1 {
            ci = ci.sharing_mode(vk::SharingMode::CONCURRENT).queue_family_indices(&families);
        }
        // SAFETY: a live device; what was made before a failure goes with `own`.
        unsafe {
            own.image = d.create_image(&ci, None)?;
            let req = d.get_image_memory_requirements(own.image);
            let ty = dev.mem_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL).ok_or(lgx_vk::Error::NoMemoryType)?;
            let info = vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(ty);
            own.memory = lgx_vk::ledger::allocate(d, &dev.mem_props, &info, lgx_vk::ledger::Owner::Images)?;
            d.bind_image_memory(own.image, own.memory, 0)?;
            let range = vk::ImageSubresourceRange { aspect_mask: aspect, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 };
            own.view = d.create_image_view(&vk::ImageViewCreateInfo::default().image(own.image).view_type(vk::ImageViewType::TYPE_2D).format(format).subresource_range(range), None)?;
        }
        Ok(own)
    }

    fn like(dev: &Arc<Device>, t: &Texture) -> Result<Own, lgx_vk::Error> {
        Own::new(dev, vk::Format::from_raw(t.format), t.extent, t.depth, vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST)
    }

    fn fits(&self, t: &Texture) -> bool {
        (self.format.as_raw(), self.extent) == (t.format, t.extent)
    }
}

impl Drop for Own {
    fn drop(&mut self) {
        // SAFETY: ours, and the card is done with them (the engine's owner's word).
        unsafe {
            self.dev.raw.destroy_image_view(self.view, None);
            self.dev.raw.destroy_image(self.image, None);
            if self.memory != vk::DeviceMemory::null() {
                lgx_vk::ledger::free(&self.dev.raw, self.memory);
            }
        }
    }
}

/// The nearest texel for each place, which the passes write at random: in card memory also where the PC cannot map it.
struct Keys {
    dev: Arc<Device>,
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    view: vk::BufferView,
}

impl Keys {
    fn new(dev: &Arc<Device>, bytes: u64) -> Result<Keys, lgx_vk::Error> {
        let d = &dev.raw;
        let mut keys = Keys { dev: dev.clone(), buffer: vk::Buffer::null(), memory: vk::DeviceMemory::null(), view: vk::BufferView::null() };
        // SAFETY: a live device; what was made before a failure goes with `keys`.
        unsafe {
            let families: Vec<u32> = std::iter::once(dev.gfx.family).chain(dev.makes.as_ref().map(|q| q.family)).collect();
            let mut ci = vk::BufferCreateInfo::default().size(bytes).usage(vk::BufferUsageFlags::STORAGE_TEXEL_BUFFER);
            if families.len() > 1 {
                ci = ci.sharing_mode(vk::SharingMode::CONCURRENT).queue_family_indices(&families);
            }
            keys.buffer = d.create_buffer(&ci, None)?;
            let req = d.get_buffer_memory_requirements(keys.buffer);
            let ty = dev.mem_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL).ok_or(lgx_vk::Error::NoMemoryType)?;
            let info = vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(ty);
            keys.memory = lgx_vk::ledger::allocate(d, &dev.mem_props, &info, lgx_vk::ledger::Owner::Buffers)?;
            d.bind_buffer_memory(keys.buffer, keys.memory, 0)?;
            keys.view = d.create_buffer_view(&vk::BufferViewCreateInfo::default().buffer(keys.buffer).format(vk::Format::R32_UINT).range(bytes), None)?;
        }
        Ok(keys)
    }
}

impl Drop for Keys {
    fn drop(&mut self) {
        // SAFETY: as for [`Own`].
        unsafe {
            self.dev.raw.destroy_buffer_view(self.view, None);
            self.dev.raw.destroy_buffer(self.buffer, None);
            if self.memory != vk::DeviceMemory::null() {
                lgx_vk::ledger::free(&self.dev.raw, self.memory);
            }
        }
    }
}

/// What a generation reads and writes, all in the GENERAL layout.
pub struct Given<'a> {
    pub depth: &'a Viewed,
    pub vectors: &'a Viewed,
    pub picture: &'a Viewed,
    pub outputs: &'a [Viewed],
}

/// For pictures of one size and format. Let go once the card is done with what it recorded.
pub struct Engine {
    dev: Arc<Device>,
    /// The dilated motion, and the levels.
    dilated: Own,
    levels: Vec<Own>,
    keys: Keys,
    constants: HostBuffer,
    /// The picture, the depth and the motion vectors of the frame before; with the passes on a queue beside the title's,
    /// this one's too, at `at`.
    kept: Vec<[Own; 3]>,
    at: usize,
    /// Frames recorded so far.
    frames: u64,
    /// The passes' own textures, and those of the frame before, are in their layout.
    begun: [bool; 2],
}

// SAFETY: Vulkan handles and mapped memory, used by the one thread that has it.
unsafe impl Send for Engine {}

impl Engine {
    /// `levels`: the sizes of the levels, the first also that of the dilated motion; `keys`: the 32-bit words of the buffer.
    pub fn make(dev: &Arc<Device>, codes: &[&[u8]], levels: &[[u32; 2]], keys: u32) -> Result<Engine, String> {
        PROGRAMS.get_or_init(|| Programs::new(dev, codes, levels.len() as u32).map_err(|e| format!("its programs ({e})"))).as_ref().map_err(Clone::clone)?;
        let level = |&size| Own::new(dev, vk::Format::R16G16B16A16_SFLOAT, size, false, vk::ImageUsageFlags::STORAGE).map_err(|e| format!("a texture for the motion ({e})"));
        let dilated = level(levels.first().ok_or("no levels")?)?;
        let levels = levels.iter().map(level).collect::<Result<_, _>>()?;
        let keys = Keys::new(dev, u64::from(keys) * 4).map_err(|e| format!("a buffer for the keys ({e})"))?;
        let constants = HostBuffer::new(dev, FRAMES * DISPATCHES * STEP, vk::BufferUsageFlags::UNIFORM_BUFFER, true).map_err(|e| format!("a buffer for the constants ({e})"))?;
        Ok(Engine { dev: dev.clone(), dilated, levels, keys, constants, kept: Vec::new(), at: 0, frames: 0, begun: [false; 2] })
    }

    /// Whether what is kept of the frame before is like this one's; if not, there is none before, and the textures for it
    /// are made anew. `beside`: the passes run on a queue beside the title's ([`Engine::keep`], [`Engine::run`]).
    pub fn follows(&mut self, given: &Given, beside: bool) -> Result<bool, String> {
        let now = [given.picture, given.depth, given.vectors].map(|v| &v.texture);
        let frames = 1 + usize::from(beside);
        if self.kept.len() == frames && self.kept[0].iter().zip(now).all(|(own, t)| own.fits(t)) {
            return Ok(true);
        }
        let old = std::mem::take(&mut self.kept);
        if !old.is_empty() {
            super::later(Box::new(move || drop(old)));
        }
        for _ in 0..frames {
            let [a, b, c] = now.map(|t| Own::like(&self.dev, t).map_err(|e| format!("a texture for the frame before ({e})")));
            self.kept.push([a?, b?, c?]);
        }
        (self.at, self.begun[1]) = (0, false);
        Ok(false)
    }

    /// Records `works`, and then keeps this frame for the next. Behind [`Engine::follows`].
    ///
    /// # Safety
    /// `commands`, a raw `VkCommandBuffer`, is recording outside a pass; what came before is visible to compute
    /// programs and copies; the textures live until the card is done with it.
    pub unsafe fn record(&mut self, commands: *mut std::ffi::c_void, given: &Given, works: &[Work]) -> Result<(), String> {
        let cb = vk::CommandBuffer::from_raw(commands as u64);
        let of = |v: &Viewed| vk::ImageView::from_raw(v.view);
        self.begin_kept(cb)?;
        // SAFETY: the caller's word.
        unsafe {
            self.passes(cb, 0, [given.picture, given.depth, given.vectors].map(of), given.outputs, works)?;
            // (Read by the passes above until now.)
            self.copy(cb, 0, given);
        }
        Ok(())
    }

    /// Keeps this frame, for [`Engine::run`] on the other queue. Behind [`Engine::follows`].
    ///
    /// # Safety
    /// As [`Engine::record`]; the card is done with the last [`Engine::run`] by then.
    pub unsafe fn keep(&mut self, commands: *mut std::ffi::c_void, given: &Given) -> Result<(), String> {
        let cb = vk::CommandBuffer::from_raw(commands as u64);
        self.begin_kept(cb)?;
        self.at = (self.at + 1) % self.kept.len();
        // SAFETY: the caller's word.
        unsafe { self.copy(cb, self.at, given) };
        Ok(())
    }

    /// Records `works`, from the frame last kept and the one before it, into `outputs`.
    ///
    /// # Safety
    /// As [`Engine::record`]; the card is past [`Engine::keep`] when it begins.
    pub unsafe fn run(&mut self, commands: *mut std::ffi::c_void, outputs: &[Viewed], works: &[Work]) -> Result<(), String> {
        if self.kept.len() != 2 {
            return Err("no frame was kept".to_owned());
        }
        let now = [0, 1, 2].map(|i: usize| self.kept[self.at][i].view);
        // SAFETY: the caller's word.
        unsafe { self.passes(vk::CommandBuffer::from_raw(commands as u64), 1 - self.at, now, outputs, works) }
    }

    /// The textures for the frames kept, in their layout.
    fn begin_kept(&mut self, cb: vk::CommandBuffer) -> Result<(), String> {
        if self.kept.is_empty() {
            return Err("nothing to keep the frame in".to_owned());
        }
        if !std::mem::replace(&mut self.begun[1], true) {
            self.kept.iter().flatten().for_each(|own| self.begin(cb, own));
        }
        Ok(())
    }

    fn begin(&self, cb: vk::CommandBuffer, own: &Own) {
        use vk::{AccessFlags2 as A, ImageLayout as L, PipelineStageFlags2 as S};
        let general = (L::GENERAL, S::ALL_COMMANDS, A::MEMORY_READ | A::MEMORY_WRITE);
        lgx_vk::submit::image_barrier(&self.dev.raw, cb, own.image, own.aspect, (L::UNDEFINED, S::ALL_COMMANDS, A::NONE), general);
    }

    /// Copies the frame to the textures at `to`.
    ///
    /// # Safety
    /// As [`Engine::record`].
    unsafe fn copy(&self, cb: vk::CommandBuffer, to: usize, given: &Given) {
        use vk::{AccessFlags2 as A, PipelineStageFlags2 as S};
        let d = &self.dev.raw;
        lgx_vk::submit::barrier(d, cb, S::COMPUTE_SHADER, A::SHADER_STORAGE_WRITE, S::ALL_TRANSFER, A::TRANSFER_READ | A::TRANSFER_WRITE);
        for (own, from) in self.kept[to].iter().zip([given.picture, given.depth, given.vectors]) {
            let layers = vk::ImageSubresourceLayers { aspect_mask: own.aspect, mip_level: 0, base_array_layer: 0, layer_count: 1 };
            let extent = vk::Extent3D { width: own.extent[0], height: own.extent[1], depth: 1 };
            let copy = vk::ImageCopy { src_subresource: layers, dst_subresource: layers, extent, ..Default::default() };
            // SAFETY: the caller's word; two textures of one size and format.
            unsafe { d.cmd_copy_image(cb, vk::Image::from_raw(from.texture.image), vk::ImageLayout::GENERAL, own.image, vk::ImageLayout::GENERAL, &[copy]) };
        }
    }

    /// Records `works`, with the frame before at `before` of those kept, and `now`: this one's picture, depth and vectors.
    ///
    /// # Safety
    /// As [`Engine::record`].
    unsafe fn passes(&mut self, cb: vk::CommandBuffer, before: usize, now: [vk::ImageView; 3], outputs: &[Viewed], works: &[Work]) -> Result<(), String> {
        let programs = PROGRAMS.get().and_then(|p| p.as_ref().ok()).ok_or("no programs")?;
        if works.len() as u64 > DISPATCHES || works.iter().any(|w| w.picture >= outputs.len() || w.pass >= programs.pipes.len()) {
            return Err("more passes or pictures than there is room for".to_owned());
        }
        use vk::{AccessFlags2 as A, ImageLayout as L, PipelineStageFlags2 as S};
        if !std::mem::replace(&mut self.begun[0], true) {
            std::iter::once(&self.dilated).chain(&self.levels).for_each(|own| self.begin(cb, own));
        }
        let (d, before) = (&self.dev.raw, &self.kept[before]);
        let first = self.frames % FRAMES * DISPATCHES;
        self.frames += 1;
        let image = |view| vk::DescriptorImageInfo::default().image_view(view).image_layout(L::GENERAL);
        let of = |v: &Viewed| vk::ImageView::from_raw(v.view);
        let [picture, depth, vectors] = now;
        let read = [before[0].view, picture, depth, vectors, before[1].view, before[2].view, picture].map(|v| [image(v)]);
        let dilated = [image(self.dilated.view)];
        let levels: Vec<_> = self.levels.iter().map(|l| image(l.view)).collect();
        let keys = [self.keys.view];
        let written = (S::COMPUTE_SHADER, A::SHADER_STORAGE_WRITE);
        let mut bound = None;
        // SAFETY: the caller's word for the command buffer and textures; the programs live for the run, what is ours until
        // the card is done with it; a slot of the constants belongs to one dispatch of the last [`FRAMES`] frames.
        unsafe {
            for (i, work) in works.iter().enumerate() {
                let at = (first + i as u64) * STEP;
                self.constants.ptr.add(at as usize).cast::<[u32; CONSTANTS / 4]>().write(*work.constants);
                let constants = [vk::DescriptorBufferInfo { buffer: self.constants.buffer, offset: at, range: CONSTANTS as u64 }];
                let write = |at, ty| vk::WriteDescriptorSet::default().dst_binding(at).descriptor_type(ty);
                let output = [image(of(&outputs[work.picture]))];
                let mut writes = vec![write(0, vk::DescriptorType::UNIFORM_BUFFER).buffer_info(&constants)];
                if bound.replace(work.picture) != Some(work.picture) {
                    writes.extend(read.iter().zip(READ..).map(|(r, at)| write(at, vk::DescriptorType::SAMPLED_IMAGE).image_info(r)));
                    writes.extend([(DILATED, &dilated[..]), (LEVELS, &levels[..]), (OUTPUT, &output[..])].map(|(at, all)| write(at, vk::DescriptorType::STORAGE_IMAGE).image_info(all)));
                    writes.push(write(KEYS, vk::DescriptorType::STORAGE_TEXEL_BUFFER).texel_buffer_view(&keys));
                }
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, programs.pipes[work.pass]);
                programs.push.cmd_push_descriptor_set(cb, vk::PipelineBindPoint::COMPUTE, programs.layout, 0, &writes);
                d.cmd_dispatch(cb, work.groups[0], work.groups[1], 1);
                lgx_vk::submit::barrier(d, cb, written.0, written.1, S::COMPUTE_SHADER, A::SHADER_STORAGE_READ | A::SHADER_STORAGE_WRITE);
            }
        }
        Ok(())
    }
}
