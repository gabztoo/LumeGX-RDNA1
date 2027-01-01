//! How programs get the title's descriptors, for what the runtime does with them in a command buffer: bind the memory
//! they lie in, and send the programs' constants. Two routes: the descriptor heap (`VK_EXT_descriptor_heap`, what the
//! runtime records with today) and, for drivers without it, a descriptor buffer (`VK_EXT_descriptor_buffer`).
//!
//! The buffer route reads the same memory in the same way: a slot of 32 bytes an index, a buffer's second half 16 bytes
//! further, 16 bytes a sampler. Its sets:
//!
//! | set | binding 0 | bound at |
//! |---|---|---|
//! | 0 | resources, any of buffer, texel buffer and image (mutable), 32 bytes apart | the view's start |
//! | 1 | the same, for buffers from a slot's second half | 16 bytes past it |
//! | 2 | samplers | the samplers' start |
//!
//! A run takes it with [`crate::device::BUFFER_ROUTE`]; the
//! view of the title's heaps is then a descriptor buffer, and the programs are translated to read it through these sets.

use std::sync::Arc;

use ash::vk;

use crate::ffi::HeapFns;
use crate::mem::HeapView;
use crate::{Device, Error, Result};

pub trait Route {
    /// Binds the descriptors for the compute programs `cb` runs from here on.
    ///
    /// # Safety
    /// `cb` must be a recording command buffer of the route's device.
    unsafe fn bind(&self, cb: vk::CommandBuffer);

    /// Sends `words` as the programs' constants from word `first`.
    ///
    /// # Safety
    /// As for [`Route::bind`]; the words must fit the route's constants.
    unsafe fn push(&self, cb: vk::CommandBuffer, first: u32, words: &[u32]);
}

pub struct Heap<'a> {
    pub fns: &'a HeapFns,
    pub view: &'a HeapView,
}

impl Route for Heap<'_> {
    unsafe fn bind(&self, cb: vk::CommandBuffer) {
        // SAFETY: per the caller.
        unsafe { self.view.bind(self.fns, cb) };
    }

    unsafe fn push(&self, cb: vk::CommandBuffer, first: u32, words: &[u32]) {
        // SAFETY: per the caller.
        unsafe { crate::spirv::push_at(self.fns, cb, first, words) };
    }
}

/// Bytes of the title's memory the runtime's view of the heaps covers (the translator's view of them is as large).
pub const VIEW_BYTES: u64 = 1 << 31;
/// The resource slots the runtime's layouts hold: the view's, less one, since the second halves are bound 16 bytes in.
pub const VIEW_SLOTS: u32 = (VIEW_BYTES / 32) as u32 - 1;
/// The sampler slots of the view.
pub const VIEW_SAMPLERS: u32 = (VIEW_BYTES / 16) as u32;

/// Bytes of constants.
const PUSH: u32 = 256;
/// Where each set starts in its table: the second halves of the slots are 16 bytes in.
const OFFSETS: [u64; 3] = [0, 16, 0];

/// The layouts of the buffer route, for every program and stage.
pub struct Layouts {
    resources: vk::DescriptorSetLayout,
    samplers: vk::DescriptorSetLayout,
    pub pipeline: vk::PipelineLayout,
}

