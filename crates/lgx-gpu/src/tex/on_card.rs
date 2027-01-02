//! Card tests of depth textures through the title's calls: a small set of tools (draws, texel reads and writes with
//! SPIR-V programs of their own) and the tests. They skip without a card.

use std::sync::{Mutex, MutexGuard};

use ash::vk;
use lgx_vk::HostBuffer;
use lgx_vk::pipeline::{Blend, DepthBias, GraphicsState, Rare, StencilFace, glslc, with_graphics_ci};
use lgx_vk::submit::Submitter;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::desc::views::{Target, target};
use crate::host::Host;
use crate::obj::This;

pub const DEPTH: i32 = 2;
pub const UNORDERED: i32 = 4;

/// The card, one test at a time: images made by one test must not go into another's prologue.
pub struct Card {
    pub host: &'static Host,
    sub: Submitter,
    push: ash::khr::push_descriptor::Device,
    _one: MutexGuard<'static, ()>,
}

impl Card {
    pub fn get() -> Option<Card> {
        static ONE: Mutex<()> = Mutex::new(());
        let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(host) = crate::host::vk() else {
            eprintln!("skipped: no Vulkan card");
            return None;
        };
        let push = ash::khr::push_descriptor::Device::new(&host.dev.instance, &host.dev.raw);
        Some(Card { host, sub: Submitter::new(&host.dev).unwrap(), push, _one: one })
    }

    /// Records with `f` behind the pending image work, as a submission of the title's, and waits for it.
    pub fn run(&self, f: impl FnOnce(vk::CommandBuffer)) {
        let cmd = self.sub.begin().unwrap();
        let held = crate::tex::image::record_uploads(&self.host.dev.raw, cmd.cb);
        f(cmd.cb);
        let _ = crate::rec::freeze::kept(*self.host.dev.gfx.raw.lock().unwrap(), &[cmd.cb]);
        self.sub.submit_wait(cmd).unwrap();
        drop(held);
    }

    fn barrier(&self, cb: vk::CommandBuffer) {
        let all = vk::PipelineStageFlags2::ALL_COMMANDS;
        lgx_vk::submit::barrier(&self.host.dev.raw, cb, all, vk::AccessFlags2::MEMORY_WRITE, all, vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE);
    }

