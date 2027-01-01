//! Pipelines from SPIR-V whose descriptors come from the bound heaps ([`crate::mem::HeapView`]) and whose constants are
//! push data: no layout, no descriptor sets. Set 0, binding 0 of a module is the whole resource heap, a 32-byte slot an
//! index, and binding 1 the slots' second halves ([`crate::desc::with_plain`]); images, samplers and texel buffers are the
//! module's own heap accesses.

use std::ffi::c_void;
use std::sync::Arc;

use ash::vk;

use crate::ffi::PbKey;
use crate::pipeline::{Blend, DepthBias, GraphicsState, Pipeline, Rare, StencilFace, capture, with_binary, with_graphics_ci};
use crate::{Device, Error, Result, ffi, store};

/// Bytes of a resource slot and of a sampler slot.
pub const RESOURCE_SLOT: u64 = 32;
pub const SAMPLER_SLOT: u64 = 16;

/// `VkDescriptorSetAndBindingMappingEXT` with a constant offset; its union is 56 bytes.
#[repr(C)]
struct Mapping {
    s_type: i32,
    p_next: *const c_void,
    set: u32,
    first: u32,
    count: u32,
    resources: u32,
    source: i32,
    /// Offset in the heap and stride, then the sampler's part.
    at: [u32; 15],
}

/// `VkShaderDescriptorSetAndBindingMappingInfoEXT`, for a stage's `pNext`.
#[repr(C)]
struct MappingInfo {
    s_type: i32,
    p_next: *const c_void,
    count: u32,
    maps: *const Mapping,
}

// SAFETY: constants, their pointers to constants.
unsafe impl Sync for Mapping {}
// SAFETY: as above.
unsafe impl Sync for MappingInfo {}

const fn half(binding: u32) -> Mapping {
    Mapping {
        s_type: 1_000_135_005,
        p_next: std::ptr::null(),
        set: 0,
        first: binding,
        count: 1,
        resources: i32::MAX as u32,
        source: 0,
        // (the union is 8-byte aligned: a word of padding before the offset)
        at: [0, 16 * binding, RESOURCE_SLOT as u32, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    }
}

static SET_0: [Mapping; 2] = [half(0), half(1)];
static SLOTS: MappingInfo = MappingInfo { s_type: 1_000_135_006, p_next: std::ptr::null(), count: 2, maps: (&raw const SET_0).cast() };

/// One stage's module, entry point `main`.
#[derive(Clone, Copy)]
pub struct Module<'a> {
    pub stage: vk::ShaderStageFlags,
    pub words: &'a [u32],
    /// 64 lanes a wave, else 32.
    pub wave64: bool,
}

/// Whether a compute module's groups are a multiple of `wave` lanes wide, which full subgroups may be asked for only then.
fn whole_waves(words: &[u32], wave: u32) -> bool {
    let mut at = 5;
    while let Some(&head) = words.get(at) {
        let len = (head >> 16) as usize;
        // OpExecutionMode, LocalSize: entry point, mode, x, y, z.
        if head & 0xFFFF == 16 && words.get(at + 2) == Some(&17) {
            return words.get(at + 3).is_some_and(|x| x.is_multiple_of(wave));
        }
        if len == 0 {
            break;
        }
        at += len;
    }
    false
}

/// `VK_PIPELINE_CREATE_2_DISABLE_OPTIMIZATION_BIT`.
pub const UNOPTIMISED: u64 = 1;

/// The pipeline of a compute module, or of a vertex or mesh module with or without a pixel one (`state`).
pub fn pipeline(dev: &Arc<Device>, modules: &[Module], state: Option<&GraphicsState>) -> Result<Pipeline> {
    pipeline_with(dev, modules, state, 0)
}

/// The sources that decide what the driver is given for a module and a state: part of a key made before either is known.
pub const SOURCES: [&[u8]; 5] = [include_bytes!("route.rs"), include_bytes!("spirv.rs"), include_bytes!("pipeline.rs"), include_bytes!("loops.rs"), include_bytes!("ffi.rs")];

