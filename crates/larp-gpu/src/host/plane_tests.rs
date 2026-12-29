//! `LARP_TWIN_BEHIND`: one pass gives a depth texture what a copy of the stencil plane and the pass of
//! the depth plane give it. On the system's software device, or with `LARP_TEST_ON_CARD=1` on the largest card.

use super::*;
use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_12_0, D3D_PRIMITIVE_TOPOLOGY};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};

const WIDTH: u32 = 256;
const HEIGHT: u32 = 256;

struct Bench {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    list: ID3D12GraphicsCommandList,
}

fn texel(format: i32) -> usize {
    match format {
        60 => 1,
        53 => 2,
        _ => 4,
    }
}

impl Bench {
    fn new() -> Bench {
        let on_card = std::env::var("LARP_TEST_ON_CARD").is_ok_and(|v| v == "1");
        // SAFETY: plain creations on the adapter.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
            let adapter: IDXGIAdapter =
                if on_card { crate::uppack::largest_card(&factory) } else { factory.EnumWarpAdapter().expect("the software adapter") };
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device");
            let device = device.expect("a device");
            let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
            Bench {
                queue: device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).expect("a queue"),
                list: device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).expect("a list"),
                device,
            }
        }
    }

    fn made(&self, kind: D3D12_HEAP_TYPE, desc: D3D12_RESOURCE_DESC, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
        let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: a plain creation.
        unsafe { self.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made) }.expect("made");
        made.expect("made")
    }

    fn buffer(&self, kind: D3D12_HEAP_TYPE, bytes: usize, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes as u64,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        self.made(kind, desc, state)
    }

    fn texture(&self, format: i32, flags: D3D12_RESOURCE_FLAGS, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(WIDTH),
            Height: HEIGHT,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT(format),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: flags,
            ..Default::default()
        };
        self.made(D3D12_HEAP_TYPE_DEFAULT, desc, state)
    }

    /// Plane `plane` of `texture` and a buffer of its layout, as places of a copy.
    fn places<'a>(&self, texture: &'a ID3D12Resource, plane: u32, buffer: &'a ID3D12Resource) -> [D3D12_TEXTURE_COPY_LOCATION; 2] {
        let mut row = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        // SAFETY: a plain query; borrowed pointers the locations never release.
        unsafe {
            self.device.GetCopyableFootprints(&texture.GetDesc(), plane, 1, 0, Some(&mut row), None, None, None);
            [
                D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(texture),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: plane },
                },
                D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(buffer),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: row },
                },
            ]
        }
    }

    /// A twin of `format` that holds `bytes`, and the buffer they came through.
    fn twin(&self, format: i32, bytes: &[u8]) -> [ID3D12Resource; 2] {
        let pitch = (WIDTH as usize * texel(format)).next_multiple_of(256);
        let up = self.buffer(D3D12_HEAP_TYPE_UPLOAD, pitch * HEIGHT as usize, D3D12_RESOURCE_STATE_GENERIC_READ);
        let twin = self.texture(format, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_DEST);
        let [to, from] = self.places(&twin, 0, &up);
        // SAFETY: the buffer is as big as the rows written; an open list and live resources.
        unsafe {
            let mut at = std::ptr::null_mut();
            up.Map(0, None, Some(&mut at)).expect("mapped");
            for (y, row) in bytes.chunks(WIDTH as usize * texel(format)).enumerate() {
                std::ptr::copy_nonoverlapping(row.as_ptr(), at.cast::<u8>().add(y * pitch), row.len());
            }
            up.Unmap(0, None);
            self.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            self.list.ResourceBarrier(&[transition(&twin, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE)]);
        }
        [twin, up]
    }

    /// The pass over all of `depth`, a depth target now, from `plane` and with `stencil` that too. What must
    /// live until the list has run.
    fn pass(&self, depth: &ID3D12Resource, plane: &ID3D12Resource, stencil: Option<&ID3D12Resource>) -> Vec<windows::core::IUnknown> {
        // SAFETY: an open list, live resources, views in heaps returned to the caller.
        unsafe {
            let (steps, format) = plane_kind(depth.GetDesc().Format, plane.GetDesc().Format);
            let (root, pipeline) = PlanePass::make(&self.device, steps, format, stencil.is_some()).expect("a pipeline");
            let heap = |kind, count, flags| -> ID3D12DescriptorHeap {
                self.device
                    .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: kind, NumDescriptors: count, Flags: flags, NodeMask: 0 })
                    .expect("a heap of views")
            };
            let views = heap(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 2, D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE);
            let targets = heap(D3D12_DESCRIPTOR_HEAP_TYPE_DSV, 1, D3D12_DESCRIPTOR_HEAP_FLAG_NONE);
            let step = self.device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            let seen = |format: i32| D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT(format),
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2DARRAY,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2DArray: D3D12_TEX2D_ARRAY_SRV { MipLevels: 1, ArraySize: 1, ..Default::default() },
                },
            };
            let first = views.GetCPUDescriptorHandleForHeapStart();
            self.device.CreateShaderResourceView(plane, Some(&seen(if steps { 57 } else { 41 })), first);
            if let Some(stencil) = stencil {
                let beside = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: first.ptr + step };
                self.device.CreateShaderResourceView(stencil, Some(&seen(R8_UINT)), beside);
            }
            let target = targets.GetCPUDescriptorHandleForHeapStart();
            let view = D3D12_DEPTH_STENCIL_VIEW_DESC { Format: format, ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D, ..Default::default() };
            self.device.CreateDepthStencilView(depth, Some(&view), target);
            let l = &self.list;
            l.SetDescriptorHeaps(&[Some(views.clone())]);
            l.SetGraphicsRootSignature(&root);
            l.SetPipelineState(&pipeline);
            l.SetGraphicsRootDescriptorTable(0, views.GetGPUDescriptorHandleForHeapStart());
            l.OMSetRenderTargets(0, None, false, Some(&target));
            l.RSSetViewports(&[D3D12_VIEWPORT { Width: WIDTH as f32, Height: HEIGHT as f32, MaxDepth: 1.0, ..Default::default() }]);
            l.RSSetScissorRects(&[RECT { left: 0, top: 0, right: WIDTH as i32, bottom: HEIGHT as i32 }]);
            l.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY(4));
            l.DrawInstanced(3, 1, 0, 0);
            [views.cast(), targets.cast(), root.cast(), pipeline.cast()].into_iter().map(|x| x.expect("an object")).collect()
        }
    }

    fn run(&self) {
        // SAFETY: what the list names lives in the caller until this returns.
        unsafe {
            self.list.Close().expect("the list closes");
            self.queue.ExecuteCommandLists(&[Some(self.list.cast().expect("a list"))]);
            let fence: ID3D12Fence = self.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
            self.queue.Signal(&fence, 1).expect("a signal");
            // (No event: the call waits.)
            fence.SetEventOnCompletion(1, windows::Win32::Foundation::HANDLE::default()).expect("the wait");
            self.device.GetDeviceRemovedReason().expect("the device is there");
        }
    }
}

