//! What the card does with a read of a reserved buffer's tile that has no memory, in each form of read
//! (`nulltiles.hlsl`).
//!
//! From tiled resources tier 2 on, D3D12 says such a read gives zeros, and the buffers of streamed geometry rely on it
//! (`crate::sparse`: "a read rounded up past a piece's end may reach a chunk with no memory"). Mesa's driver has a
//! workaround for AMD's GFX10 to GFX12 (`has_smem_with_null_prt_bug`): there a *scalar* load of such a page is a page
//! fault and hangs the card, and only a vector load gives zeros. AMD's compiler makes a scalar load of every raw read
//! whose address is one value for the wave. Whether AMD's Windows driver keeps the card from it is not documented.
//!
//! The forms that should be safe come first, so that a loss names the form.

use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
use windows::core::Interface;

const FORMS: [&str; 5] = [
    "raw, a lane's address (vector load)",
    "raw for writing, a lane's address (vector load)",
    "raw, one address (scalar load)",
    "a root view, one address (scalar load)",
    "constants (scalar load)",
];

const WHOLE: u64 = 64 << 20;
/// The tiles with memory: the first MiB.
const MAPPED: u64 = 1 << 20;

pub(crate) fn dxil(form: usize) -> Vec<u8> {
    let kits = std::path::Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Some(dir) = std::env::var_os("LARP_NULL_TILES_DXIL") {
        return std::fs::read(std::path::Path::new(&dir).join(format!("nulltiles-{form}.dxil"))).expect("the program");
    }
    let mut all: Vec<_> = std::fs::read_dir(kits).expect("a Windows Kit").flatten().map(|e| e.path().join(r"x64\dxc.exe")).filter(|p| p.exists()).collect();
    all.sort();
    let to = std::env::temp_dir().join(format!("larp-nulltiles-{}-{form}.dxil", std::process::id()));
    let made = std::process::Command::new(all.last().expect("dxc"))
        .args(["-nologo", "-T", "cs_6_6", "-E", "main", "-O3", "-D", &format!("FORM={form}"), "-Fo"])
        .arg(&to)
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/src/nulltiles.hlsl"))
        .status()
        .expect("dxc starts");
    assert!(made.success());
    let bytes = std::fs::read(&to).expect("the program");
    let _ = std::fs::remove_file(&to);
    bytes
}

