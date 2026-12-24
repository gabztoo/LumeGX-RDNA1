//! Whether the card stops a read at its view's end in each form our programs can have it (`bounds.hlsl`).
//!
//! A buffer descriptor of AMD's GFX10 has one limit and a mode that says what it is compared with: an element's
//! index, or the byte asked for. The program's instruction must be of the form the mode expects. A driver that
//! turns a read by element into one by byte (or the other way) could leave it without a limit, and the read would
//! go on into what lies behind the view: other buffers' bytes, or memory that is not there, which loses the device.
//!
//! The small views here lie in a buffer full of a pattern, so a limit that does not hold is seen as the pattern.

use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

/// The forms, in the order of `bounds.hlsl`, and whether something must stop them: a root view has no
/// limit, and a row past an element's end is none of the view's business.
const FORMS: [(&str, bool); 24] = [
    ("raw, one word, one address", true),
    ("raw, four words, one address", true),
    ("raw, one word, a lane's address", true),
    ("raw, four words, a lane's address", true),
    ("raw, an address and a constant", true),
    ("raw, one word, an address and a constant", true),
    ("raw, four loads that may be joined", true),
    ("typed, one index", true),
    ("typed, a lane's index", true),
    ("structured, one index", true),
    ("structured, a lane's index", true),
    ("structured, parts of four elements", true),
    ("structured of 48 bytes, one index", true),
    ("structured of 48 bytes, a lane's index and a row", true),
    ("structured of 48 bytes, a row past its element's end", false),
    ("raw for writing, four words, one address", true),
    ("raw for writing, one word, a lane's address", true),
    ("typed for writing, one index", true),
    ("typed for writing, a lane's index", true),
    ("structured for writing, one index", true),
    ("structured for writing, a lane's index", true),
    ("constants, a row by index", true),
    ("a root view", false),
    ("raw, four words over the end", true),
];

/// The view's bytes, and those of the buffer it is on.
const VIEW: u32 = 3072;
const WHOLE: u64 = 1 << 20;
/// Where the view begins in it.
const FROM: u64 = 64 << 10;
const INSIDE: u32 = 0x600d_0000;
const BEHIND: u32 = 0xbad0_0000;

fn dxil() -> Vec<u8> {
    if let Some(path) = std::env::var_os("LARP_BOUNDS_DXIL") {
        return std::fs::read(path).expect("the program");
    }
    let kits = std::path::Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut all: Vec<_> = std::fs::read_dir(kits).expect("a Windows Kit").flatten().map(|e| e.path().join(r"x64\dxc.exe")).filter(|p| p.exists()).collect();
    all.sort();
    let to = std::env::temp_dir().join(format!("larp-bounds-{}.dxil", std::process::id()));
    let made = std::process::Command::new(all.last().expect("dxc"))
        .args(["-nologo", "-T", "cs_6_6", "-E", "main", "-O3", "-Fo"])
        .arg(&to)
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/src/bounds.hlsl"))
        .status()
        .expect("dxc starts");
    assert!(made.success());
    let bytes = std::fs::read(&to).expect("the program");
    let _ = std::fs::remove_file(&to);
    bytes
}

