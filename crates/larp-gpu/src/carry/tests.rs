use super::*;

#[test]
fn it_is_on_where_there_is_a_processor_for_it() {
    for (asked, processors, on) in [(None, 12, true), (None, 8, false), (Some("auto"), 16, true), (Some("0"), 32, false), (Some(" 1 "), 4, true)] {
        assert_eq!(wanted(asked, processors), on, "{asked:?} {processors}");
    }
}

/// A list recorded through what stands for it, with the views of its targets made again in one place between the calls and
/// thousands of calls more than there are places, leaves what the same calls on the list itself leave.
#[test]
#[ignore = "requires D3D12, no title"]
fn what_another_thread_carries_out_is_what_was_recorded() {
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
    const SIDE: u32 = 64;
    const TEXTURES: usize = 5;
    unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
        let adapter: IDXGIAdapter = factory.EnumWarpAdapter().unwrap();
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).unwrap();
        let device = device.unwrap();
        let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).unwrap();
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        let heap: ID3D12DescriptorHeap = device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 1, ..Default::default() })
            .unwrap();
        let place = heap.GetCPUDescriptorHandleForHeapStart();
        let made = |kind, desc: &D3D12_RESOURCE_DESC, state| {
            let mut it: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(&D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() }, D3D12_HEAP_FLAG_NONE, desc, state, None, &mut it)
                .unwrap();
            it.unwrap()
        };
        let texture = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: SIDE.into(),
            Height: SIDE,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        let mut foot = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut bytes = 0;
        device.GetCopyableFootprints(&texture, 0, 1, 0, Some(&mut foot), None, None, Some(&mut bytes));
        let buffer = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes * TEXTURES as u64,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut value = 0;
        let mut pictures = |noted: bool| {
            let textures: Vec<_> = (0..TEXTURES).map(|_| made(D3D12_HEAP_TYPE_DEFAULT, &texture, D3D12_RESOURCE_STATE_RENDER_TARGET)).collect();
            let back = made(D3D12_HEAP_TYPE_READBACK, &buffer, D3D12_RESOURCE_STATE_COPY_DEST);
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
            let real = Faces { list7: list.cast().unwrap(), list9: list.cast().ok(), list: list.clone() };
            let stand = noted.then(|| Stand::of(&real).unwrap());
            if let Some(stand) = &stand {
                assert!(stand.begin());
            }
            let l = &stand.as_ref().map_or(&real, |s| s.faces()).list;
            for i in 0..4 * VIEWS {
                let to = &textures[i as usize * 7 % TEXTURES];
                device.CreateRenderTargetView(to, None, place);
                let edge = (i % 63) as i32;
                let part = RECT { left: edge, top: (i / 63 % 60) as i32, right: edge + 1, bottom: SIDE as i32 };
                l.ClearRenderTargetView(place, &[(i % 251) as f32 / 255.0, (i % 13) as f32 / 255.0, 0.5, 1.0], Some(&[part]));
                l.OMSetRenderTargets(1, Some(&place), false, None);
            }
            for (i, texture) in textures.iter().enumerate() {
                let barrier = D3D12_RESOURCE_BARRIER {
                    Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                    Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                    Anonymous: D3D12_RESOURCE_BARRIER_0 {
                        Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                            pResource: std::mem::transmute_copy(texture),
                            Subresource: 0,
                            StateBefore: D3D12_RESOURCE_STATE_RENDER_TARGET,
                            StateAfter: D3D12_RESOURCE_STATE_COPY_SOURCE,
                        }),
                    },
                };
                l.ResourceBarrier(&[barrier]);
                let place = |r: &ID3D12Resource, how| D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(r),
                    Type: if matches!(how, Some(_)) { D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT } else { D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX },
                    Anonymous: match how {
                        Some(at) => D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT { Offset: at, ..foot } },
                        None => D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                    },
                };
                l.CopyTextureRegion(&place(&back, Some(bytes * i as u64)), 0, 0, 0, &place(texture, None), None);
            }
            l.Close().unwrap();
            if let Some(stand) = &stand {
                stand.done().expect("it was closed").unwrap();
            }
            queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            value += 1;
            queue.Signal(&fence, value).unwrap();
            fence.SetEventOnCompletion(value, Default::default()).unwrap();
            let mut data = std::ptr::null_mut();
            back.Map(0, None, Some(&mut data)).unwrap();
            let seen = std::slice::from_raw_parts(data.cast::<u8>(), buffer.Width as usize).to_vec();
            back.Unmap(0, None);
            seen
        };
        let own = pictures(false);
        assert!(own.iter().any(|b| *b != 0) && own == pictures(true));
    }
}