impl Layouts {
    /// For `slots` resources and `samplers` samplers.
    pub(crate) fn new(d: &ash::Device, slots: u32, samplers: u32) -> Result<Layouts> {
        let kinds = [
            vk::DescriptorType::STORAGE_BUFFER,
            vk::DescriptorType::UNIFORM_BUFFER,
            vk::DescriptorType::UNIFORM_TEXEL_BUFFER,
            vk::DescriptorType::STORAGE_TEXEL_BUFFER,
            vk::DescriptorType::SAMPLED_IMAGE,
            vk::DescriptorType::STORAGE_IMAGE,
        ];
        let lists = [vk::MutableDescriptorTypeListEXT::default().descriptor_types(&kinds)];
        let mut mutable = vk::MutableDescriptorTypeCreateInfoEXT::default().mutable_descriptor_type_lists(&lists);
        let binding = |ty, n| [vk::DescriptorSetLayoutBinding::default().binding(0).descriptor_type(ty).descriptor_count(n).stage_flags(vk::ShaderStageFlags::ALL)];
        let (of_resources, of_samplers) = (binding(vk::DescriptorType::MUTABLE_EXT, slots), binding(vk::DescriptorType::SAMPLER, samplers));
        let flags = vk::DescriptorSetLayoutCreateFlags::DESCRIPTOR_BUFFER_EXT;
        // SAFETY: a live device; what is pointed to outlives the calls.
        unsafe {
            let resources = d.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().flags(flags).bindings(&of_resources).push_next(&mut mutable), None)?;
            let samplers = d.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().flags(flags).bindings(&of_samplers), None)?;
            let sets = [resources, resources, samplers];
            let range = [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::ALL).size(PUSH)];
            let pipeline = d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&sets).push_constant_ranges(&range), None)?;
            Ok(Layouts { resources, samplers, pipeline })
        }
    }

    /// Binds the resources at `table` and the samplers at `samplers` (both may be one buffer of both uses) for the
    /// programs `cb` runs at `points`.
    ///
    /// # Safety
    /// `cb` must be a recording command buffer of the device `db` was loaded from, on a queue that knows `points`.
    pub unsafe fn bind(&self, db: &ash::ext::descriptor_buffer::Device, cb: vk::CommandBuffer, table: u64, samplers: u64, points: &[vk::PipelineBindPoint]) {
        use vk::BufferUsageFlags as Use;
        let at = |address, usage| vk::DescriptorBufferBindingInfoEXT::default().address(address).usage(usage);
        let info = [at(table, Use::RESOURCE_DESCRIPTOR_BUFFER_EXT), at(samplers, Use::SAMPLER_DESCRIPTOR_BUFFER_EXT)];
        let one = [at(table, Use::RESOURCE_DESCRIPTOR_BUFFER_EXT | Use::SAMPLER_DESCRIPTOR_BUFFER_EXT)];
        let (info, of_samplers): (&[_], u32) = if table == samplers { (&one, 0) } else { (&info, 1) };
        // SAFETY: per the caller.
        unsafe {
            db.cmd_bind_descriptor_buffers(cb, info);
            for &point in points {
                db.cmd_set_descriptor_buffer_offsets(cb, point, self.pipeline, 0, &[0, 0, of_samplers], &OFFSETS);
            }
        }
    }

    /// Sends `words` as the programs' constants from word `first`.
    ///
    /// # Safety
    /// `cb` must be a recording command buffer of the layouts' device; the words must fit [`PUSH`] bytes.
    pub unsafe fn push(&self, d: &ash::Device, cb: vk::CommandBuffer, first: u32, words: &[u32]) {
        // SAFETY: the words are plain data of this length.
        let bytes = unsafe { std::slice::from_raw_parts(words.as_ptr().cast::<u8>(), size_of_val(words)) };
        // SAFETY: per the caller.
        unsafe { d.cmd_push_constants(cb, self.pipeline, vk::ShaderStageFlags::ALL, first * 4, bytes) };
    }

    fn destroy(&self, d: &ash::Device) {
        // SAFETY: the layouts' owner drops them once; pipelines made of them are the caller's.
        unsafe {
            d.destroy_pipeline_layout(self.pipeline, None);
            d.destroy_descriptor_set_layout(self.resources, None);
            d.destroy_descriptor_set_layout(self.samplers, None);
        }
    }
}

/// The buffer route over tables of the caller's (a test or a tool; the runtime's layouts are the device's).
pub struct Buffer {
    dev: Arc<Device>,
    layouts: Layouts,
    /// Address of a buffer made for resource descriptors.
    table: u64,
    /// Address of one made for sampler descriptors.
    sampler_table: u64,
}

