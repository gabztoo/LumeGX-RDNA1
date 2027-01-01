//! Title list state calls: each one a store into the list's [`ListState`], no host
//! call. Slots are the older layout's ([`crate::obj::list`] places them in both tables).

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;

use super::state::{IndexBuffer, ListState, VertexBuffer};
use crate::obj::pso::{KIND_COMPUTE, KIND_GRAPHICS, Packet};
use crate::obj::{This, is_ours, list::state, root};

/// Console RTV descriptor stride.
const RTV_STRIDE: usize = 128;

#[inline]
fn s<'a>(this: This) -> &'a mut ListState {
    let s = state(this);
    s.stats.calls += 1;
    s
}

/// The title's slice of `n` items at `p` (empty for null).
///
/// # Safety
/// A non-null `p` points at `n` items the title passes for this call.
unsafe fn items<'a, T>(p: *const T, n: u32) -> &'a [T] {
    if p.is_null() || n == 0 {
        return &[];
    }
    // SAFETY: per the caller.
    unsafe { std::slice::from_raw_parts(p, n as usize) }
}

/// 0xa0 `IASetPrimitiveTopology`.
pub(crate) extern "system" fn set_topology(this: This, topology: u32) {
    s(this).topology = topology;
}

/// +0x470 (newer table only) the quad sample mask (`u64`), from the title's flush (0x140032520).
pub(crate) extern "system" fn set_quad_mask(this: This, mask: u64) {
    s(this).quad = mask;
}

/// 0xa8 `RSSetViewports`.
pub(crate) extern "system" fn set_viewports(this: This, n: u32, vps: *const D3D12_VIEWPORT) {
    let s = s(this);
    // SAFETY: the title passes `n` viewports.
    let v = unsafe { items(vps, n.min(16)) };
    s.viewports[..v.len()].copy_from_slice(v);
    s.n_viewports = v.len() as u8;
}

/// 0xb0 `RSSetScissorRects`.
pub(crate) extern "system" fn set_scissors(this: This, n: u32, rects: *const RECT) {
    let s = s(this);
    // SAFETY: the title passes `n` rectangles.
    let r = unsafe { items(rects, n.min(16)) };
    s.scissors[..r.len()].copy_from_slice(r);
    s.n_scissors = r.len() as u8;
}

/// 0xb8 `OMSetBlendFactor` (null: all ones).
pub(crate) extern "system" fn set_blend_factor(this: This, factor: *const [f32; 4]) {
    let s = s(this);
    // SAFETY: a non-null factor is four floats.
    s.fixed.blend = unsafe { factor.as_ref() }.copied().unwrap_or([1.0; 4]);
}

/// 0xc0 `OMSetStencilRef`.
pub(crate) extern "system" fn set_stencil_ref(this: This, value: u32) {
    s(this).fixed.stencil = value;
}

/// 0xc8 `SetPipelineState`: the pipeline's packet is copied to its bind point.
pub(crate) extern "system" fn set_pipeline(this: This, pso: This) {
    let s = s(this);
    if !is_ours(pso, crate::obj::pso::table()) {
        return;
    }
    // SAFETY: one of our pipelines: its packet is at +0x10, alive during the call.
    let packet: Packet = unsafe { pso.cast::<u8>().add(0x10).cast::<Packet>().read() };
    match packet[0] {
        KIND_GRAPHICS => s.g.packet = packet,
        KIND_COMPUTE => s.c.packet = packet,
        _ => {}
    }
}

/// 0x100 `SetDescriptorHeaps`: the title heaps (the host heaps are fixed).
pub(crate) extern "system" fn set_heaps(this: This, n: u32, heaps: *const This) {
    let s = s(this);
    // SAFETY: the title passes `n` heap pointers.
    for (i, &h) in unsafe { items(heaps, n.min(2)) }.iter().enumerate() {
        s.heaps[i] = h as usize;
    }
}

fn set_root(this: This, graphics: bool, rs: This) {
    let s = s(this);
    if let Some(layout) = root::layout(rs) {
        s.set_root(graphics, rs as usize, &layout);
    }
}

/// 0x108 `SetComputeRootSignature`.
pub(crate) extern "system" fn set_compute_root(this: This, rs: This) {
    set_root(this, false, rs);
}

/// 0x110 `SetGraphicsRootSignature`.
pub(crate) extern "system" fn set_graphics_root(this: This, rs: This) {
    set_root(this, true, rs);
}