/// For the console's 16-bit steps and for floats, in both depth-stencil families: the planes of one pass
/// against the stencil plane copied through a buffer and the depth plane's own pass, bit for bit.
#[test]
fn one_pass_writes_what_the_copy_and_the_pass_write() {
    let _one = crate::softdevice::one();
    for (family, plane_format) in [(44, 53), (19, 53), (19, 39)] {
        let b = Bench::new();
        let options = crate::caps::ask::<D3D12_FEATURE_DATA_D3D12_OPTIONS>(&b.device, D3D12_FEATURE_D3D12_OPTIONS).expect("options");
        assert!(options.PSSpecifiedStencilRefSupported.as_bool());
        let count = WIDTH * HEIGHT;
        // Every step there is; every stencil value many times, not in step with the depth.
        let depths: Vec<u8> = (0..count)
            .flat_map(|i| if plane_format == 53 { (i as u16).to_le_bytes().to_vec() } else { (i as f32 / count as f32).to_le_bytes().to_vec() })
            .collect();
        let stencils: Vec<u8> = (0..count).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        let [plane, _plane_up] = b.twin(plane_format, &depths);
        let [stencil, stencil_up] = b.twin(60, &stencils);

        let depth = || b.texture(family, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_STATE_COPY_DEST);
        let (one, two) = (depth(), depth());
        let [to, _] = b.places(&two, 1, &stencil_up);
        let [_, from] = b.places(&stencil, 0, &stencil_up);
        // SAFETY: an open list and live resources.
        unsafe { b.list.CopyTextureRegion(&to, 0, 0, 0, &from, None) };
        let turn = |from, to| {
            // SAFETY: as above.
            unsafe { b.list.ResourceBarrier(&[transition(&one, from, to), transition(&two, from, to)]) };
        };
        turn(D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_DEPTH_WRITE);
        let _held = (b.pass(&one, &plane, Some(&stencil)), b.pass(&two, &plane, None));
        turn(D3D12_RESOURCE_STATE_DEPTH_WRITE, D3D12_RESOURCE_STATE_COPY_SOURCE);
        let backs: Vec<(ID3D12Resource, usize)> = [(&one, 0), (&one, 1), (&two, 0), (&two, 1)]
            .into_iter()
            .map(|(texture, plane)| {
                let back = b.buffer(D3D12_HEAP_TYPE_READBACK, (WIDTH * HEIGHT * 8) as usize, D3D12_RESOURCE_STATE_COPY_DEST);
                let [from, to] = b.places(texture, plane, &back);
                // SAFETY: as above; `to` is a place in a buffer.
                let pitch = unsafe {
                    b.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
                    to.Anonymous.PlacedFootprint.Footprint.RowPitch
                };
                (back, pitch as usize)
            })
            .collect();
        b.run();
        let read = |i: usize, texel: usize| -> Vec<u8> {
            let (back, pitch) = &backs[i];
            let mut at = std::ptr::null_mut();
            // SAFETY: a read-back buffer that holds the rows, its writes finished.
            let all = unsafe {
                back.Map(0, None, Some(&mut at)).expect("mapped");
                std::slice::from_raw_parts(at.cast::<u8>(), pitch * HEIGHT as usize)
            };
            all.chunks(*pitch).flat_map(|row| row[..WIDTH as usize * texel].to_vec()).collect()
        };
        assert!(read(1, 1) == stencils, "stencil, family {family}");
        assert!(read(3, 1) == stencils, "stencil by the copy, family {family}");
        // (The 24 bits of a D24S8 depth plane; the fourth byte is nothing's.)
        let words = |i| -> Vec<u32> {
            read(i, 4)
                .chunks(4)
                .map(|w| u32::from_le_bytes(w.try_into().expect("a word")) & if family == 44 { 0xFF_FFFF } else { u32::MAX })
                .collect()
        };
        let one = words(0);
        assert!(one == words(2), "depth, family {family}");
        assert!(one[0] == 0 && one[1] != 0 && one.windows(2).all(|w| w[0] <= w[1]), "the depths are there");
    }
}