    /// Runs compute program `body` over `w` x `h` threads: `sampled` its `t` (`texture2D`, or `utexture2D` for `uint`),
    /// `stored` its `u` (declared by the body), `out_words` the words it may write as `o`.
    pub fn compute(&self, cb: vk::CommandBuffer, src: &str, sampled: vk::ImageView, stored: vk::ImageView, out: &HostBuffer, size: [u32; 2]) {
        let d = &self.host.dev.raw;
        let code = glslc(src, "comp").unwrap();
        // SAFETY: objects of this test, left to the process (a handful).
        unsafe {
            let of = |i, ty| vk::DescriptorSetLayoutBinding::default().binding(i).descriptor_type(ty).descriptor_count(1).stage_flags(vk::ShaderStageFlags::COMPUTE);
            let binds = [of(0, vk::DescriptorType::SAMPLED_IMAGE), of(1, vk::DescriptorType::STORAGE_IMAGE), of(2, vk::DescriptorType::STORAGE_BUFFER)];
            let set = d.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().flags(vk::DescriptorSetLayoutCreateFlags::PUSH_DESCRIPTOR_KHR).bindings(&binds), None).unwrap();
            let sets = [set];
            let layout = d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&sets), None).unwrap();
            let module = d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None).unwrap();
            let stage = vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::COMPUTE).module(module).name(c"main");
            let pipe = d.create_compute_pipelines(vk::PipelineCache::null(), &[vk::ComputePipelineCreateInfo::default().stage(stage).layout(layout)], None).unwrap()[0];
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, pipe);
            let image = |v| [vk::DescriptorImageInfo::default().image_view(v).image_layout(vk::ImageLayout::GENERAL)];
            let (t, u) = (image(sampled), image(stored));
            let o = [vk::DescriptorBufferInfo::default().buffer(out.buffer).range(vk::WHOLE_SIZE)];
            let write = |i| vk::WriteDescriptorSet::default().dst_binding(i);
            let mut writes = vec![write(2).descriptor_type(vk::DescriptorType::STORAGE_BUFFER).buffer_info(&o)];
            if sampled != vk::ImageView::null() {
                writes.push(write(0).descriptor_type(vk::DescriptorType::SAMPLED_IMAGE).image_info(&t));
            }
            if stored != vk::ImageView::null() {
                writes.push(write(1).descriptor_type(vk::DescriptorType::STORAGE_IMAGE).image_info(&u));
            }
            self.push.cmd_push_descriptor_set(cb, vk::PipelineBindPoint::COMPUTE, layout, 0, &writes);
            d.cmd_dispatch(cb, size[0], size[1], 1);
        }
        self.barrier(cb);
    }

    /// The texels of `view` (2D), four words each: float bits, or integers with `uint`.
    pub fn texels(&self, view: vk::ImageView, uint: bool, [w, h]: [u32; 2]) -> Vec<[u32; 4]> {
        let out = HostBuffer::new(&self.host.dev, u64::from(w * h) * 16, vk::BufferUsageFlags::STORAGE_BUFFER, false).unwrap();
        let (ty, fetch) = if uint { ("utexture2D", "texelFetch(t, at, 0)") } else { ("texture2D", "floatBitsToUint(texelFetch(t, at, 0))") };
        let src = format!(
            "#version 460\n#extension GL_EXT_samplerless_texture_functions : require\nlayout(local_size_x = 1) in;\nlayout(set = 0, binding = 0) uniform {ty} t;\nlayout(set = 0, binding = 2) buffer O {{ uvec4 o[]; }};\nvoid main() {{ ivec2 at = ivec2(gl_GlobalInvocationID.xy); o[at.y * {w} + at.x] = {fetch}; }}\n"
        );
        self.run(|cb| self.compute(cb, &src, view, vk::ImageView::null(), &out, [w, h]));
        // SAFETY: the buffer's words; the card is done.
        (0..(w * h) as usize).map(|i| unsafe { *out.ptr.cast::<[u32; 4]>().add(i) }).collect()
    }

    /// Draws one triangle over the whole of `depth` at depth `z`, cut to `rect` (x, y, width, height), with pipeline
    /// state `state` and stencil reference `reference`.
    pub fn draw(&self, cb: vk::CommandBuffer, depth: &Target, state: &GraphicsState, z: f32, reference: u32, rect: [u32; 4]) {
        let d = &self.host.dev.raw;
        let src = "#version 460\nlayout(push_constant) uniform P { float z; } p;\nvoid main() { gl_Position = vec4(vec2((gl_VertexIndex << 1) & 2, gl_VertexIndex & 2) * 2.0 - 1.0, p.z, 1.0); }\n";
        let code = glslc(src, "vert").unwrap();
        // SAFETY: as in `compute`; a pass over a live view.
        unsafe {
            let range = [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::VERTEX).size(4)];
            let layout = d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().push_constant_ranges(&range), None).unwrap();
            let module = d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None).unwrap();
            let stages = [vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::VERTEX).module(module).name(c"main")];
            let pipe = with_graphics_ci(&self.host.dev.caps, state, &stages, layout, false, std::ptr::null(), |ci| d.create_graphics_pipelines(vk::PipelineCache::null(), std::slice::from_ref(ci), None)).unwrap()[0];
            let area = vk::Rect2D { offset: vk::Offset2D::default(), extent: depth.extent };
            let at = vk::RenderingAttachmentInfo::default().image_view(depth.view.raw).image_layout(vk::ImageLayout::GENERAL).load_op(vk::AttachmentLoadOp::LOAD).store_op(vk::AttachmentStoreOp::STORE);
            let mut ri = vk::RenderingInfo::default().render_area(area).layer_count(1).depth_attachment(&at);
            if depth.image.aspect().contains(vk::ImageAspectFlags::STENCIL) {
                ri = ri.stencil_attachment(&at);
            }
            d.cmd_begin_rendering(cb, &ri);
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, pipe);
            d.cmd_set_viewport(cb, 0, &[vk::Viewport { x: 0.0, y: 0.0, width: depth.extent.width as f32, height: depth.extent.height as f32, min_depth: 0.0, max_depth: 1.0 }]);
            d.cmd_set_scissor(cb, 0, &[vk::Rect2D { offset: vk::Offset2D { x: rect[0] as i32, y: rect[1] as i32 }, extent: vk::Extent2D { width: rect[2], height: rect[3] } }]);
            d.cmd_set_blend_constants(cb, &[0.0; 4]);
            d.cmd_set_stencil_reference(cb, vk::StencilFaceFlags::FRONT_AND_BACK, reference);
            d.cmd_set_primitive_topology(cb, vk::PrimitiveTopology::TRIANGLE_LIST);
            if state.rare.depth_bounds {
                d.cmd_set_depth_bounds(cb, 0.25, 0.75);
            }
            d.cmd_push_constants(cb, layout, vk::ShaderStageFlags::VERTEX, 0, &z.to_ne_bytes());
            d.cmd_draw(cb, 3, 1, 0, 0);
            d.cmd_end_rendering(cb);
        }
        self.barrier(cb);
    }
}

/// A title texture made through the title's committed call, and its views.
pub struct Texture {
    pub this: This,
    dsv: Box<[u64; 16]>,
}

impl Texture {
    pub fn new(format: i32, flags: i32, size: [u32; 2], slices: u16) -> Texture {
        Texture::of(D3D12_RESOURCE_DIMENSION_TEXTURE2D, format, flags, size, slices)
    }