impl Buffer {
    /// For `slots` resources at `table` and `samplers` at `sampler_table`.
    pub fn new(dev: &Arc<Device>, table: u64, slots: u32, sampler_table: u64, samplers: u32) -> Result<Buffer> {
        if !dev.caps.descriptor_sets {
            return Err(Error::Pipeline("no VK_EXT_mutable_descriptor_type, or not asked for".into()));
        }
        Ok(Buffer { dev: dev.clone(), layouts: Layouts::new(&dev.raw, slots, samplers)?, table, sampler_table })
    }

    /// A compute pipeline of `words`, entry point `main`. (Compiled each time: no store yet.)
    pub fn compute(&self, words: &[u32]) -> Result<vk::Pipeline> {
        let d = &self.dev.raw;
        // SAFETY: a live device; the module goes after the pipeline is made.
        unsafe {
            let module = d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(words), None)?;
            let stage = vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::COMPUTE).module(module).name(c"main");
            let ci = vk::ComputePipelineCreateInfo::default().stage(stage).layout(self.layouts.pipeline).flags(vk::PipelineCreateFlags::DESCRIPTOR_BUFFER_EXT);
            let made = d.create_compute_pipelines(vk::PipelineCache::null(), &[ci], None);
            d.destroy_shader_module(module, None);
            Ok(made.map_err(|(_, e)| e)?[0])
        }
    }
}

impl Route for Buffer {
    unsafe fn bind(&self, cb: vk::CommandBuffer) {
        // SAFETY: per the caller.
        unsafe { self.layouts.bind(&self.dev.db, cb, self.table, self.sampler_table, &[vk::PipelineBindPoint::COMPUTE]) };
    }