/// What the driver is told of a stage beside its module.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Stage {
    pub stage: vk::ShaderStageFlags,
    /// 64 lanes a wave, else 32.
    pub wave64: bool,
    /// Every wave of a group starts with all its lanes.
    pub full: bool,
}

impl Module<'_> {
    fn told(&self) -> Stage {
        let full = self.stage == vk::ShaderStageFlags::COMPUTE && whole_waves(self.words, if self.wave64 { 64 } else { 32 });
        Stage { stage: self.stage, wave64: self.wave64, full }
    }
}

/// Every field of `state` as words in a fixed order. (Taken apart by name: a field added to it does not compile here
/// until it has its place, here and in [`state_of`].)
pub fn state_bytes(state: &GraphicsState) -> Vec<u8> {
    let GraphicsState { topology, cull, front_ccw, wireframe, targets, depth_format, depth_test, depth_write, depth_compare, stencil, depth_bias, depth_clip, conservative, samples, rare } = state;
    let Rare { depth_bounds, sample_mask, alpha_to_coverage, bias_at_draw } = rare;
    let mut w = vec![topology.as_raw() as u32, cull.as_raw(), u32::from(*front_ccw), u32::from(*wireframe), targets.len() as u32];
    for (format, blend) in targets {
        let Blend { enable, src_color, dst_color, color_op, src_alpha, dst_alpha, alpha_op, write_mask } = blend;
        w.extend([format.as_raw() as u32, u32::from(*enable), src_color.as_raw() as u32, dst_color.as_raw() as u32, color_op.as_raw() as u32]);
        w.extend([src_alpha.as_raw() as u32, dst_alpha.as_raw() as u32, alpha_op.as_raw() as u32, write_mask.as_raw()]);
    }
    w.extend([depth_format.as_raw() as u32, u32::from(*depth_test), u32::from(*depth_write), depth_compare.as_raw() as u32, u32::from(stencil.is_some())]);
    for StencilFace { fail, depth_fail, pass, compare, read, write } in stencil.iter().flatten() {
        w.extend([fail.as_raw() as u32, depth_fail.as_raw() as u32, pass.as_raw() as u32, compare.as_raw() as u32, u32::from(*read), u32::from(*write)]);
    }
    w.push(u32::from(depth_bias.is_some()));
    if let Some(DepthBias { constant, clamp, slope }) = depth_bias {
        w.extend([*constant, *clamp, *slope]);
    }
    w.extend([u32::from(*depth_clip), u32::from(*conservative), u32::from(*samples)]);
    w.extend([u32::from(*depth_bounds), u32::from(sample_mask.is_some()), sample_mask.unwrap_or(0), u32::from(*alpha_to_coverage) | u32::from(*bias_at_draw) << 1]);
    w.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// The state [`state_bytes`] made `bytes` of.
pub fn state_of(bytes: &[u8]) -> Option<GraphicsState> {
    let mut words = bytes.chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    let mut w = || words.next();
    let (topology, cull) = (vk::PrimitiveTopology::from_raw(w()? as i32), vk::CullModeFlags::from_raw(w()?));
    let (front_ccw, wireframe) = (w()? != 0, w()? != 0);
    let mut targets = Vec::new();
    for _ in 0..w()? {
        let format = vk::Format::from_raw(w()? as i32);
        // (In the order written: enable, colour, alpha, mask.)
        let blend = Blend {
            enable: w()? != 0,
            src_color: vk::BlendFactor::from_raw(w()? as i32),
            dst_color: vk::BlendFactor::from_raw(w()? as i32),
            color_op: vk::BlendOp::from_raw(w()? as i32),
            src_alpha: vk::BlendFactor::from_raw(w()? as i32),
            dst_alpha: vk::BlendFactor::from_raw(w()? as i32),
            alpha_op: vk::BlendOp::from_raw(w()? as i32),
            write_mask: vk::ColorComponentFlags::from_raw(w()?),
        };
        targets.push((format, blend));
    }
    let depth_format = vk::Format::from_raw(w()? as i32);
    let (depth_test, depth_write, depth_compare) = (w()? != 0, w()? != 0, vk::CompareOp::from_raw(w()? as i32));
    let mut stencil = None;
    if w()? != 0 {
        let op = |n: u32| vk::StencilOp::from_raw(n as i32);
        let mut face = || Some(StencilFace { fail: op(w()?), depth_fail: op(w()?), pass: op(w()?), compare: vk::CompareOp::from_raw(w()? as i32), read: w()? as u8, write: w()? as u8 });
        stencil = Some([face()?, face()?]);
    }
    let depth_bias = if w()? != 0 { Some(DepthBias { constant: w()?, clamp: w()?, slope: w()? }) } else { None };
    let (depth_clip, conservative, samples) = (w()? != 0, w()? != 0, w()? as u8);
    let (depth_bounds, masked, mask) = (w()? != 0, w()? != 0, w()?);
    let last = w()?;
    let rare = Rare { depth_bounds, sample_mask: masked.then_some(mask), alpha_to_coverage: last & 1 != 0, bias_at_draw: last & 2 != 0 };
    Some(GraphicsState { topology, cull, front_ccw, wireframe, targets, depth_format, depth_test, depth_write, depth_compare, stencil, depth_bias, depth_clip, conservative, samples, rare })
}

/// The modules' part of a key.
fn hash_modules(h: &mut blake3::Hasher, modules: &[Module], more: u64) {
    h.update(&more.to_le_bytes());
    for m in modules {
        h.update(&m.stage.as_raw().to_le_bytes());
        h.update(&[u8::from(m.wave64)]);
        h.update(&(m.words.len() as u64).to_le_bytes());
        // SAFETY: plain words, read as their bytes.
        h.update(unsafe { std::slice::from_raw_parts(m.words.as_ptr().cast(), size_of_val(m.words)) });
    }
}

/// What a pipeline is made of, as one hash: everything [`pipeline_with`] hands to the driver that differs between two
/// pipelines. (A change to what it adds itself changes the word in front.) The state goes in as its debug text, which
/// the first file's records are kept under.
fn text_key(modules: &[Module], state: Option<&GraphicsState>, more: u64) -> store::Key {
    let mut h = blake3::Hasher::new();
    h.update(b"lgx-spirv-1");
    hash_modules(&mut h, modules, more);
    h.update(format!("{state:?}").as_bytes());
    *h.finalize().as_bytes()
}

/// The same for the second file, the state as [`state_bytes`], with what of the card changes how it is told
/// (`clip`: depth clipping apart from the clamp, `whole`: conservative rasterization).
fn key(modules: &[Module], state: Option<&GraphicsState>, more: u64, [clip, whole]: [bool; 2]) -> store::Key {
    let mut h = blake3::Hasher::new();
    h.update(b"lgx-spirv-2");
    h.update(&[u8::from(clip), u8::from(whole), modules.len() as u8, u8::from(state.is_some())]);
    hash_modules(&mut h, modules, more);
    h.update(&state.map(state_bytes).unwrap_or_default());
    *h.finalize().as_bytes()
}

/// A pipeline of this route: no layout, constants as push data.
pub fn of_raw(raw: vk::Pipeline, compute: bool) -> Pipeline {
    Pipeline {
        raw,
        layout: vk::PipelineLayout::null(),
        bind_point: if compute { vk::PipelineBindPoint::COMPUTE } else { vk::PipelineBindPoint::GRAPHICS },
        push_stages: vk::ShaderStageFlags::empty(),
    }
}

/// What `f` makes with the driver's modules of `modules`, which go after it.
fn with_modules<R>(dev: &Device, modules: &[Module], f: impl FnOnce(&[vk::ShaderModule]) -> Result<R>) -> Result<R> {
    let mut made: Vec<vk::ShaderModule> = Vec::new();
    let mut all: Result<()> = Ok(());
    for m in modules {
        // SAFETY: live device; the words outlive the call.
        match unsafe { dev.raw.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(m.words), None) } {
            Ok(s) => made.push(s),
            Err(e) => {
                all = Err(e.into());
                break;
            }
        }
    }
    let r = all.and_then(|()| f(&made));
    // SAFETY: made above; pipelines do not need them once they are made.
    made.iter().for_each(|m| unsafe { dev.raw.destroy_shader_module(*m, None) });
    r
}