    pub fn of(kind: D3D12_RESOURCE_DIMENSION, format: i32, flags: i32, [w, h]: [u32; 2], slices: u16) -> Texture {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: kind,
            Width: u64::from(w),
            Height: h,
            DepthOrArraySize: slices,
            MipLevels: 1,
            Format: DXGI_FORMAT(format),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAGS(flags),
            ..Default::default()
        };
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let mut this: This = std::ptr::null();
        assert_eq!(crate::obj::resource::create_committed(std::ptr::null(), &heap, 0, &desc, 0, std::ptr::null(), &crate::obj::IID_UNKNOWN, &mut this), 0);
        Texture { this, dsv: Box::new([0; 16]) }
    }

    /// One the title places at address `va`, 2D with one mip.
    pub fn at(va: u64, format: i32, flags: i32, [w, h]: [u32; 2]) -> Texture {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(w),
            Height: h,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT(format),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAGS(flags),
            ..Default::default()
        };
        let mut this: This = std::ptr::null();
        assert_eq!(crate::obj::resource::create_at_address(std::ptr::null(), va, &desc, 0, std::ptr::null(), &crate::obj::IID_UNKNOWN, &mut this), 0);
        Texture { this, dsv: Box::new([0; 16]) }
    }

    /// The title lets go of it.
    pub fn release(self) {
        // SAFETY: the object's own vtable, its last reference.
        unsafe {
            let release = (*self.this.cast::<*const [usize; 3]>()).read()[2];
            std::mem::transmute::<usize, extern "system" fn(This) -> u32>(release)(self.this);
        }
    }

    pub fn image(&self) -> std::sync::Arc<crate::tex::CardImage> {
        crate::obj::resource::image(self.this).unwrap()
    }

    /// The title's handle of the depth view last made.
    pub fn slot(&self) -> usize {
        std::ptr::from_ref(&*self.dsv) as usize
    }

    /// The target behind a title depth view of `format` over `slice`.
    pub fn depth_view(&mut self, format: i32, slice: u32) -> Option<Target> {
        let desc = D3D12_DEPTH_STENCIL_VIEW_DESC {
            Format: DXGI_FORMAT(format),
            ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2DARRAY,
            Anonymous: D3D12_DEPTH_STENCIL_VIEW_DESC_0 { Texture2DArray: D3D12_TEX2D_ARRAY_DSV { MipSlice: 0, FirstArraySlice: slice, ArraySize: 1 } },
            ..Default::default()
        };
        let slot = std::ptr::from_mut(&mut *self.dsv) as u64;
        crate::desc::views::create_dsv(std::ptr::null(), self.this, &desc, slot);
        target(slot as usize)
    }

    /// The card view behind the title's unordered access view of `format`, `slice` and `plane`.
    pub fn unordered_view(&self, format: i32, slice: u32, plane: u32) -> vk::ImageView {
        let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT(format),
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2DARRAY,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2DArray: D3D12_TEX2D_ARRAY_UAV { MipSlice: 0, FirstArraySlice: slice, ArraySize: 1, PlaneSlice: plane } },
        };
        let mut slot = [0u32; 8];
        crate::desc::create::create_uav(std::ptr::null(), self.this, std::ptr::null(), &desc, slot.as_mut_ptr() as u64);
        assert_ne!(slot, [0; 8], "the title's slot holds a descriptor");
        let img = self.image();
        let (img, key) = crate::desc::create::uav_view(&img, Some(&desc));
        img.view(key).unwrap()
    }

    /// The title's barrier taking the part `range` of the texture from layout `before` to `after`.
    pub fn barrier(&self, cb: vk::CommandBuffer, before: u32, after: u32, range: [u32; 6]) {
        self.barrier_with(cb, before, after, range, 0);
    }

    pub fn barrier_with(&self, cb: vk::CommandBuffer, before: u32, after: u32, range: [u32; 6], flags: u32) {
        use crate::rec::barrier::{Group, Texture as Barrier, record_groups};
        let b = Barrier { layout_before: before, layout_after: after, resource: self.this as usize, range, flags, ..Default::default() };
        let mut s = crate::rec::ListState::new(0);
        s.record_into(Some(cb));
        record_groups(&mut s, &[Group { ty: 1, count: 1, barriers: (&raw const b).cast() }]);
        // (As at a list's end: a barrier may wait for the next work.)
        s.outside();
        assert!(s.texture_barriers);
    }

    /// The target behind a title render target view of `format` over `slice`.
    pub fn colour_view(&self, format: i32, slice: u32) -> Target {
        let desc = D3D12_RENDER_TARGET_VIEW_DESC {
            Format: DXGI_FORMAT(format),
            ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2DARRAY,
            Anonymous: D3D12_RENDER_TARGET_VIEW_DESC_0 { Texture2DArray: D3D12_TEX2D_ARRAY_RTV { MipSlice: 0, FirstArraySlice: slice, ArraySize: 1, PlaneSlice: 0 } },
        };
        let mut slot = [0u64; 16];
        let at = slot.as_mut_ptr() as usize;
        crate::desc::views::create_rtv(std::ptr::null(), self.this, &desc, at as u64);
        target(at).expect("a colour target")
    }

    /// Slice `k` alone, in the image's own format.
    fn slice(&self, k: u32) -> vk::ImageView {
        let key = crate::tex::image::ViewKey { format: vk::Format::UNDEFINED, view_type: vk::ImageViewType::TYPE_2D, mip: 0, mips: 1, layer: k, layers: 1, depth_only: false, stencil: false };
        self.image().view(key).unwrap()
    }

    /// The card view behind a title shader view of `format` (2D, one mip).
    pub fn shader_view(&self, format: i32) -> vk::ImageView {
        let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT(format),
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: crate::obj::placed_view::DEFAULT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } },
        };
        let mut slot = [0u32; 8];
        crate::desc::create::create_srv(std::ptr::null(), self.this, &desc, slot.as_mut_ptr() as u64);
        assert_ne!(slot, [0; 8], "the title's slot holds a descriptor");
        let img = self.image();
        img.view(crate::desc::create::srv_key(&img, Some(&desc))).unwrap()
    }
}