/// 0x118 `SetComputeRootDescriptorTable`: the low 32 bits of the address.
pub(crate) extern "system" fn compute_table(this: This, param: u32, handle: u64) {
    s(this).c.write(param, 0, &[handle as u32]);
}

/// 0x120 `SetGraphicsRootDescriptorTable`.
pub(crate) extern "system" fn graphics_table(this: This, param: u32, handle: u64) {
    s(this).g.write(param, 0, &[handle as u32]);
}

/// 0x128 `SetComputeRoot32BitConstant`.
pub(crate) extern "system" fn compute_constant(this: This, param: u32, value: u32, offset: u32) {
    s(this).c.write(param, offset, &[value]);
}

/// 0x130 `SetGraphicsRoot32BitConstant`.
pub(crate) extern "system" fn graphics_constant(this: This, param: u32, value: u32, offset: u32) {
    s(this).g.write(param, offset, &[value]);
}

/// 0x138 `SetComputeRoot32BitConstants`.
pub(crate) extern "system" fn compute_constants(this: This, param: u32, n: u32, words: *const u32, offset: u32) {
    // SAFETY: the title passes `n` words.
    s(this).c.write(param, offset, unsafe { items(words, n) });
}

/// 0x140 `SetGraphicsRoot32BitConstants`.
pub(crate) extern "system" fn graphics_constants(this: This, param: u32, n: u32, words: *const u32, offset: u32) {
    // SAFETY: the title passes `n` words.
    s(this).g.write(param, offset, unsafe { items(words, n) });
}

/// 0x148, 0x158, 0x168 `SetComputeRoot{ConstantBuffer,ShaderResource,UnorderedAccess}View`: two words of the title
/// address (no rebasing: the program does it).
pub(crate) extern "system" fn compute_view(this: This, param: u32, va: u64) {
    s(this).c.write64(param, va);
}

/// 0x150, 0x160, 0x170 `SetGraphicsRoot{ConstantBuffer,ShaderResource,UnorderedAccess}View`.
pub(crate) extern "system" fn graphics_view(this: This, param: u32, va: u64) {
    s(this).g.write64(param, va);
}

/// 0x178 `IASetIndexBuffer` (null: none).
pub(crate) extern "system" fn set_index_buffer(this: This, view: *const IndexBuffer) {
    let s = s(this);
    // SAFETY: a non-null view is the title's.
    s.ib = unsafe { view.as_ref() }.copied().unwrap_or_default();
    crate::mem::moved::drawn(s.ib.va);
    // (Also with the same view: the title may have mapped other memory there by now.)
    s.held.place = None;
}

/// 0x180 `IASetVertexBuffers`: null views clear their slots.
pub(crate) extern "system" fn set_vertex_buffers(this: This, start: u32, n: u32, views: *const VertexBuffer) {
    let s = s(this);
    let start = start as usize;
    for i in 0..n as usize {
        let Some(slot) = s.vbs.get_mut(start + i) else { break };
        // SAFETY: a non-null array has `n` views.
        let vb = if views.is_null() { VertexBuffer::default() } else { unsafe { *views.add(i) } };
        if *slot != vb {
            crate::mem::moved::drawn(vb.va);
            *slot = vb;
            s.held.table = None;
        }
    }
}

/// 0x190 `OMSetRenderTargets(n, handles, single range, dsv)`: title handles kept, resolved at the draw.
pub(crate) extern "system" fn set_targets(this: This, n: u32, rts: *const usize, single: i32, dsv: *const usize) {
    let s = s(this);
    let n = n.min(8) as usize;
    let mut handles = [0usize; 8];
    if !rts.is_null() {
        for (i, h) in handles.iter_mut().enumerate().take(n) {
            // SAFETY: one handle (a single range) or `n` handles.
            *h = unsafe { if single != 0 { *rts + i * RTV_STRIDE } else { *rts.add(i) } };
        }
    }
    // SAFETY: a non-null DSV is one handle.
    let dsv = unsafe { dsv.as_ref() }.copied().unwrap_or(0);
    // (Also with the same handles: their slots may hold others by now.)
    s.bound = None;
    (s.rts, s.n_rt, s.dsv) = (handles, n as u8, dsv);
}

/// 0x220 (0x230 newer) `OMSetDepthBounds(min, max)`: the title's state flush 0x140032520 calls it when the bound
/// depth target's bounds change (`(*(vt + 560))(list, min, max)` with the floats from ctx+0x123F0).
pub(crate) extern "system" fn set_depth_bounds(this: This, min: f32, max: f32) {
    s(this).fixed.bounds = [min, max];
}