    unsafe fn push(&self, cb: vk::CommandBuffer, first: u32, words: &[u32]) {
        // SAFETY: per the caller.
        unsafe { self.layouts.push(&self.dev.raw, cb, first, words) };
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        self.layouts.destroy(&self.dev.raw);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HostBuffer;
    use crate::submit::Submitter;

    /// A program reads a buffer, its slot's second half and a texel buffer out of a table that is a sparse buffer, as
    /// the view of the title's heaps is.
    #[test]
    fn a_program_reads_slots_of_a_sparse_table() {
        crate::device::DESCRIPTOR_SETS.store(true, std::sync::atomic::Ordering::Relaxed);
        let Ok(dev) = Device::new().map(Arc::new) else { return eprintln!("skipped: no card") };
        if !dev.caps.descriptor_sets {
            return eprintln!("skipped: no mutable descriptors");
        }
        let d = &dev.raw;
        let storage = vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::UNIFORM_TEXEL_BUFFER;
        let mut data = HostBuffer::new(&dev, 8192, storage, false).unwrap();
        data.bytes_mut().chunks_exact_mut(4).enumerate().for_each(|(i, w)| w.copy_from_slice(&(i as u32).to_le_bytes()));
        let out = HostBuffer::new(&dev, 16, storage, false).unwrap();

        const LEN: u64 = 64 << 10;
        let usage = vk::BufferUsageFlags::RESOURCE_DESCRIPTOR_BUFFER_EXT | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS;
        let under = HostBuffer::new(&dev, LEN, usage, false).unwrap();
        let samplers = HostBuffer::new(&dev, 256, vk::BufferUsageFlags::SAMPLER_DESCRIPTOR_BUFFER_EXT, false).unwrap();
        // SAFETY: a live device; one bind, waited for.
        let table = unsafe {
            let ci = vk::BufferCreateInfo::default().size(LEN).usage(usage).flags(vk::BufferCreateFlags::SPARSE_BINDING | vk::BufferCreateFlags::SPARSE_RESIDENCY);
            let table = d.create_buffer(&ci, None).unwrap();
            let binds = [vk::SparseMemoryBind::default().size(LEN).memory(under.memory)];
            let infos = [vk::SparseBufferMemoryBindInfo::default().buffer(table).binds(&binds)];
            let fence = d.create_fence(&vk::FenceCreateInfo::default(), None).unwrap();
            d.queue_bind_sparse(*dev.gfx.raw.lock().unwrap(), &[vk::BindSparseInfo::default().buffer_binds(&infos)], fence).unwrap();
            d.wait_for_fences(&[fence], true, 10_000_000_000).unwrap();
            d.destroy_fence(fence, None);
            table
        };

        // Slot 1: the data's start, and in its second half the data from byte 4096; slot 2: a texel buffer of it.
        let put = |at: usize, ty: vk::DescriptorType, address: u64, format: vk::Format, size: usize| {
            let a = vk::DescriptorAddressInfoEXT::default().address(address).range(4096).format(format);
            let mut info = vk::DescriptorGetInfoEXT::default().ty(ty);
            info.data = if ty == vk::DescriptorType::STORAGE_BUFFER { vk::DescriptorDataEXT { p_storage_buffer: &a } } else { vk::DescriptorDataEXT { p_uniform_texel_buffer: &a } };
            // SAFETY: inside the mapped table; `a` outlives the call.
            unsafe { dev.db.get_descriptor(&info, std::slice::from_raw_parts_mut(under.ptr.add(at), size)) };
        };
        let sizes = dev.caps.descriptor_sizes;
        put(32, vk::DescriptorType::STORAGE_BUFFER, data.addr, vk::Format::UNDEFINED, sizes.storage_buffer);
        put(48, vk::DescriptorType::STORAGE_BUFFER, data.addr + 4096, vk::Format::UNDEFINED, sizes.storage_buffer);
        put(64, vk::DescriptorType::UNIFORM_TEXEL_BUFFER, data.addr, vk::Format::R32_UINT, sizes.uniform_texel);

        let route = Buffer::new(&dev, dev.buffer_address(table), (LEN / 32) as u32, samplers.addr, 16).unwrap();
        let words: Vec<u32> = include_bytes!("route/test.spv").chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
        let pipeline = route.compute(&words).unwrap();
        let submitter = Submitter::new(&dev).unwrap();
        let cmd = submitter.begin().unwrap();
        // SAFETY: recording.
        unsafe {
            route.bind(cmd.cb);
            d.cmd_bind_pipeline(cmd.cb, vk::PipelineBindPoint::COMPUTE, pipeline);
            route.push(cmd.cb, 0, &[out.addr as u32, (out.addr >> 32) as u32, 1, 2]);
            d.cmd_dispatch(cmd.cb, 1, 1, 1);
        }
        submitter.submit_wait(cmd).unwrap();
        let got: Vec<u32> = out.bytes()[..12].chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
        assert_eq!(got, [5, 1024 + 5, 7]);
        // SAFETY: the work is done (waited for above).
        unsafe {
            dev.wait_idle();
            d.destroy_pipeline(pipeline, None);
            d.destroy_buffer(table, None);
        }
    }

    /// Past a buffer's end a program reads zeros, whichever way the driver makes of a read. Loops of the title end by it.
    #[test]
    fn reads_past_a_buffers_end_are_zero() {
        crate::device::DESCRIPTOR_SETS.store(true, std::sync::atomic::Ordering::Relaxed);
        let Ok(dev) = Device::new().map(Arc::new) else { return eprintln!("skipped: no card") };
        if !dev.caps.descriptor_sets {
            return eprintln!("skipped: no mutable descriptors");
        }
        const WORDS: u32 = 511;
        let places = [0, 300, 446, 447, 507, 508, 510, 511, 512, 600, 1022, 2044, 4096, 16_000, 65_000];
        let n = places.len();
        let storage = vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::UNIFORM_BUFFER;
        let mut data = HostBuffer::new(&dev, 512 << 10, storage, false).unwrap();
        data.bytes_mut().chunks_exact_mut(4).enumerate().for_each(|(i, w)| w.copy_from_slice(&(i as u32 + 1).to_le_bytes()));
        let mut out = HostBuffer::new(&dev, 4096, storage, false).unwrap();
        out.bytes_mut().chunks_exact_mut(4).zip(places).for_each(|(w, at)| w.copy_from_slice(&u32::to_le_bytes(at)));
        let mut table = HostBuffer::new(&dev, 256, vk::BufferUsageFlags::RESOURCE_DESCRIPTOR_BUFFER_EXT, false).unwrap();
        let samplers = HostBuffer::new(&dev, 256, vk::BufferUsageFlags::SAMPLER_DESCRIPTOR_BUFFER_EXT, false).unwrap();
        // The title's constants: one element of the whole length.
        let bytes = 4 * WORDS;
        let slot = crate::desc::with_plain(crate::desc::Descriptors::new(&dev).in_bytes(data.addr, bytes, bytes.into(), crate::desc::BufferKind::Uniform));
        table.bytes_mut()[32..64].copy_from_slice(&slot);

        let route = Buffer::new(&dev, table.addr, 8, samplers.addr, 16).unwrap();
        let words: Vec<u32> = include_bytes!("route/past.spv").chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
        let pipeline = route.compute(&words).unwrap();
        let submitter = Submitter::new(&dev).unwrap();
        let cmd = submitter.begin().unwrap();
        // SAFETY: recording.
        unsafe {
            route.bind(cmd.cb);
            dev.raw.cmd_bind_pipeline(cmd.cb, vk::PipelineBindPoint::COMPUTE, pipeline);
            route.push(cmd.cb, 0, &[out.addr as u32, (out.addr >> 32) as u32, 1, n as u32]);
            dev.raw.cmd_dispatch(cmd.cb, 1, 1, 1);
        }
        submitter.submit_wait(cmd).unwrap();
        let got: Vec<u32> = out.bytes().chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
        // SAFETY: the work is done (waited for above).
        unsafe {
            dev.wait_idle();
            dev.raw.destroy_pipeline(pipeline, None);
        }
        println!("slot {:08x?}", std::array::from_fn::<u32, 8, _>(|i| crate::desc::dword(&slot, i)));
        println!("{:>6} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7}", "word", "one", "first", "fourth", "storage", "strided", "own", "by word", "by lane");
        for (k, at) in places.iter().enumerate() {
            let c: Vec<u32> = (1..9).map(|c| got[c * n + k]).collect();
            println!("{at:>6} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7}", c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]);
        }
        println!("the search ends after {} steps, by a slot chosen by a word after {}", got[9 * n], got[9 * n + 1]);
        let right = |at: u32| if at < WORDS { at + 1 } else { 0 };
        for (k, &at) in places.iter().enumerate() {
            let c: [u32; 7] = [1, 2, 3, 4, 6, 7, 8].map(|c| got[c * n + k]);
            assert_eq!(c, [right(at), right(at), right(at + 3), right(at), right(at + 63), right(at), right(at)], "word {at}");
        }
        assert_eq!(got[9 * n..9 * n + 2], [(WORDS - 300).div_ceil(4); 2]);
    }