/// Depth-only pipeline state over `depth`: test `compare`, depth written.
pub fn depth_state(depth: &Target, compare: vk::CompareOp) -> GraphicsState {
    GraphicsState { targets: Vec::new(), depth_format: depth.format, depth_test: true, depth_write: true, depth_compare: compare, ..GraphicsState::simple(vk::Format::UNDEFINED, Blend::OPAQUE) }
}

/// Depth textures as the title makes them where shaders read them (typeless with the depth flag; 118 stays itself): a
/// clear and a draw through the depth view are what the sampled depth view reads.
#[test]
fn a_readable_depth_texture_is_cleared_drawn_and_sampled() {
    let Some(card) = Card::get() else { return };
    const W: u32 = 32;
    for (made, dsv, srv) in [(53, 55, 56), (39, 40, 41), (19, 20, 21), (118, 118, 119)] {
        let mut t = Texture::new(made, DEPTH, [W, W], 1);
        let depth = t.depth_view(dsv, 0).unwrap_or_else(|| panic!("format {made}: no depth target"));
        assert!(crate::tex::image::is_depth(depth.format), "format {made}");
        let view = t.shader_view(srv);
        card.run(|cb| {
            assert!(depth.clear_depth(cb, 3, 0.25, 0), "format {made}: cleared");
            card.draw(cb, &depth, &depth_state(&depth, vk::CompareOp::GREATER), 0.75, 0, [0, 0, W / 2, W]);
            card.draw(cb, &depth, &depth_state(&depth, vk::CompareOp::GREATER), 0.125, 0, [W / 4, 0, W, W]);
        });
        let got = card.texels(view, false, [W, W]);
        for (i, t) in got.iter().enumerate() {
            let want = if i as u32 % W < W / 2 { 0.75 } else { 0.25 };
            assert!((f32::from_bits(t[0]) - want).abs() < 1.0 / 65535.0, "format {made}, texel {i}: {} for {want}", f32::from_bits(t[0]));
        }
    }
    // Without the depth flag the same formats are colour textures, and a depth view of one is no target.
    let mut t = Texture::new(39, 1, [W, W], 1);
    assert_eq!(t.image().format, vk::Format::R32_SFLOAT);
    assert!(t.depth_view(40, 0).is_none());
}

/// Stencil as the title uses it: the G-buffer writes the material class through a write mask, later draws test one bit
/// and are kept out by it, and shaders read the plane in green.
#[test]
fn stencil_is_written_tested_and_read() {
    let Some(card) = Card::get() else { return };
    const W: u32 = 32;
    let (keep, replace) = (vk::StencilOp::KEEP, vk::StencilOp::REPLACE);
    for (made, dsv, srv, stencil) in [(19, 20, 21, 22), (118, 118, 119, 120)] {
        let mut t = Texture::new(made, DEPTH, [W, W], 1);
        let depth = t.depth_view(dsv, 0).unwrap();
        let (depths, stencils) = (t.shader_view(srv), t.shader_view(stencil));
        let state = |face: StencilFace| GraphicsState { stencil: Some([face; 2]), ..depth_state(&depth, vk::CompareOp::ALWAYS) };
        let write = StencilFace { fail: keep, depth_fail: keep, pass: replace, compare: vk::CompareOp::ALWAYS, read: 0xff, write: 0x7f };
        let all = StencilFace { write: 0xff, ..write };
        // passes where bit 7 differs from the reference's; writes bits 0-6
        let bit = StencilFace { compare: vk::CompareOp::NOT_EQUAL, read: 0x80, ..write };
        let invert = StencilFace { pass: vk::StencilOp::INVERT, write: 0x0f, ..write };
        card.run(|cb| {
            assert!(depth.clear_depth(cb, 3, 0.0, 7));
            card.draw(cb, &depth, &state(all), 0.25, 0x83, [0, 0, W / 2, W]);
            card.draw(cb, &depth, &state(write), 0.5, 0xff, [0, 0, W, W / 4]);
            card.draw(cb, &depth, &state(bit), 0.75, 0x82, [0, W / 2, W, W / 4]);
            card.draw(cb, &depth, &state(invert), 1.0, 0, [0, 3 * W / 4, W, W / 4]);
        });
        let (z, s) = (card.texels(depths, false, [W, W]), card.texels(stencils, true, [W, W]));
        for i in 0..(W * W) as usize {
            let (left, row) = (i as u32 % W < W / 2, i as u32 / W / (W / 4));
            let (want, at) = match (row, left) {
                (0, true) => (0xff, 0.5),
                (0, false) => (0x7f, 0.5),
                (1, true) => (0x83, 0.25),
                (1, false) => (7, 0.0),
                (2, true) => (0x83, 0.25), // kept out: bit 7 is set
                (2, false) => (0x02, 0.75),
                (_, true) => (0x8c, 1.0),
                (_, false) => (0x08, 1.0),
            };
            assert_eq!(s[i][1], want, "format {made}, texel {i}: stencil");
            assert!((f32::from_bits(z[i][0]) - at).abs() < 1.0 / 65535.0, "format {made}, texel {i}: depth {} for {at}", f32::from_bits(z[i][0]));
        }
    }
}