/// The driver's pipeline of `stages`, their modules in `made` (null: `binary` stands for them), with `more` flags.
fn create(dev: &Device, stages: &[Stage], made: &[vk::ShaderModule], state: Option<&GraphicsState>, more: u64, binary: Option<&ffi::PbInfo>) -> Result<vk::Pipeline> {
    create_in(dev, stages, made, state, more, binary, vk::PipelineCache::null())
}

/// [`create`] with a pipeline cache of the older kind.
fn create_in(dev: &Device, stages: &[Stage], made: &[vk::ShaderModule], state: Option<&GraphicsState>, more: u64, binary: Option<&ffi::PbInfo>, cache: vk::PipelineCache) -> Result<vk::Pipeline> {
    let d = &dev.raw;
    let mut sizes: Vec<_> = stages
        .iter()
        .map(|s| {
            let mut size = vk::PipelineShaderStageRequiredSubgroupSizeCreateInfo::default().required_subgroup_size(if s.wave64 { 64 } else { 32 });
            // (The heap route tells which bindings are slots of the heap; the buffer route has real sets.)
            if dev.buffer_route.is_none() {
                size.p_next = (&raw const SLOTS).cast_mut().cast();
            }
            size
        })
        .collect();
    let infos: Vec<_> = stages
        .iter()
        .zip(made)
        .zip(&mut sizes)
        .map(|((s, module), size)| {
            let full = if s.full { vk::PipelineShaderStageCreateFlags::REQUIRE_FULL_SUBGROUPS } else { vk::PipelineShaderStageCreateFlags::empty() };
            let info = vk::PipelineShaderStageCreateInfo::default().stage(s.stage).flags(full).module(*module).name(c"main");
            // (The cards that need the buffer route take a size for compute programs only.)
            if s.stage == vk::ShaderStageFlags::COMPUTE || dev.buffer_route.is_none() { info.push_next(size) } else { info }
        })
        .collect();
    let binary = binary.map_or(std::ptr::null(), |b| std::ptr::from_ref(b).cast());
    // Either the descriptor heap, which has no layout, or the buffer route's sets ([`route_flags`] is then in `more`).
    let (of_route, layout) = match &dev.buffer_route {
        Some(layouts) => (0, layouts.pipeline),
        None => (ffi::CREATE_2_DESCRIPTOR_HEAP, vk::PipelineLayout::null()),
    };
    let flags = ffi::Flags2 { s_type: ffi::ST_PIPELINE_CREATE_FLAGS_2, p_next: binary, flags: of_route | more };
    let next: *const c_void = (&raw const flags).cast();
    // SAFETY: live device; everything the create infos point to outlives the calls.
    unsafe {
        match state {
            None => {
                let mut ci = vk::ComputePipelineCreateInfo::default().stage(infos[0]).layout(layout);
                ci.p_next = next;
                d.create_compute_pipelines(cache, &[ci], None).map(|v| v[0])
            }
            Some(state) => with_graphics_ci(&dev.caps, state, &infos, layout, stages[0].stage == vk::ShaderStageFlags::MESH_EXT, next, |ci| {
                d.create_graphics_pipelines(cache, std::slice::from_ref(ci), None).map(|v| v[0])
            }),
        }
    }
    .map_err(|(_, e)| Error::from(e))
    .inspect(|_| {
        crate::ledger::PIPELINES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    })
}

