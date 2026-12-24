//! Ours on Windows' software device against a decoder written from the formats' description.

use super::*;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
use windows::core::Interface;

/// Texels a side of the texture packed.
const SIDE: usize = 64;
const BLOCKS: usize = SIDE / 4;

type Texels = Vec<[u8; 4]>;

fn colour(c: u16) -> [i32; 3] {
    let (r, g, b) = (i32::from(c >> 11), i32::from(c >> 5 & 63), i32::from(c & 31));
    [r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2]
}

/// The 16 texels of a colour block; `four`: BC3's, which has four colours whatever their order.
fn colours_of(ends: u32, which: u32, four: bool) -> [[u8; 4]; 16] {
    let (first, second) = (ends as u16, (ends >> 16) as u16);
    let (a, b) = (colour(first), colour(second));
    let mix = |x: i32, y: i32| std::array::from_fn::<i32, 3, _>(|k| (x * a[k] + y * b[k]) / (x + y));
    let palette = if four || first > second {
        [(a, 255), (b, 255), (mix(2, 1), 255), (mix(1, 2), 255)]
    } else {
        [(a, 255), (b, 255), (mix(1, 1), 255), ([0; 3], 0)]
    };
    std::array::from_fn(|i| {
        let (c, alpha) = palette[(which >> (2 * i) & 3) as usize];
        [c[0] as u8, c[1] as u8, c[2] as u8, alpha]
    })
}

fn opacity_of(low: u32, high: u32) -> [u8; 16] {
    let bits = u64::from(high) << 32 | u64::from(low);
    let (a, b) = ((bits & 255) as u32, (bits >> 8 & 255) as u32);
    std::array::from_fn(|i| match ((bits >> (16 + 3 * i)) & 7) as u32 {
        0 => a as u8,
        1 => b as u8,
        k if a > b => (((8 - k) * a + (k - 1) * b) / 7) as u8,
        k if k < 6 => (((6 - k) * a + (k - 1) * b) / 5) as u8,
        6 => 0,
        _ => 255,
    })
}

/// The texture the packed `words` hold.
fn unpacked(words: &[u32], bc3: bool) -> Texels {
    let mut out = vec![[0; 4]; SIDE * SIDE];
    for (n, block) in words.chunks(if bc3 { 4 } else { 2 }).enumerate() {
        let c = if bc3 { colours_of(block[2], block[3], true) } else { colours_of(block[0], block[1], false) };
        let alpha = bc3.then(|| opacity_of(block[0], block[1]));
        for i in 0..16 {
            let at = (n / BLOCKS * 4 + i / 4) * SIDE + n % BLOCKS * 4 + i % 4;
            out[at] = c[i];
            if let Some(alpha) = &alpha {
                out[at][3] = alpha[i];
            }
        }
    }
    out
}