/// Depth bias moves what is drawn by its units; with clipping off a caster before the near plane is drawn at the near
/// plane, with it on it is cut away.
#[test]
fn depth_bias_and_clipping() {
    let Some(card) = Card::get() else { return };
    const W: u32 = 16;
    // a tenth of the range in each format's units
    for (made, dsv, srv, tenth) in [(53, 55, 56, 6553.6), (118, 118, 119, 6553.6), (39, 40, 41, 1677721.6)] {
        let mut t = Texture::new(made, DEPTH, [W, W], 1);
        let depth = t.depth_view(dsv, 0).unwrap();
        let view = t.shader_view(srv);
        let plain = depth_state(&depth, vk::CompareOp::ALWAYS);
        let near = |clip| GraphicsState { depth_clip: clip, ..plain.clone() };
        let bias = |clamp| GraphicsState { depth_bias: Some(DepthBias::new(tenth, clamp, 0.0)), ..plain.clone() };
        // The same bias, its values set at the draw.
        let at_draw = GraphicsState { rare: Rare { bias_at_draw: true, ..Default::default() }, ..plain.clone() };
        let set = |cb, clamp| {
            // SAFETY: a recording command buffer.
            unsafe { card.host.dev.raw.cmd_set_depth_bias(cb, tenth * lgx_vk::pipeline::bias_unit(&card.host.dev.caps, depth.format), clamp, 0.0) };
        };
        card.run(|cb| {
            assert!(depth.clear_depth(cb, 1, 1.0, 0));
            let row = |k: u32| [0, 2 * k, W, 2];
            card.draw(cb, &depth, &near(true), -0.5, 0, row(0));
            card.draw(cb, &depth, &near(false), -0.5, 0, row(1));
            card.draw(cb, &depth, &bias(0.0), 0.5, 0, row(2));
            card.draw(cb, &depth, &bias(0.05), 0.5, 0, row(3));
            set(cb, 0.0);
            card.draw(cb, &depth, &at_draw, 0.5, 0, row(4));
            set(cb, 0.05);
            card.draw(cb, &depth, &at_draw, 0.5, 0, row(5));
        });
        let got = card.texels(view, false, [W, W]);
        for (row, want) in [1.0, 0.0, 0.6, 0.55, 0.6, 0.55].into_iter().enumerate() {
            let z = f32::from_bits(got[(2 * row as u32 * W) as usize][0]);
            assert!((z - want).abs() < 0.001, "format {made}, row {row}: {z} for {want}");
        }
    }
}

/// Depth held outside the bounds (0.25 to 0.75 in [`Card::draw`]) keeps a draw out; a sample mask of nothing keeps
/// everything out; edges alone leave a triangle's inside as it was.
#[test]
fn bounds_masks_and_edges() {
    let Some(card) = Card::get() else { return };
    if !card.host.dev.caps.depth_bounds || !card.host.dev.caps.wireframe {
        return println!("skipped: the card has no depth bounds or no edges");
    }
    const W: u32 = 16;
    let mut t = Texture::new(39, DEPTH, [W, W], 1);
    let depth = t.depth_view(40, 0).unwrap();
    let view = t.shader_view(41);
    let plain = depth_state(&depth, vk::CompareOp::ALWAYS);
    let rare = |rare| GraphicsState { rare, ..plain.clone() };
    let bounds = rare(Rare { depth_bounds: true, ..Default::default() });
    card.run(|cb| {
        assert!(depth.clear_depth(cb, 1, 0.5, 0));
        let row = |k: u32| [0, 4 * k, W, 4];
        card.draw(cb, &depth, &plain, 0.9, 0, row(0));
        card.draw(cb, &depth, &bounds, 0.1, 0, [0, 0, W, 8]);
        card.draw(cb, &depth, &rare(Rare { sample_mask: Some(0), ..Default::default() }), 0.1, 0, row(2));
        card.draw(cb, &depth, &GraphicsState { wireframe: true, ..plain.clone() }, 0.1, 0, row(3));
    });
    let got = card.texels(view, false, [W, W]);
    for (row, want) in [0.9, 0.1, 0.5, 0.5].into_iter().enumerate() {
        // (A texel of the triangle's inside: its edges run along the target's sides.)
        let z = f32::from_bits(got[(4 * row as u32 * W + W + W / 2) as usize][0]);
        assert!((z - want).abs() < 0.001, "row {row}: {z} for {want}");
    }
}

const WHOLE: [u32; 6] = [u32::MAX, 0, 0, 0, 0, 0];