/// Counts the bytes of a pipeline binary a pipeline was made as or from.
fn counted(data: &[u8]) {
    crate::ledger::PIPELINE_BINARY_BYTES.fetch_add(data.len() as u64, std::sync::atomic::Ordering::Relaxed);
}

/// What the run's route adds to a pipeline's flags, part of its key.
fn route_flags(dev: &Device) -> u64 {
    if dev.buffer_route.is_some() { vk::PipelineCreateFlags::DESCRIPTOR_BUFFER_EXT.as_raw().into() } else { 0 }
}

/// [`create`] with an older pipeline cache of its own that begins with `data`; the pipeline and what the cache holds then.
/// For a driver that does not give out its binaries ([`Device::plain_cache`]). Of data it does not know it compiles.
fn cached(dev: &Device, stages: &[Stage], made: &[vk::ShaderModule], state: Option<&GraphicsState>, more: u64, data: &[u8]) -> Result<(vk::Pipeline, Vec<u8>)> {
    let d = &dev.raw;
    // SAFETY: a live device; the cache is this call's alone and goes with it.
    unsafe {
        let cache = d.create_pipeline_cache(&vk::PipelineCacheCreateInfo::default().initial_data(data), None)?;
        let made = create_in(dev, stages, made, state, more, None, cache);
        let holds = if data.is_empty() { d.get_pipeline_cache_data(cache).unwrap_or_default() } else { Vec::new() };
        d.destroy_pipeline_cache(cache, None);
        Ok((made?, holds))
    }
}