/// Each form reads a mapped byte (which must give what was written there) and then tiles with no memory, before and
/// after they had some. `LARP_NULL_TILES_FORM=n` runs one form; `LARP_NULL_TILES_WARP=1` takes Windows' software device;
/// `LARP_NULL_TILES_ONE=1` maps one tile of zeros to every tile that has no memory of its own, the cure to compare with.
#[test]
#[ignore = "a test of the card and its driver: may lose the device"]
fn reads_of_tiles_with_no_memory_give_zeros() {
    let on = |name: &str| std::env::var_os(name).is_some_and(|v| v != "0");
    let only: Option<usize> = std::env::var("LARP_NULL_TILES_FORM").ok().map(|v| v.trim().parse().expect("a form"));
    let one = on("LARP_NULL_TILES_ONE");
    // SAFETY: plain creations and one list at a time, waited for before anything it names goes.
    unsafe {
        let warp: Option<IDXGIAdapter> = on("LARP_NULL_TILES_WARP").then(|| {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
            factory.EnumWarpAdapter().expect("WARP")
        });
        let mut device: Option<ID3D12Device> = None;
        match &warp {
            Some(warp) => D3D12CreateDevice(warp, D3D_FEATURE_LEVEL_12_0, &mut device),
            None => D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device),
        }
        .expect("a device");
        let device = device.expect("a device");
        let desc = |bytes: u64, flags| D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: flags,
            ..Default::default()
        };
        let buffer = |kind, bytes: u64, flags, state| {
            let mut made: Option<ID3D12Resource> = None;
            let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
            device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc(bytes, flags), state, None, &mut made).expect("a buffer");
            made.expect("a buffer")
        };
        let up = buffer(D3D12_HEAP_TYPE_UPLOAD, MAPPED, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ);
        let out = buffer(D3D12_HEAP_TYPE_DEFAULT, 4096, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON);
        let back = buffer(D3D12_HEAP_TYPE_READBACK, 4096, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
        let mut at = std::ptr::null_mut();
        up.Map(0, None, Some(&mut at)).expect("mapped");
        for k in 0..(MAPPED / 4) as usize {
            at.cast::<u32>().add(k).write(0x600d_0000 | (k as u32 & 0xffff));
        }
        let mut made: Option<ID3D12Resource> = None;
        device
            .CreateReservedResource(&desc(WHOLE, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS), D3D12_RESOURCE_STATE_COMMON, None, &mut made)
            .expect("a reserved buffer");
        let sparse = made.expect("a reserved buffer");
        // 1 MiB for the mapped tiles, 1 MiB for the ones mapped and let go again, and one tile of zeros.
        let mut heap: Option<ID3D12Heap> = None;
        let heap_desc = D3D12_HEAP_DESC {
            SizeInBytes: 2 * MAPPED + (64 << 10),
            Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
            ..Default::default()
        };
        device.CreateHeap(&heap_desc, &mut heap).expect("a heap");
        let heap = heap.expect("a heap");
        let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).expect("a queue");
        let tiles = |bytes: u64| (bytes >> 16) as u32;
        let map = |from: u32, count: u32, to: Option<u32>| {
            let place = D3D12_TILED_RESOURCE_COORDINATE { X: from, ..Default::default() };
            let size = D3D12_TILE_REGION_SIZE { NumTiles: count, ..Default::default() };
            let (flag, at) = match to {
                Some(at) => (D3D12_TILE_RANGE_FLAG_NONE, at),
                None if one => (D3D12_TILE_RANGE_FLAG_REUSE_SINGLE_TILE, tiles(2 * MAPPED)),
                None => (D3D12_TILE_RANGE_FLAG_NULL, 0),
            };
            queue.UpdateTileMappings(
                &sparse,
                1,
                Some(&place),
                Some(&size),
                (to.is_some() || one).then_some(&heap),
                1,
                Some(&flag),
                Some(&at),
                Some(&count),
                D3D12_TILE_MAPPING_FLAG_NONE,
            );
        };
        map(0, tiles(MAPPED), Some(0));
        if one {
            map(tiles(MAPPED), tiles(WHOLE - MAPPED), None);
        }
        let views = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: 3,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            ..Default::default()
        };
        let slots: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&views).expect("a view heap");
        let step = device.GetDescriptorHandleIncrementSize(views.Type) as usize;
        let slot = |n: usize| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: slots.GetCPUDescriptorHandleForHeapStart().ptr + n * step };
        let srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_SRV { NumElements: (WHOLE / 4) as u32, Flags: D3D12_BUFFER_SRV_FLAG_RAW, ..Default::default() },
            },
        };
        device.CreateShaderResourceView(&sparse, Some(&srv), slot(0));
        let uav = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_UAV { NumElements: (WHOLE / 4) as u32, Flags: D3D12_BUFFER_UAV_FLAG_RAW, ..Default::default() },
            },
        };
        device.CreateUnorderedAccessView(&sparse, None, Some(&uav), slot(1));
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
        let mut turn = 0u64;
        // One list: `fill` copies the pattern to that byte first; then `program` reads at `past`.
        let mut run = |fill: Option<u64>, program: Option<(&ID3D12RootSignature, &ID3D12PipelineState)>, past: u64| -> [u32; 4] {
            let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).expect("a list");
            if let Some(to) = fill {
                list.CopyBufferRegion(&sparse, to, &up, 0, MAPPED);
            }
            if let Some((root, state)) = program {
                device.CreateConstantBufferView(
                    Some(&D3D12_CONSTANT_BUFFER_VIEW_DESC { BufferLocation: sparse.GetGPUVirtualAddress() + past, SizeInBytes: 65536 }),
                    slot(2),
                );
                list.SetDescriptorHeaps(&[Some(slots.clone())]);
                list.SetComputeRootSignature(root);
                list.SetPipelineState(state);
                let words = [past as u32, 0, 0, 1, 2, 0];
                list.SetComputeRoot32BitConstants(0, 6, words.as_ptr().cast(), 0);
                list.SetComputeRootShaderResourceView(1, sparse.GetGPUVirtualAddress());
                list.SetComputeRootUnorderedAccessView(2, out.GetGPUVirtualAddress());
                list.Dispatch(1, 1, 1);
                list.ResourceBarrier(&[crate::host::transition(&out, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                list.CopyBufferRegion(&back, 0, &out, 0, 4096);
            }
            list.Close().expect("closed");
            queue.ExecuteCommandLists(&[Some(list.cast().expect("a list"))]);
            turn += 1;
            queue.Signal(&fence, turn).expect("signalled");
            while fence.GetCompletedValue() < turn {
                std::thread::yield_now();
            }
            if let Err(e) = device.GetDeviceRemovedReason() {
                panic!("THE CARD WAS LOST (the line above says at which read): {e}");
            }
            let mut read = std::ptr::null_mut();
            back.Map(0, None, Some(&mut read)).expect("mapped");
            let words = read.cast::<[u32; 4]>().read_volatile();
            back.Unmap(0, None);
            words
        };
        run(Some(0), None, 0);
        let mut wrong = Vec::new();
        for (form, name) in FORMS.iter().enumerate().filter(|(n, _)| only.is_none_or(|o| o == *n)) {
            let code = dxil(form);
            let root: ID3D12RootSignature = device.CreateRootSignature(0, &code).expect("the root signature");
            let pso = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            };
            let state: ID3D12PipelineState = device.CreateComputePipelineState(&pso).expect("the program");
            let mut look = |what: &str, fill: Option<u64>, past: u64, zeros: bool| {
                println!("{name}: {what}");
                let words = run(fill, Some((&root, &state)), past);
                println!("    {words:x?}");
                if zeros != (words == [0; 4]) {
                    wrong.push(format!("{name}: {what}: {words:x?}"));
                }
            };
            look("a tile with memory", None, 0x8000, false);
            look("a tile that never had memory", None, 32 << 20, true);
            map(tiles(48 << 20), tiles(MAPPED), Some(tiles(MAPPED)));
            look("a tile just given memory", Some(48 << 20), 48 << 20, false);
            map(tiles(48 << 20), tiles(MAPPED), None);
            look("the same tile, its memory taken away", None, 48 << 20, true);
        }
        assert!(wrong.is_empty(), "not as D3D12 says: {wrong:#?}");
    }
}