/// A program that stores `value` (GLSL) at each texel (`at`) of its image, moved by `offset`.
fn store(ty: &str, offset: [u32; 2], value: &str) -> String {
    format!(
        "#version 460\nlayout(local_size_x = 1) in;\nlayout(set = 0, binding = 1) uniform writeonly {ty} u;\nvoid main() {{ ivec2 at = ivec2(gl_GlobalInvocationID.xy) + ivec2({}, {}); imageStore(u, ivec3(at, 0), {value}); }}\n",
        offset[0], offset[1]
    )
}

/// The tiled lighting's way: programs write a pixel's class into the depth plane (class / 65535) and a value into the
/// stencil plane of a console 16-bit depth-stencil surface, and draws then test depth EQUAL against each class. The
/// part no program writes keeps what the depth image held.
#[test]
fn programs_write_both_planes_and_draws_test_them() {
    let Some(card) = Card::get() else { return };
    const W: u32 = 32;
    let none = HostBuffer::new(&card.host.dev, 64, vk::BufferUsageFlags::STORAGE_BUFFER, false).unwrap();
    // The vertex programs' step: 1/65535 as a float.
    let step = f32::from_bits(0x3780_0080);
    // (the title's views of the two planes name them by format or by plane)
    for (depth_format, stencil_format) in [(118, 118), (56, 62), (57, 120)] {
        let mut t = Texture::new(118, DEPTH | UNORDERED, [W, W], 1);
        let depth = t.depth_view(118, 0).unwrap();
        let (classes, marks) = (t.unordered_view(depth_format, 0, 0), t.unordered_view(stencil_format, 0, 1));
        let (depths, stencils) = (t.shader_view(119), t.shader_view(120));
        let unorm = depth_format != 57;
        let class = "uint(at.x) % 8u + 8u * (uint(at.y) % 4u)";
        let classes_src = if unorm { store("image2DArray", [W / 2, 0], &format!("vec4(float({class}) / 65535.0)")) } else { store("uimage2DArray", [W / 2, 0], &format!("uvec4({class})")) };
        let marks_src = store("uimage2DArray", [W / 2, 0], "uvec4(at.y)");
        let face = StencilFace { fail: vk::StencilOp::KEEP, depth_fail: vk::StencilOp::KEEP, pass: vk::StencilOp::REPLACE, compare: vk::CompareOp::ALWAYS, read: 0xff, write: 0x80 };
        let equal = GraphicsState { depth_write: false, stencil: Some([face; 2]), ..depth_state(&depth, vk::CompareOp::EQUAL) };
        card.run(|cb| {
            assert!(depth.clear_depth(cb, 3, 0.5, 0x55));
            t.barrier(cb, 4, 3, WHOLE);
            card.compute(cb, &classes_src, vk::ImageView::null(), classes, &none, [W / 2, W]);
            card.compute(cb, &marks_src, vk::ImageView::null(), marks, &none, [W / 2, W]);
            t.barrier(cb, 3, 4, WHOLE);
            for class in 0..29 {
                card.draw(cb, &depth, &equal, class as f32 * step, 0x80, [0, 0, W, W]);
            }
        });
        let (z, s) = (card.texels(depths, false, [W, W]), card.texels(stencils, true, [W, W]));
        for i in 0..W * W {
            let (x, y) = (i % W, i / W);
            let (z, s) = (f32::from_bits(z[i as usize][0]), s[i as usize][1]);
            if x < W / 2 {
                assert!((z - 0.5).abs() < 1.0 / 65535.0 && s == 0x55, "({x}, {y}): {z} {s:#x}, as cleared");
            } else {
                let class = x % 8 + 8 * (y % 4);
                assert_eq!((z * 65535.0).round() as u32, class, "({x}, {y})");
                assert_eq!(s, y | if class < 29 { 0x80 } else { 0 }, "({x}, {y}), class {class}: every class but the last three drawn");
            }
        }
    }
}

/// The cached shadows' way: slices of a 16-bit depth texture (and a 32-bit one) written by programs, the barriers
/// naming one slice at a time; a slice in depth use is not touched by another's.
#[test]
fn programs_write_slices_of_a_depth_texture() {
    let Some(card) = Card::get() else { return };
    const W: u32 = 16;
    let none = HostBuffer::new(&card.host.dev, 64, vk::BufferUsageFlags::STORAGE_BUFFER, false).unwrap();
    for (made, dsv, typed) in [(53, 55, 56), (39, 40, 41)] {
        let mut t = Texture::new(made, DEPTH | UNORDERED, [W, W], 3);
        let slices: Vec<_> = (0..3).map(|k| t.depth_view(dsv, k).unwrap()).collect();
        let views: Vec<_> = (0..3).map(|k| t.unordered_view(if k == 0 { 0 } else { typed }, k, 0)).collect();
        let part = |k| [0, 1, k, 1, 0, 1];
        card.run(|cb| {
            assert!(slices.iter().all(|s| s.clear_depth(cb, 1, 0.25, 0)), "each slice by its own view");
            for k in [0, 2] {
                t.barrier(cb, 6, 3, part(k));
                card.compute(cb, &store("image2DArray", [0, 0], &format!("vec4({}.0 / 8.0)", k + 4)), vk::ImageView::null(), views[k as usize], &none, [W / 2, W]);
            }
            // Drawn while its neighbours are the programs': kept.
            card.draw(cb, &slices[1], &depth_state(&slices[1], vk::CompareOp::ALWAYS), 0.875, 0, [0, 0, W, W]);
            t.barrier(cb, 3, 6, part(0));
            t.barrier(cb, 3, 6, part(2));
        });
        let img = t.image();
        for (k, left, right) in [(0, 0.5, 0.25), (1, 0.875, 0.875), (2, 0.75, 0.25)] {
            let key = crate::tex::image::ViewKey { format: vk::Format::UNDEFINED, view_type: vk::ImageViewType::TYPE_2D, mip: 0, mips: 1, layer: k, layers: 1, depth_only: true, stencil: false };
            for (i, t) in card.texels(img.view(key).unwrap(), false, [W, W]).iter().enumerate() {
                let want = if i as u32 % W < W / 2 { left } else { right };
                assert!((f32::from_bits(t[0]) - want).abs() < 1.0 / 65535.0, "format {made}, slice {k}, texel {i}: {} for {want}", f32::from_bits(t[0]));
            }
        }
    }
}