/// [`create`] by the driver's compiler, and what it made to be kept, if it tells.
fn compiled(dev: &Device, stages: &[Stage], made: &[vk::ShaderModule], state: Option<&GraphicsState>, more: u64) -> Result<(vk::Pipeline, Option<(PbKey, Vec<u8>)>)> {
    if dev.plain_cache {
        let (raw, data) = cached(dev, stages, made, state, more, &[])?;
        counted(&data);
        return Ok((raw, (!data.is_empty()).then(|| (PbKey::default(), data))));
    }
    let raw = create(dev, stages, made, state, more | ffi::CREATE_2_CAPTURE_DATA, None)?;
    let kept = capture(dev, raw)
        .inspect_err(|e| {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| tracing::warn!("lgx: the driver does not give out what it compiled ({e}); such pipelines are compiled at every start"));
        })
        .ok();
    if let Some((_, data)) = &kept {
        counted(data);
    }
    let release = ffi::ReleaseInfo { s_type: ffi::ST_RELEASE_CAPTURED_PIPELINE_DATA_INFO, p_next: std::ptr::null_mut(), pipeline: raw };
    // SAFETY: a pipeline just made with its data captured.
    let _ = unsafe { (dev.pb.release)(dev.raw.handle(), &release, std::ptr::null()) };
    Ok((raw, kept))
}

/// [`pipeline`] with more `VkPipelineCreateFlags2` bits. With a [`store`] it comes from there, or goes there.
pub fn pipeline_with(dev: &Arc<Device>, modules: &[Module], state: Option<&GraphicsState>, more: u64) -> Result<Pipeline> {
    pipeline_keyed(dev, modules, state, more).map(|(p, _)| p)
}

/// What [`kept`] needs to find a pipeline again without its modules.
pub struct Place {
    pub key: store::Key,
    pub stages: Vec<Stage>,
}