    /// Where a test's descriptors lie: a buffer, or mapped card memory a sparse buffer shows, as the title's tables.
    enum Table {
        Plain(HostBuffer),
        Viewed { memory: vk::DeviceMemory, view: vk::Buffer, ptr: *mut u8, addr: u64 },
    }

    impl Table {
        fn viewed(dev: &Arc<Device>, ty: u32) -> Table {
            const LEN: u64 = 64 << 10;
            let d = &dev.raw;
            let usage = vk::BufferUsageFlags::RESOURCE_DESCRIPTOR_BUFFER_EXT | vk::BufferUsageFlags::SAMPLER_DESCRIPTOR_BUFFER_EXT | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS;
            // SAFETY: a live device; one bind, waited for.
            unsafe {
                let ci = vk::BufferCreateInfo::default().size(LEN).usage(usage).flags(vk::BufferCreateFlags::SPARSE_BINDING | vk::BufferCreateFlags::SPARSE_RESIDENCY);
                let view = d.create_buffer(&ci, None).unwrap();
                println!("a view asks for types {:#x}, this one has {ty}", d.get_buffer_memory_requirements(view).memory_type_bits);
                let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
                let memory = d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(LEN).memory_type_index(ty).push_next(&mut flags), None).unwrap();
                let ptr = d.map_memory(memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()).unwrap().cast::<u8>();
                std::ptr::write_bytes(ptr, 0, LEN as usize);
                let binds = [vk::SparseMemoryBind::default().size(LEN).memory(memory)];
                let infos = [vk::SparseBufferMemoryBindInfo::default().buffer(view).binds(&binds)];
                let fence = d.create_fence(&vk::FenceCreateInfo::default(), None).unwrap();
                d.queue_bind_sparse(*dev.gfx.raw.lock().unwrap(), &[vk::BindSparseInfo::default().buffer_binds(&infos)], fence).unwrap();
                d.wait_for_fences(&[fence], true, 10_000_000_000).unwrap();
                d.destroy_fence(fence, None);
                Table::Viewed { memory, view, ptr, addr: dev.buffer_address(view) }
            }
        }