/// What a barrier's range names: everything, a subresource by its index, or mips, slices and planes.
#[test]
fn barrier_parts() {
    use crate::tex::twins::Part;
    let Some(_card) = Card::get() else { return };
    let img = Texture::new(118, DEPTH | UNORDERED, [16, 16], 3).image();
    let part = |m, l, p| Part { mips: m, layers: l, planes: p };
    assert_eq!(Part::of_range(&img, WHOLE), part(0..1, 0..3, 0..2));
    assert_eq!(Part::of_range(&img, [4, 0, 0, 0, 0, 0]), part(0..1, 1..2, 1..2), "slice 1 of the stencil plane");
    assert_eq!(Part::of_range(&img, [0, 1, 2, 1, 0, 1]), part(0..1, 2..3, 0..1));
    assert_eq!(Part::of_range(&img, [0, 9, 1, u32::MAX, 0, 2]), part(0..1, 1..3, 0..2), "held to the texture");
}

/// A draw with no target at all: its pixel program counts itself into a buffer, once for each pixel the viewport and
/// scissor let through; a sliver no pixel's centre lies in counts only with conservative raster.
#[test]
fn a_draw_without_targets_writes_a_buffer() {
    let Some(card) = Card::get() else { return };
    let d = &card.host.dev.raw;
    let head = "#version 460\n#extension GL_EXT_buffer_reference : require\n#extension GL_EXT_buffer_reference_uvec2 : require\nlayout(buffer_reference, std430, buffer_reference_align = 4) buffer W { uint w[]; };\nlayout(push_constant) uniform P { uvec2 at; uint word; float width; } p;\n";
    let vs = format!("{head}void main() {{ gl_Position = vec4((gl_VertexIndex & 1) * p.width - 1.0, (gl_VertexIndex >> 1) * 4.0 - 1.0, 0.5, 1.0); }}\n");
    let fs = format!("{head}void main() {{ atomicAdd(W(p.at).w[p.word], 1u); }}\n");
    let out = HostBuffer::new(&card.host.dev, 64, vk::BufferUsageFlags::STORAGE_BUFFER, false).unwrap();
    // SAFETY: 16 words of the buffer; objects of this test, left to the process.
    unsafe { out.ptr.cast::<[u32; 16]>().write([0; 16]) };
    let state = GraphicsState { targets: Vec::new(), ..GraphicsState::simple(vk::Format::UNDEFINED, Blend::OPAQUE) };
    card.run(|cb| unsafe {
        let both = vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT;
        let range = [vk::PushConstantRange::default().stage_flags(both).size(16)];
        let layout = d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().push_constant_ranges(&range), None).unwrap();
        let module = |src: &str, stage| d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&glslc(src, stage).unwrap()), None).unwrap();
        let stage = |s, m| vk::PipelineShaderStageCreateInfo::default().stage(s).module(m).name(c"main");
        let stages = [stage(vk::ShaderStageFlags::VERTEX, module(&vs, "vert")), stage(vk::ShaderStageFlags::FRAGMENT, module(&fs, "frag"))];
        // the whole of the viewport, then a sliver a tenth of a pixel wide at its left edge without and with
        // conservative raster
        for (word, width, conservative) in [(0u32, 4.0f32, false), (1, 4.0 * 0.1 / 64.0, false), (2, 4.0 * 0.1 / 64.0, true)] {
            let state = GraphicsState { conservative, ..state.clone() };
            let pipe = with_graphics_ci(&card.host.dev.caps, &state, &stages, layout, false, std::ptr::null(), |ci| d.create_graphics_pipelines(vk::PipelineCache::null(), std::slice::from_ref(ci), None)).unwrap()[0];
            let area = vk::Rect2D { offset: vk::Offset2D::default(), extent: vk::Extent2D { width: 64, height: 32 } };
            d.cmd_begin_rendering(cb, &vk::RenderingInfo::default().render_area(area).layer_count(1));
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, pipe);
            d.cmd_set_viewport(cb, 0, &[vk::Viewport { x: 0.0, y: 0.0, width: 64.0, height: 32.0, min_depth: 0.0, max_depth: 1.0 }]);
            d.cmd_set_scissor(cb, 0, &[vk::Rect2D { extent: vk::Extent2D { width: 64, height: 16 }, ..area }]);
            d.cmd_set_blend_constants(cb, &[0.0; 4]);
            d.cmd_set_stencil_reference(cb, vk::StencilFaceFlags::FRONT_AND_BACK, 0);
            d.cmd_set_primitive_topology(cb, vk::PrimitiveTopology::TRIANGLE_LIST);
            let push = [out.addr as u32, (out.addr >> 32) as u32, word, width.to_bits()];
            d.cmd_push_constants(cb, layout, both, 0, std::slice::from_raw_parts(push.as_ptr().cast(), 16));
            d.cmd_draw(cb, 3, 1, 0, 0);
            d.cmd_end_rendering(cb);
        }
        card.barrier(cb);
    });
    // SAFETY: as above; the card is done.
    let got = unsafe { out.ptr.cast::<[u32; 3]>().read() };
    assert_eq!((got[0], got[1]), (64 * 16, 0));
    assert!((16..=32).contains(&got[2]), "conservative: {} pixels for a sliver over 16 rows", got[2]);
}