thread_local! {
    static UNKEPT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `f`, whose pipelines the driver compiles now: none comes from a store or goes to one. A profiler knows the code of
/// such pipelines only.
pub fn unkept<R>(f: impl FnOnce() -> R) -> R {
    let before = UNKEPT.replace(true);
    let r = f();
    UNKEPT.set(before);
    r
}

/// What the driver made of a compute module: its key for it, and the binary.
pub struct Taken {
    stages: Vec<Stage>,
    key: PbKey,
    pub data: Vec<u8>,
}

// SAFETY: the key's `p_next` is null; the rest is plain data.
unsafe impl Send for Taken {}

/// The driver's pipeline of `modules`, which goes to no store: for modules of finished code, which cost it next to nothing.
pub(crate) fn unkept_of(dev: &Arc<Device>, modules: &[Module], state: Option<&GraphicsState>) -> Result<vk::Pipeline> {
    let stages: Vec<Stage> = modules.iter().map(Module::told).collect();
    with_modules(dev, modules, |made| create(dev, &stages, made, state, route_flags(dev), None))
}

/// The driver's binary of a compute module, compiled for that.
pub fn taken(dev: &Arc<Device>, module: &Module) -> Result<Taken> {
    taken_of(dev, &[*module], None)
}

/// [`taken`] of any pipeline.
pub(crate) fn taken_of(dev: &Arc<Device>, modules: &[Module], state: Option<&GraphicsState>) -> Result<Taken> {
    let stages: Vec<Stage> = modules.iter().map(Module::told).collect();
    let (raw, kept) = with_modules(dev, modules, |made| compiled(dev, &stages, made, state, route_flags(dev)))?;
    // SAFETY: made above and used by nobody.
    unsafe { dev.raw.destroy_pipeline(raw, None) };
    let (key, data) = kept.ok_or_else(|| Error::Pipeline("the driver gives no binary".into()))?;
    Ok(Taken { stages, key, data })
}

/// The pipeline of `code`, a binary in the form of `taken`'s, under a key of its own. The driver takes it as it is.
pub fn of_code(dev: &Arc<Device>, taken: &Taken, code: &[u8]) -> Result<vk::Pipeline> {
    of_code_of(dev, taken, None, code)
}

/// The driver's binary of a pipeline kept under `key`.
pub fn binary_of(key: &store::Key) -> Option<Vec<u8>> {
    store::log()?.pipeline(key).map(|(_, data)| data)
}

/// [`of_code`] of any pipeline.
pub(crate) fn of_code_of(dev: &Arc<Device>, taken: &Taken, state: Option<&GraphicsState>, code: &[u8]) -> Result<vk::Pipeline> {
    // (Of a plain cache there is no key, and the driver takes two binaries under one for the same.)
    let mut key = PbKey { key_size: if taken.key.key_size == 0 { 32 } else { taken.key.key_size }, ..taken.key };
    for (k, b) in key.key.iter_mut().zip(blake3::hash(code).as_bytes()).take(key.key_size as usize) {
        *k ^= *b;
    }
    with_binary(dev, &key, code, |b| create(dev, &taken.stages, &vec![vk::ShaderModule::null(); taken.stages.len()], state, route_flags(dev), Some(b)))
}

/// [`pipeline_with`], and with early keys ([`store::log`]) where it is kept.
pub fn pipeline_keyed(dev: &Arc<Device>, modules: &[Module], state: Option<&GraphicsState>, more: u64) -> Result<(Pipeline, Option<Place>)> {
    if dev.heap.is_none() && dev.buffer_route.is_none() {
        return Err(Error::Pipeline("no VK_EXT_descriptor_heap".into()));
    }
    let more = more | route_flags(dev);
    let stages: Vec<Stage> = modules.iter().map(Module::told).collect();
    let (raw, key) = with_modules(dev, modules, |made| {
        if UNKEPT.get() {
            return Ok((create(dev, &stages, made, state, more, None)?, None));
        }
        // (An `Err`: the driver takes no such binary any more.)
        let of_binary = |(theirs, data): &(PbKey, Vec<u8>)| {
            let raw = if dev.plain_cache {
                cached(dev, &stages, made, state, more, data).map(|(raw, _)| raw)
            } else {
                with_binary(dev, theirs, data, |b| create(dev, &stages, made, state, more, Some(b)))
            };
            raw.inspect(|_| counted(data))
        };
        if let Some(log) = store::log() {
            let key = key(modules, state, more, [dev.caps.depth_clip, dev.caps.conservative]);
            if let Some(p) = log.pipeline(&key) {
                match of_binary(&p) {
                    Ok(raw) => return Ok((raw, Some(key))),
                    Err(_) => log.forget(&key),
                }
            }
            let first = store::older().and_then(|s| s.get(&text_key(modules, state, more)));
            let (raw, p) = match first.and_then(|p| of_binary(&p).ok().map(|raw| (raw, Some(p)))) {
                Some(found) => found,
                None => compiled(dev, &stages, made, state, more)?,
            };
            if let Some((theirs, data)) = &p {
                log.put_pipeline(&key, theirs, data);
            }
            return Ok((raw, p.map(|_| key)));
        }
        let Some(store) = store::store() else { return Ok((create(dev, &stages, made, state, more, None)?, None)) };
        let key = text_key(modules, state, more);
        if let Some(p) = store.get(&key) {
            match of_binary(&p) {
                Ok(raw) => return Ok((raw, None)),
                Err(_) => store.forget(&key),
            }
        }
        let (raw, p) = compiled(dev, &stages, made, state, more)?;
        if let Some((theirs, data)) = p {
            store.put(&key, &theirs, &data);
        }
        Ok((raw, None))
    })?;
    Ok((of_raw(raw, state.is_none()), key.map(|key| Place { key, stages })))
}

/// The driver's binary in the `data` of an older pipeline cache that holds one pipeline: the ELF at its end.
fn elf_in(data: &[u8]) -> Option<&[u8]> {
    let elf = &data[data.windows(4).position(|w| w == b"\x7fELF")?..];
    let headers = u64::from_le_bytes(elf.get(0x28..0x30)?.try_into().ok()?);
    let [size, n] = [0x3A, 0x3C].map(|at| elf.get(at..at + 2).map_or(0, |b| u64::from(b[0]) | u64::from(b[1]) << 8));
    // (One that does not end where the data does is not alone, or not whole.)
    (headers.checked_add(size * n)? == elf.len() as u64).then_some(elf)
}

/// The pipeline kept under `place`, made without modules: with a binary the driver ignores those, and what is chained
/// to them (Vulkan 1.4, `VkPipelineBinaryInfoKHR`). None if there is none, or the driver will not have it like this;
/// [`pipeline_keyed`] then finds out whether it takes it with its modules.
pub fn kept(dev: &Arc<Device>, place: &Place, state: Option<&GraphicsState>) -> Option<Pipeline> {
    let (theirs, data) = store::log()?.pipeline(&place.key)?;
    // (Of an older cache the driver wants the modules, but the binary in it does without, under any key.)
    let (theirs, data) = if dev.plain_cache {
        let mut own = PbKey { key_size: 32, ..PbKey::default() };
        own.key[..32].copy_from_slice(&place.key);
        (own, elf_in(&data)?.to_vec())
    } else {
        (theirs, data)
    };
    let none = vec![vk::ShaderModule::null(); place.stages.len()];
    match with_binary(dev, &theirs, &data, |b| create(dev, &place.stages, &none, state, route_flags(dev), Some(b))) {
        Ok(raw) => {
            counted(&data);
            Some(of_raw(raw, state.is_none()))
        }
        Err(e) => {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| tracing::warn!("lgx: the driver does not take a kept pipeline without its modules ({e}); programs are translated for such ones"));
            None
        }
    }
}