        fn place(&self) -> (*mut u8, u64) {
            match self {
                Table::Plain(b) => (b.ptr, b.addr),
                Table::Viewed { ptr, addr, .. } => (*ptr, *addr),
            }
        }

        /// # Safety
        /// The card is done with it.
        unsafe fn free(self, dev: &Device) {
            if let Table::Viewed { memory, view, .. } = self {
                // SAFETY: per the caller.
                unsafe {
                    dev.raw.destroy_buffer(view, None);
                    dev.raw.free_memory(memory, None);
                }
            }
        }
    }

    /// Tables and buffers in memory the processor writes, used again while other submissions run, as the title's are:
    /// each submission reads what was written for it, in the card's own memory and in RAM, and through a view of it that
    /// is a sparse buffer, by the memory type the title's tables have and by the first the view asks for.
    #[test]
    fn tables_written_again_are_read_as_written() {
        crate::device::DESCRIPTOR_SETS.store(true, std::sync::atomic::Ordering::Relaxed);
        let Ok(dev) = Device::new().map(Arc::new) else { return eprintln!("skipped: no card") };
        if !dev.caps.descriptor_sets {
            return eprintln!("skipped: no mutable descriptors");
        }
        const PLACES: u64 = 64;
        const TURNS: u64 = 4000;
        let storage = vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::UNIFORM_TEXEL_BUFFER;
        let words: Vec<u32> = include_bytes!("route/test.spv").chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
        let samplers = HostBuffer::new(&dev, 256, vk::BufferUsageFlags::SAMPLER_DESCRIPTOR_BUFFER_EXT, false).unwrap();
        let sizes = dev.caps.descriptor_sizes;
        let mut wrong = Vec::new();
        let mapped = dev.caps.rebar_type;
        let of_card = mapped.and_then(|t| dev.mem_props.memory_types_as_slice().iter().enumerate().skip(t as usize + 1).find(|(_, m)| (m.heap_index, m.property_flags) == (dev.mem_props.memory_types[t as usize].heap_index, dev.mem_props.memory_types[t as usize].property_flags)).map(|(i, _)| i as u32));
        let kinds = [(true, None), (false, None), (true, mapped), (true, of_card)];
        for (tables, view, buffers) in kinds.into_iter().enumerate().filter(|(i, k)| *i < 2 || k.1.is_some()).flat_map(|(_, (t, v))| [(t, v, true), (t, v, false)]) {
            let table = match view {
                None => Table::Plain(HostBuffer::new(&dev, 64 * PLACES, vk::BufferUsageFlags::RESOURCE_DESCRIPTOR_BUFFER_EXT, tables).unwrap()),
                Some(ty) => Table::viewed(&dev, ty),
            };
            let (table_ptr, table_addr) = table.place();
            // Two homes of 256 bytes a place, taken in turn, so that the descriptors change as well as the words.
            let data = HostBuffer::new(&dev, 512 * PLACES, storage, buffers).unwrap();
            let out = HostBuffer::new(&dev, 16 * TURNS, storage, false).unwrap();
            let route = Buffer::new(&dev, table_addr, 2 * PLACES as u32, samplers.addr, 16).unwrap();
            let pipeline = route.compute(&words).unwrap();
            let submitter = Submitter::new(&dev).unwrap();
            let mut points = Vec::new();
            for turn in 0..TURNS {
                let place = turn % PLACES;
                if turn >= PLACES {
                    assert!(submitter.timeline.wait(points[(turn - PLACES) as usize], 10_000_000_000), "the card does not get on");
                }
                let home = 512 * place + 256 * (turn / PLACES % 2);
                let put = |at: u64, ty: vk::DescriptorType, address: u64, format: vk::Format, size: usize| {
                    let a = vk::DescriptorAddressInfoEXT::default().address(address).range(64).format(format);
                    let mut info = vk::DescriptorGetInfoEXT::default().ty(ty);
                    info.data = if ty == vk::DescriptorType::STORAGE_BUFFER { vk::DescriptorDataEXT { p_storage_buffer: &a } } else { vk::DescriptorDataEXT { p_uniform_texel_buffer: &a } };
                    // SAFETY: inside the mapped table; `a` outlives the call.
                    unsafe { dev.db.get_descriptor(&info, std::slice::from_raw_parts_mut(table_ptr.add(at as usize), size)) };
                };
                // SAFETY: inside the mapping; the submission that read this place is done.
                unsafe {
                    for word in 0..64 {
                        (data.ptr.add(home as usize) as *mut u32).add(word).write_volatile((turn as u32) << 8 | word as u32);
                    }
                }
                put(64 * place, vk::DescriptorType::STORAGE_BUFFER, data.addr + home, vk::Format::UNDEFINED, sizes.storage_buffer);
                put(64 * place + 16, vk::DescriptorType::STORAGE_BUFFER, data.addr + home + 64, vk::Format::UNDEFINED, sizes.storage_buffer);
                put(64 * place + 32, vk::DescriptorType::UNIFORM_TEXEL_BUFFER, data.addr + home, vk::Format::R32_UINT, sizes.uniform_texel);
                let to = out.addr + 16 * turn;
                let cmd = submitter.begin().unwrap();
                // SAFETY: recording.
                unsafe {
                    route.bind(cmd.cb);
                    dev.raw.cmd_bind_pipeline(cmd.cb, vk::PipelineBindPoint::COMPUTE, pipeline);
                    route.push(cmd.cb, 0, &[to as u32, (to >> 32) as u32, 2 * place as u32, 2 * place as u32 + 1]);
                    dev.raw.cmd_dispatch(cmd.cb, 1, 1, 1);
                }
                points.push(submitter.submit(cmd, &[], &[]).unwrap());
            }
            assert!(submitter.timeline.wait(points[points.len() - 1], 10_000_000_000), "the card does not get on");
            let got: Vec<u32> = out.bytes().chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
            let old: Vec<u64> = (0..TURNS).filter(|&t| got[4 * t as usize..][..3] != [5, 16 + 5, 7].map(|w| (t as u32) << 8 | w)).collect();
            println!("tables {}{}, buffers {}: {} of {TURNS} turns wrong", if tables { "on the card" } else { "in RAM" }, view.map_or(String::new(), |t| format!(" (type {t}, by a view)")), if buffers { "on the card" } else { "in RAM" }, old.len());
            for &t in old.iter().take(6) {
                println!("  turn {t}: read {:x?}, turns {:?}", &got[4 * t as usize..][..3], got[4 * t as usize..][..3].iter().map(|w| w >> 8).collect::<Vec<_>>());
            }
            wrong.push(old.len());
            // SAFETY: the work is done.
            unsafe {
                dev.wait_idle();
                dev.raw.destroy_pipeline(pipeline, None);
                table.free(&dev);
            }
        }
        assert!(wrong.iter().all(|&n| n == 0), "{wrong:?}");
    }
}