/// Reads at `LARP_BOUNDS_AT` (bytes from the view's start, by spaces) and tells each form's answer. The default ones
/// all lie in the buffer around the view. One gigabyte or more on lies in nothing, and may lose the device.
#[test]
#[ignore = "a test of the card and its driver"]
fn reads_stop_at_the_end_of_their_view() {
    let asked = std::env::var("LARP_BOUNDS_AT").unwrap_or("1024 3072 4096 65536 524288".into());
    let asked: Vec<u32> = asked.split_whitespace().map(|v| v.parse().expect("a number")).collect();
    let code = dxil();
    // SAFETY: plain creations and one list at a time, waited for before anything it names goes.
    unsafe {
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device");
        let device = device.expect("a device");
        let buffer = |kind, bytes: u64, flags, state| {
            let mut made: Option<ID3D12Resource> = None;
            let desc = D3D12_RESOURCE_DESC {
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
            let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
            device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made).expect("a buffer");
            made.expect("a buffer")
        };
        let up = buffer(D3D12_HEAP_TYPE_UPLOAD, WHOLE, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ);
        let on_card = buffer(D3D12_HEAP_TYPE_DEFAULT, WHOLE, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON);
        let out = buffer(D3D12_HEAP_TYPE_DEFAULT, 4096, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON);
        let back = buffer(D3D12_HEAP_TYPE_READBACK, 4096, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
        let mut at = std::ptr::null_mut();
        up.Map(0, None, Some(&mut at)).expect("mapped");
        for k in 0..(WHOLE / 4) as usize {
            let byte = k as u64 * 4;
            let inside = (FROM..FROM + u64::from(VIEW)).contains(&byte);
            at.cast::<u32>().add(k).write(if inside { INSIDE } else { BEHIND } | (k as u32 & 0xffff));
        }
        let desc = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: 8,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            ..Default::default()
        };
        let heap: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&desc).expect("a view heap");
        let step = device.GetDescriptorHandleIncrementSize(desc.Type) as usize;
        let slot = |n: usize| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: heap.GetCPUDescriptorHandleForHeapStart().ptr + n * step };
        for (n, (format, unit, raw)) in
            [(DXGI_FORMAT_R32_TYPELESS, 4u32, true), (DXGI_FORMAT_R32_UINT, 4, false), (DXGI_FORMAT_UNKNOWN, 16, false), (DXGI_FORMAT_UNKNOWN, 48, false)]
                .into_iter()
                .enumerate()
        {
            let stride = if format == DXGI_FORMAT_UNKNOWN { unit } else { 0 };
            // (The view of 48 bytes an element begins at the next whole one.)
            let first = FROM.div_ceil(u64::from(unit));
            let srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV {
                        FirstElement: first,
                        NumElements: VIEW / unit,
                        StructureByteStride: stride,
                        Flags: if raw { D3D12_BUFFER_SRV_FLAG_RAW } else { D3D12_BUFFER_SRV_FLAG_NONE },
                    },
                },
            };
            device.CreateShaderResourceView(&on_card, Some(&srv), slot(n));
            if n < 3 {
                let uav = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: format,
                    ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                    Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_UAV {
                            FirstElement: first,
                            NumElements: VIEW / unit,
                            StructureByteStride: stride,
                            Flags: if raw { D3D12_BUFFER_UAV_FLAG_RAW } else { D3D12_BUFFER_UAV_FLAG_NONE },
                            ..Default::default()
                        },
                    },
                };
                device.CreateUnorderedAccessView(&on_card, None, Some(&uav), slot(4 + n));
            }
        }
        device.CreateConstantBufferView(
            Some(&D3D12_CONSTANT_BUFFER_VIEW_DESC { BufferLocation: on_card.GetGPUVirtualAddress() + FROM, SizeInBytes: VIEW }),
            slot(7),
        );
        let root: ID3D12RootSignature = device.CreateRootSignature(0, &code).expect("the root signature");
        let pso = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
            ..Default::default()
        };
        let program: ID3D12PipelineState = device.CreateComputePipelineState(&pso).expect("the program");
        let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).expect("a queue");
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
        let mut open = Vec::new();
        for (turn, &past) in asked.iter().enumerate() {
            let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).expect("a list");
            list.CopyBufferRegion(&on_card, 0, &up, 0, WHOLE);
            list.ResourceBarrier(&[crate::host::transition(&on_card, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
            list.SetDescriptorHeaps(&[Some(heap.clone())]);
            list.SetComputeRootSignature(&root);
            list.SetPipelineState(&program);
            let words = [past, 0, 1, 2, 3, 4, 5, 6, 7, 0];
            list.SetComputeRoot32BitConstants(0, 10, words.as_ptr().cast(), 0);
            let near = u64::from(past) + FROM + 16 <= WHOLE;
            list.SetComputeRootShaderResourceView(1, on_card.GetGPUVirtualAddress() + if near { FROM } else { 0 });
            list.SetComputeRootUnorderedAccessView(2, out.GetGPUVirtualAddress());
            list.Dispatch(1, 1, 1);
            list.ResourceBarrier(&[crate::host::transition(&out, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            list.CopyBufferRegion(&back, 0, &out, 0, 4096);
            list.Close().expect("closed");
            queue.ExecuteCommandLists(&[Some(list.cast().expect("a list"))]);
            queue.Signal(&fence, turn as u64 + 1).expect("signalled");
            while fence.GetCompletedValue() <= turn as u64 {
                std::thread::yield_now();
            }
            if let Err(e) = device.GetDeviceRemovedReason() {
                panic!("the card was lost with a read {past} bytes on: {e}");
            }
            let mut read = std::ptr::null_mut();
            back.Map(0, None, Some(&mut read)).expect("mapped");
            let answers: [[u32; 4]; 24] = read.cast::<[[u32; 4]; 24]>().read_volatile();
            back.Unmap(0, None);
            println!("a read {past} bytes from the start of a view of {VIEW}:");
            for ((name, held), words) in FORMS.iter().zip(answers) {
                let what = match words {
                    w if w.iter().any(|v| v & 0xffff_0000 == BEHIND) => "BEHIND THE VIEW",
                    w if w.iter().any(|v| v & 0xffff_0000 == INSIDE) => "inside",
                    [0, 0, 0, 0] => "nothing",
                    _ => "other",
                };
                println!("  {what:<16}{name}: {words:x?}");
                if *held && what == "BEHIND THE VIEW" {
                    open.push(format!("{name}, {past} bytes on"));
                }
            }
        }
        assert!(open.is_empty(), "the limit does not hold for: {open:#?}");
    }
}