/// Sends `words` as the push data of the programs that follow, from word 0.
///
/// # Safety
/// `cb` must be a recording command buffer of the device `heap` was loaded from.
pub unsafe fn push(heap: &ffi::HeapFns, cb: vk::CommandBuffer, words: &[u32]) {
    // SAFETY: same command buffer and data, starting at zero.
    unsafe { push_at(heap, cb, 0, words) };
}

/// # Safety
/// As for [`push`]. The nonempty range must fit the device push data limit.
pub unsafe fn push_at(heap: &ffi::HeapFns, cb: vk::CommandBuffer, first_word: u32, words: &[u32]) {
    let data = ffi::PushData { s_type: ffi::ST_PUSH_DATA, p_next: std::ptr::null(), offset: first_word * 4, data: words.as_ptr().cast(), size: size_of_val(words) };
    // SAFETY: per the caller; the words are read in the call.
    unsafe { (heap.push)(cb, &data) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_binary_in_an_older_cache_is_found_if_it_is_whole_and_alone() {
        let mut elf = vec![0u8; 64 + 128];
        elf[..4].copy_from_slice(b"\x7fELF");
        elf[0x28] = 64;
        (elf[0x3A], elf[0x3C]) = (64, 2);
        let data = [&[7u8; 112][..], &elf].concat();
        assert_eq!(elf_in(&data), Some(&elf[..]));
        assert_eq!(elf_in(&data[..data.len() - 1]), None);
        assert_eq!(elf_in(&[&data[..], &[0]].concat()), None);
        assert_eq!(elf_in(&data[..112]), None);
        assert_eq!(elf_in(&data[..130]), None);
    }

    #[test]
    fn full_subgroups_only_for_groups_of_whole_waves() {
        let module = |x: u32| [&[0x0723_0203, 0x1_0600, 0, 9, 0, 2 << 16 | 17, 1, 6 << 16 | 16, 4, 17][..], &[x, 8, 1]].concat();
        assert!(whole_waves(&module(64), 64) && whole_waves(&module(64), 32) && whole_waves(&module(32), 32));
        assert!(!whole_waves(&module(8), 64) && !whole_waves(&module(32), 64) && !whole_waves(&[], 32));
    }

    /// A state with every field set to something, no two targets or faces alike.
    fn full_state() -> GraphicsState {
        let face = |n: i32| StencilFace { fail: vk::StencilOp::from_raw(n), depth_fail: vk::StencilOp::from_raw(n + 1), pass: vk::StencilOp::from_raw(n + 2), compare: vk::CompareOp::from_raw(n + 3), read: 0x80, write: n as u8 };
        GraphicsState {
            topology: vk::PrimitiveTopology::LINE_LIST,
            cull: vk::CullModeFlags::BACK,
            front_ccw: true,
            wireframe: false,
            targets: vec![(vk::Format::R8G8B8A8_UNORM, Blend::ALPHA), (vk::Format::UNDEFINED, Blend::OPAQUE)],
            depth_format: vk::Format::D32_SFLOAT_S8_UINT,
            depth_test: true,
            depth_write: false,
            depth_compare: vk::CompareOp::GREATER,
            stencil: Some([face(0), face(2)]),
            depth_bias: Some(DepthBias::new(1.0, 0.5, -2.0)),
            depth_clip: true,
            conservative: false,
            samples: 4,
            rare: Rare { depth_bounds: true, sample_mask: Some(6), alpha_to_coverage: false, bias_at_draw: true },
        }
    }

    #[test]
    fn a_state_comes_back_from_its_bytes() {
        let bare = GraphicsState::simple(vk::Format::R16G16B16A16_SFLOAT, Blend::OPAQUE);
        for state in [full_state(), bare.clone(), GraphicsState { targets: Vec::new(), ..bare }] {
            let bytes = state_bytes(&state);
            assert_eq!(state_of(&bytes).unwrap(), state);
            assert!(state_of(&bytes[..bytes.len() - 4]).is_none());
        }
    }

    #[test]
    fn the_key_differs_with_everything_the_driver_is_given() {
        let state = full_state();
        let words = [7u32, 8, 9];
        let module = Module { stage: vk::ShaderStageFlags::VERTEX, words: &words, wave64: false };
        let of = |m: &[Module], s: Option<&GraphicsState>, more, caps| key(m, s, more, caps);
        let mut keys = vec![
            of(&[module], Some(&state), 0, [true, true]),
            of(&[module], Some(&state), 0, [false, true]),
            of(&[module], Some(&state), 0, [true, false]),
            of(&[module], Some(&state), 1, [true, true]),
            of(&[module], None, 0, [true, true]),
            of(&[module, module], Some(&state), 0, [true, true]),
            of(&[Module { wave64: true, ..module }], Some(&state), 0, [true, true]),
            of(&[Module { stage: vk::ShaderStageFlags::MESH_EXT, ..module }], Some(&state), 0, [true, true]),
            of(&[Module { words: &words[..2], ..module }], Some(&state), 0, [true, true]),
        ];
        // Every word of the state, one at a time.
        let bytes = state_bytes(&state);
        for at in (0..bytes.len()).step_by(4) {
            let mut b = bytes.clone();
            b[at] ^= 1;
            // (Not the number of targets, nor whether there is a stencil test, a bias or a sample mask: those move what follows,
            // or say whether it counts.)
            let Some(other) = state_of(&b).filter(|o| state_bytes(o) == b) else { continue };
            keys.push(of(&[module], Some(&other), 0, [true, true]));
        }
        assert!(keys.len() > 9 + 40, "{}", keys.len());
        let n = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), n);
    }
}