/// Packs `texels` with the compute program `code` on the software device, bound as the layer binds the
/// title's: the lists of view slots, a sampler, the heap.
fn packed(code: &[u8], texels: &Texels, bc3: bool, srgb: bool) -> Vec<u32> {
    // One at a time: the software device does not take two of these at once.
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: plain calls on objects made here, one list, waited for before anything it names goes.
    unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
        let adapter: IDXGIAdapter = factory.EnumWarpAdapter().expect("the software adapter");
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device");
        let device = device.expect("a device");
        let resource = |kind, dimension, size: (u64, u32), format, flags, state| -> ID3D12Resource {
            let desc = D3D12_RESOURCE_DESC {
                Dimension: dimension,
                Width: size.0,
                Height: size.1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: if dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
                    D3D12_TEXTURE_LAYOUT_ROW_MAJOR
                } else {
                    D3D12_TEXTURE_LAYOUT_UNKNOWN
                },
                Flags: flags,
                ..Default::default()
            };
            let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
            let mut made = None;
            device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made).expect("made");
            made.expect("made")
        };
        let buffer = |kind, bytes, state| {
            let none = D3D12_RESOURCE_FLAG_NONE;
            resource(kind, D3D12_RESOURCE_DIMENSION_BUFFER, (bytes, 1), DXGI_FORMAT_UNKNOWN, none, state)
        };
        let format = if bc3 { DXGI_FORMAT_R32G32B32A32_UINT } else { DXGI_FORMAT_R32G32_UINT };
        let texel = if bc3 { 16 } else { 8 };
        let default = D3D12_HEAP_TYPE_DEFAULT;
        let flat = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
        let from = resource(
            default,
            flat,
            (SIDE as u64, SIDE as u32),
            DXGI_FORMAT_R8G8B8A8_UNORM,
            D3D12_RESOURCE_FLAG_NONE,
            D3D12_RESOURCE_STATE_COPY_DEST,
        );
        let to = resource(
            default,
            flat,
            (BLOCKS as u64, BLOCKS as u32),
            format,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        );
        // The texels at 0, the lists of view slots at 32 KB, the constants at 48 KB.
        let (lists, constants) = (32usize << 10, 48usize << 10);
        let up = buffer(D3D12_HEAP_TYPE_UPLOAD, 64 << 10, D3D12_RESOURCE_STATE_GENERIC_READ);
        let back = buffer(D3D12_HEAP_TYPE_READBACK, 64 << 10, D3D12_RESOURCE_STATE_COPY_DEST);
        let mut at = std::ptr::null_mut();
        up.Map(0, None, Some(&mut at)).expect("mapped");
        let at = at.cast::<u8>();
        at.cast::<[u8; 4]>().copy_from_nonoverlapping(texels.as_ptr(), texels.len());
        let (block_view, constant_view) = if bc3 { (1, 2) } else { (2, 3) };
        let list = at.add(lists).cast::<u32>();
        for (k, slot) in [(0, 0u32), (block_view, 1), (constant_view, 2)] {
            list.add(k).write(slot);
        }
        at.add(constants).cast::<[f32; 4]>().write([1.0 / SIDE as f32, 0.0, f32::from(u8::from(srgb)), 0.0]);

        let heap: ID3D12DescriptorHeap = device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: 3,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })
            .expect("a heap");
        let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
        let start = heap.GetCPUDescriptorHandleForHeapStart().ptr;
        let slot = |k: usize| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start + k * step };
        device.CreateShaderResourceView(&from, None, slot(0));
        device.CreateUnorderedAccessView(&to, None, None, slot(1));
        let raw = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_SRV {
                    FirstElement: constants as u64 / 4,
                    NumElements: 4,
                    Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                    ..Default::default()
                },
            },
        };
        device.CreateShaderResourceView(&up, Some(&raw), slot(2));

        let params = [
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: 0, Num32BitValues: 8 },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            },
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_SRV,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: u32::from(SLOT_TABLES), RegisterSpace: 1 },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            },
        ];
        let sampler = D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_MIP_POINT,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            MaxLOD: f32::MAX,
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            ..Default::default()
        };
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            NumStaticSamplers: 1,
            pStaticSamplers: &sampler,
            Flags: D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED,
        };
        let mut blob = None;
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None).expect("serialized");
        let blob = blob.expect("serialized");
        let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
        let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes).expect("a root signature");
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
            ..Default::default()
        };
        let pso: ID3D12PipelineState = device.CreateComputePipelineState(&desc).expect("a pipeline");

        let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).expect("a queue");
        let allocator: ID3D12CommandAllocator =
            device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
        let l: ID3D12GraphicsCommandList =
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).expect("a list");
        let place = |buffer: &ID3D12Resource, format, side: usize, texel: usize| D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(buffer),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: format,
                        Width: side as u32,
                        Height: side as u32,
                        Depth: 1,
                        RowPitch: (side * texel) as u32,
                    },
                },
            },
        };
        let whole = |texture: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        assert_eq!((SIDE * 4 % 256, BLOCKS * texel % 128), (0, 0));
        let pitch = (BLOCKS * texel).next_multiple_of(256);
        l.CopyTextureRegion(&whole(&from), 0, 0, 0, &place(&up, DXGI_FORMAT_R8G8B8A8_UNORM, SIDE, 4), None);
        let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        l.ResourceBarrier(&[crate::host::transition(&from, D3D12_RESOURCE_STATE_COPY_DEST, read)]);
        l.SetDescriptorHeaps(&[Some(heap.clone())]);
        l.SetComputeRootSignature(&root);
        l.SetPipelineState(&pso);
        l.SetComputeRoot32BitConstants(0, 8, [0u32; 8].as_ptr().cast(), 0);
        l.SetComputeRootShaderResourceView(1, up.GetGPUVirtualAddress() + lists as u64);
        l.Dispatch(BLOCKS as u32 / 8, BLOCKS as u32 / 8, 1);
        let written = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        l.ResourceBarrier(&[crate::host::transition(&to, written, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        let mut out = place(&back, format, BLOCKS, texel);
        out.Anonymous.PlacedFootprint.Footprint.RowPitch = pitch as u32;
        l.CopyTextureRegion(&out, 0, 0, 0, &whole(&to), None);
        l.Close().expect("closed");
        queue.ExecuteCommandLists(&[Some(l.cast().expect("a list"))]);
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
        queue.Signal(&fence, 1).expect("signalled");
        fence.SetEventOnCompletion(1, windows::Win32::Foundation::HANDLE::default()).expect("done");
        device.GetDeviceRemovedReason().expect("the device stays");
        let mut at = std::ptr::null_mut();
        back.Map(0, None, Some(&mut at)).expect("mapped");
        (0..BLOCKS)
            .flat_map(|y| std::slice::from_raw_parts(at.cast::<u8>().add(y * pitch).cast::<u32>(), BLOCKS * texel / 4).to_vec())
            .collect()
    }
}

fn texture(f: impl Fn(usize, usize) -> [u8; 4]) -> Texels {
    (0..SIDE * SIDE).map(|i| f(i % SIDE, i / SIDE)).collect()
}

/// Mean squared error over the channels `of`.
fn error(a: &Texels, b: &Texels, of: std::ops::Range<usize>) -> f64 {
    let n = (a.len() * of.len()) as f64;
    a.iter().zip(b).flat_map(|(x, y)| of.clone().map(move |k| (f64::from(x[k]) - f64::from(y[k])).powi(2))).sum::<f64>() / n
}

fn bent(v: u8) -> u8 {
    let x = f64::from(v) / 255.0;
    let y = if x > 0.0031308 { 1.055 * x.powf(1.0 / 2.4) - 0.055 } else { 12.92 * x };
    (y * 255.0).round() as u8
}

/// The pictures packed, and the most the mean squared error of their colours may be.
fn pictures() -> [(&'static str, Texels, f64); 5] {
    let noise = |x: usize, y: usize| (((x * 7919 + y * 104_729) ^ (x * y * 31)) % 23) as u8;
    [
        ("one colour a block", texture(|x, y| [(x / 4 * 16) as u8, (y / 4 * 16) as u8, 90, 255]), 6.0),
        ("a slope", texture(|x, y| [(x * 4) as u8, (y * 3) as u8, (x + y) as u8, 255]), 20.0),
        ("two colours", texture(|x, y| if (x + y / 2) % 3 == 0 { [200, 40, 16, 255] } else { [16, 90, 220, 255] }), 8.0),
        // (channels that go against each other: the line has to follow them)
        ("against", texture(|x, _| [(x % 4 * 80) as u8, 240 - (x % 4 * 80) as u8, 128, 255]), 8.0),
        ("a grain", texture(|x, y| [100 + noise(x, y), 90 + noise(x, y), 60 + noise(x, y) / 2, 255]), 12.0),
    ]
}

#[test]
fn our_programs_pack_what_a_card_unpacks() {
    for (name, source, most) in pictures() {
        for (bc3, (_, code)) in [false, true].into_iter().zip(PROGRAMS) {
            assert!(!code.is_empty(), "the build had no dxc");
            let got = unpacked(&packed(code, &source, bc3, false), bc3);
            let off = error(&source, &got, 0..3);
            println!("{name}, bc3 {bc3}: {off:.2}");
            assert!(off < most, "{name}, bc3 {bc3}: {off:.2}");
            assert!(got.iter().all(|t| t[3] == 255), "{name}, bc3 {bc3}: see-through");
        }
        // Kept as sRGB (which bends the one line these colours lie on).
        if name == "against" {
            continue;
        }
        let got = unpacked(&packed(PROGRAMS[0].1, &source, false, true), false);
        let want: Texels = source.iter().map(|t| [bent(t[0]), bent(t[1]), bent(t[2]), t[3]]).collect();
        let off = error(&want, &got, 0..3);
        assert!(off < 2.0 * most, "{name}, as sRGB: {off:.2}");
    }
}

#[test]
fn see_through_texels_stay_so() {
    // BC1: a block with one takes three colours and black, and black is what is see-through.
    let source = texture(|x, y| if (x / 2 + y / 2) % 2 == 0 { [0; 4] } else { [180, 120, 60, 255] });
    let got = unpacked(&packed(PROGRAMS[0].1, &source, false, false), false);
    for (a, b) in source.iter().zip(&got) {
        assert_eq!(a[3], b[3]);
        assert!((0..3).all(|k| a[k].abs_diff(b[k]) <= 8), "{a:?} {b:?}");
    }
    // BC3: eight steps, at most half a step off, and the ends exact.
    let source = texture(|x, y| [10, 20, 30, (x * 3 + y) as u8]);
    let got = unpacked(&packed(PROGRAMS[1].1, &source, true, false), true);
    assert!(source.iter().zip(&got).all(|(a, b)| a[3].abs_diff(b[3]) <= 2));
    let source = texture(|x, _| [10, 20, 30, if x % 4 == 0 { 0 } else { 255 }]);
    let got = unpacked(&packed(PROGRAMS[1].1, &source, true, false), true);
    assert!(source.iter().zip(&got).all(|(a, b)| a[3] == b[3]));
}

/// Beside the title's own programs, whose translations `LARP_PACK_TITLE` names as a folder of
/// `<hash>.dxil`: ours may be somewhat worse, not of another kind.
#[test]
#[ignore = "needs the title's programs"]
fn beside_the_titles() {
    let dir = std::path::PathBuf::from(std::env::var_os("LARP_PACK_TITLE").expect("LARP_PACK_TITLE"));
    let mut all = pictures().map(|(name, t, _)| (name, t)).to_vec();
    all.push(("see-through", texture(|x, y| if (x / 2 + y / 2) % 2 == 0 { [0; 4] } else { [180, 120, 60, 255] })));
    all.push(("half see-through", texture(|x, y| [(x * 4) as u8, 80, 60, (y * 4) as u8])));
    for (bc3, (hash, code)) in [false, true].into_iter().zip(PROGRAMS) {
        let title = std::fs::read(dir.join(format!("{hash}.dxil"))).expect("the title's");
        for (name, source) in &all {
            for srgb in [false, true] {
                let [theirs, ours] = [&title[..], code].map(|c| unpacked(&packed(c, source, bc3, srgb), bc3));
                let want: Texels = if srgb {
                    source.iter().map(|t| [bent(t[0]), bent(t[1]), bent(t[2]), t[3]]).collect()
                } else {
                    source.clone()
                };
                println!(
                    "bc3 {bc3} srgb {srgb} {name}: colour off by {:.2} (title's {:.2}), alpha {:.2} ({:.2}), apart {:.2}",
                    error(&want, &ours, 0..3),
                    error(&want, &theirs, 0..3),
                    error(&want, &ours, 3..4),
                    error(&want, &theirs, 3..4),
                    error(&theirs, &ours, 0..4)
                );
            }
        }
    }
}

#[test]
fn taken_after_a_refusal_or_when_asked() {
    assert_eq!([None, Some("0"), Some(" 1"), Some("x")].map(When::of), [
        When::Refused,
        When::Never,
        When::AtOnce,
        When::Refused
    ]);
}