/// An image starts as zeros, as the title's do, also in memory another one left full: a program that reads one before
/// its writer ran must not find lists of anything there.
#[test]
fn a_new_image_is_zeros_where_a_full_one_was() {
    let Some(card) = Card::get() else { return };
    const W: u32 = 512;
    let out = HostBuffer::new(&card.host.dev, 16, vk::BufferUsageFlags::STORAGE_BUFFER, false).unwrap();
    let fill = "#version 460\nlayout(local_size_x = 1) in;\nlayout(set = 0, binding = 1, rgba8) uniform writeonly image2D u;\nvoid main() { imageStore(u, ivec2(gl_GlobalInvocationID.xy), vec4(1.0)); }\n";
    for round in 0..4 {
        let t = Texture::new(28, UNORDERED, [W, W], 1);
        let got = card.texels(t.shader_view(28), false, [W, W]);
        assert_eq!(got.iter().filter(|x| **x != [0; 4]).count(), 0, "round {round}");
        card.run(|cb| card.compute(cb, fill, vk::ImageView::null(), t.unordered_view(28, 0, 0), &out, [W, W]));
        assert_eq!(card.texels(t.shader_view(28), false, [1, 1])[0], [1.0f32.to_bits(); 4], "filled");
        // The title lets it go: its memory is the next one's.
        // SAFETY: the object's own vtable, its last reference; the card is done with it.
        unsafe {
            let release = (*t.this.cast::<*const [usize; 3]>()).read()[2];
            std::mem::transmute::<usize, extern "system" fn(This) -> u32>(release)(t.this);
        }
        crate::obj::resource::forget_released();
        crate::mem::retire::collect(&card.host.dev.raw);
    }
}

const RENDER: i32 = 1;

/// A clear reaches the slice its view names, converts to integers for one, and a barrier's discard empties the slices
/// it names: the next user finds zeros there and nowhere else.
#[test]
fn clears_and_discards_keep_to_their_slices() {
    let Some(card) = Card::get() else { return };
    const W: u32 = 16;
    // R8G8B8A8_UNORM and R32_UINT
    for (format, integer) in [(28, false), (42, true)] {
        let t = Texture::new(format, RENDER | UNORDERED, [W, W], 4);
        let of = |k: u32| if integer { 1000.0 + k as f32 } else { k as f32 / 4.0 };
        let targets: Vec<_> = (0..4).map(|k| t.colour_view(format, k)).collect();
        let first = |k| card.texels(t.slice(k), integer, [W, W]).into_iter().map(|x| if integer { x[0] as f32 } else { f32::from_bits(x[0]) }).collect::<Vec<_>>();
        card.run(|cb| (1..4).for_each(|k| assert!(targets[k as usize].clear_colour(cb, [of(k); 4]))));
        let near = |k: u32, want: f32| first(k).iter().all(|x| (x - want).abs() < 0.005);
        assert!(near(0, 0.0), "format {format}: the slice no view named");
        (1..4).for_each(|k| assert!(near(k, of(k)), "format {format}, slice {k}"));
        card.run(|cb| t.barrier_with(cb, u32::MAX, 3, [0, 1, 2, 1, 0, 1], 1));
        for (k, want) in [(1, of(1)), (2, 0.0), (3, of(3))] {
            assert!(near(k, want), "format {format}, slice {k} after the discard of slice 2");
        }
    }
}

/// Of two textures over one address the newer is the one there, and the older's end does not take it away.
#[test]
fn the_newer_of_two_images_at_an_address_stays() {
    use crate::tex::image::{at, track, untrack};
    let Some(_card) = Card::get() else { return };
    const VA: u64 = 0x33_0000_0000;
    let [a, b] = [16, 32].map(|w| Texture::new(28, UNORDERED, [w, w], 1).image());
    let there = || at(VA).map(|i| i.desc.Width);
    track(VA, 0x1000, &a);
    track(VA, 0x4000, &b);
    assert_eq!(there(), Some(32));
    untrack(VA, &a);
    assert_eq!(there(), Some(32), "the older one went");
    untrack(VA, &b);
    assert_eq!(there(), None);
}
