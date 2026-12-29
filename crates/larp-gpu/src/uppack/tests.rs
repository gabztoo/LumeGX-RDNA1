use super::*;

const IDLE: Clock = Clock { started: 0, finished: 0, frame: 0 };

/// A place that came back is another's only once a submission started after that has finished and the
/// frames have begun, both, in the order they came back; and its heap goes no sooner.
#[test]
fn a_place_rests_before_it_is_used_again() {
    let pack: Mutex<Pack<u32>> = Mutex::new(Pack::new());
    let at = |started, finished, frame| Clock { started, finished, frame };
    let from = |now| take(&pack, now, 1000, true, false, || Some(1)).unwrap().2;
    let first = from(at(7, 7, 20));
    let one = first.from;
    // Nothing runs on the card, but a list may be recorded that names it.
    pack.lock().unwrap().rest(first, at(7, 7, 20));
    for now in [at(7, 7, 20), at(7, 7, 90), at(8, 7, 90), at(30, 30, 23)] {
        let other = from(now);
        assert_ne!(other.from, one, "{now:?}");
        pack.lock().unwrap().put_back(other);
    }
    assert_eq!(pack.lock().unwrap().0[0].as_ref().unwrap().alive, 1);
    assert_eq!(from(at(8, 8, 24)).from, one);

    // Three heaps whose last places rest: they stand till then, and one stays.
    let pack: Mutex<Pack<u32>> = Mutex::new(Pack::new());
    for n in 0..3 {
        pack.lock().unwrap().add(n, SHARED);
        let mut p = pack.lock().unwrap();
        while p.0.last().unwrap().as_ref().unwrap().alive == 0 {
            let (_, _, piece) = p.take(MOST, true, false).unwrap();
            p.rest(piece, at(5, 5, u64::from(n)));
        }
    }
    let mut p = pack.lock().unwrap();
    assert!(p.wake(at(6, 5, 99)).is_empty() && p.wake(at(9, 9, 3)).is_empty());
    let gone = p.wake(at(9, 9, 99)).len();
    assert_eq!((gone, p.0.iter().flatten().count(), p.1.len()), (2, 1, 0));
}

#[test]
fn copies_on_lines_of_their_own_are_placed_as_before() {
    let at = |line, width| Some(Spot { line, base: 0, width, next: line + width });
    assert_eq!(fit(0, LINE, false), at(0, LINE));
    assert_eq!(fit(LINE, 1, false), at(LINE, LINE));
    assert_eq!(fit(0, 3 * LINE, false), at(0, 3 * LINE));
    assert_eq!(fit(3 * LINE, 2 * LINE, false), None);
    assert_eq!(fit(HEAP, 1, false), None);
    for share in [false, true] {
        assert_eq!(fit(0, 0, share), None);
        assert_eq!(fit(0, MOST + 1, share), None);
        assert!(fit(0, MOST, share).is_some());
    }
}

#[test]
fn parts_of_a_buffer_begin_on_the_grid_behind_each_other() {
    assert_eq!(fit(0, 48, true), Some(Spot { line: 0, base: 0, width: ZEROS + 256, next: ZEROS + 256 }));
    assert_eq!(fit(256, 700, true), Some(Spot { line: 0, base: 768, width: ZEROS + 1536, next: ZEROS + 1536 }));
    // One grid from the buffer's start on, across its lines of 64 KiB.
    assert_eq!(fit(65_280, 256, true), Some(Spot { line: 0, base: 65_280, width: ZEROS + LINE, next: ZEROS + LINE }));
    assert_eq!(fit(65_281, 16, true), Some(Spot { line: 0, base: 66_048, width: 66_048 + ZEROS + 256, next: 66_048 + ZEROS + 256 }));
    // One larger than a line, and one that would run into the buffer's last 64 KiB: a constant view of
    // any byte given out is inside the buffer for all its 64 KiB.
    assert_eq!(fit(1024, LINE, true), Some(Spot { line: 0, base: 1536, width: ZEROS + LINE + 1536, next: ZEROS + LINE + 1536 }));
    let last = (SHARED - 2 * LINE) / GRID * GRID;
    assert!(fit(last, LINE - ZEROS, true).is_some());
    assert_eq!(fit(last + 1, LINE - ZEROS, true), None);
    assert_eq!(fit(SHARED - LINE, 1, true), None);
}

/// No byte is two copies', every place suits every view a copy of its own had, one asked for on zeros lies
/// past all that was handed out, and the heaps empty and go as their copies do.
#[test]
fn no_byte_is_two_copies_and_heaps_go_with_theirs() {
    use std::collections::{BTreeMap, HashMap};
    for share in [false, true] {
        let pack: Mutex<Pack<u32>> = Mutex::new(Pack::new());
        let mut made = 0u32;
        let last = if share { SHARED - LINE } else { HEAP };
        // By heap: the bytes held, and the highest ever handed out.
        let mut held: HashMap<u32, BTreeMap<u64, u64>> = HashMap::new();
        let mut high: HashMap<u32, u64> = HashMap::new();
        let mut kept = Vec::new();
        let (mut lens, mut random) = (0u64, 7u64);
        for n in 0..40_000u64 {
            random = random.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            let r = random >> 33;
            if kept.len() > 2500 || (r % 5 == 0 && !kept.is_empty()) {
                let (heap, piece, len): (u32, Piece, u64) = kept.swap_remove(r as usize % kept.len());
                held.get_mut(&heap).unwrap().remove(&piece.from).unwrap();
                lens -= len;
                if let Some(gone) = pack.lock().unwrap().put_back(piece) {
                    assert!(held[&gone].is_empty());
                }
            }
            let len = 1 + r % [300, 3000, 20_000, 190_000][[0, 1, 1, 1, 1, 1, 1, 2, 2, 3][(n % 10) as usize]];
            let zeroed = !share || n % 50 == 0;
            let (heap, s, piece) = take(&pack, IDLE, len, share, zeroed, || {
                made += 1;
                Some(made)
            })
            .unwrap();
            assert_eq!((s.line + s.width, piece.to), (s.next, s.next));
            assert!((if share { s.line == 0 } else { s.line.is_multiple_of(LINE) && s.base == 0 }) && s.next <= last && piece.from <= s.line + s.base);
            assert!([256, 12, 16].iter().all(|&e| s.base.is_multiple_of(e)));
            // A constant view of the object's last bytes has its 256.
            assert!(s.width - s.base >= (len + if share { ZEROS } else { 0 }).next_multiple_of(256));
            let of = held.entry(heap).or_default();
            assert!(of.range(..piece.to).next_back().is_none_or(|(_, &to)| to <= piece.from), "{piece:?}");
            of.insert(piece.from, piece.to);
            let high = high.entry(heap).or_default();
            assert!(!zeroed || piece.from >= *high);
            *high = piece.to.max(*high);
            kept.push((heap, piece, len));
            lens += len;
        }
        let heaps = pack.lock().unwrap().0.iter().flatten().count() as u64;
        // (Its zeros are a copy's own.)
        let lens = lens + kept.len() as u64 * ZEROS;
        assert!(!share || heaps * SHARED < lens * 3 / 2, "{heaps} heaps for {lens} bytes");
        for (_, piece, _) in kept {
            pack.lock().unwrap().put_back(piece);
        }
        // One is kept empty, its bytes in one piece again.
        let pack = pack.into_inner().unwrap();
        let left: Vec<_> = pack.0.iter().flatten().collect();
        assert_eq!((left.len(), left[0].alive), (1, 0));
        assert_eq!(left[0].free, [(0, left[0].next)]);
    }
}

/// On the system's software device with the debug layer, or with `LARP_TEST_ON_CARD=1` on the largest card: copies that are parts of one buffer, filled on
/// a copy queue in runs with no barrier between them, each read on another queue through a raw,
/// a typed 12-byte, a constant and a root view, that one past the copy's end too; then some written again, every other one also while the lists read the rest, and some let go and others
/// placed, the rest unchanged and the new ones zeroed.
#[test]
#[ignore = "sets the debug layer for the process; the software device or the card, by name"]
fn parts_of_a_buffer_read_their_own_bytes_through_every_view() {
    use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_12_0, Fxc::D3DCompile};
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
    use windows::core::s;
    const SOURCE: &str = "
        ByteAddressBuffer raw : register(t0);
        Buffer<uint3> threes : register(t1);
        ByteAddressBuffer root : register(t2);
        cbuffer fours : register(b0) { uint4 c[4096]; }
        cbuffer k : register(b1) { uint words; uint at; uint behind; }
        RWByteAddressBuffer o : register(u0);
        [numthreads(1, 1, 1)] void main() {
            uint n = words * 4;
            for (uint i = 0; i < words; i++) {
                o.Store(at + i * 4, raw.Load(i * 4));
                o.Store(at + n + i * 4, threes[i / 3][i % 3]);
                o.Store(at + 2 * n + i * 4, root.Load(i * 4));
                o.Store(at + 3 * n + i * 4, i < 16384 ? c[i / 4][i % 4] : raw.Load(i * 4));
            }
            for (uint z = 0; z < behind; z++) o.Store(at + 4 * n + z * 4, root.Load(n + z * 4));
        }";
    const SIDE: u64 = 32 << 20;
    // SAFETY: plain creations on the software adapter; everything lives until its fence is reached.
    unsafe {
        let mut debug: Option<ID3D12Debug> = None;
        D3D12GetDebugInterface(&mut debug).expect("the debug layer");
        let debug = debug.expect("the debug layer");
        debug.EnableDebugLayer();
        // What the shaders read is looked at too, on the software device.
        if std::env::var("LARP_TEST_ON_CARD").is_err() {
            debug.cast::<ID3D12Debug1>().expect("the debug layer").SetEnableGPUBasedValidation(true);
        }
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
        let on_card = std::env::var("LARP_TEST_ON_CARD").is_ok_and(|v| v == "1");
        let adapter: IDXGIAdapter = if on_card { largest_card(&factory) } else { factory.EnumWarpAdapter().expect("an adapter") };
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device");
        let device = device.expect("a device");
        let info: ID3D12InfoQueue = device.cast().expect("the debug layer's messages");
        info.SetMessageCountLimit(u64::MAX).expect("every message kept");

        let committed = |kind, flags, state| {
            let mut made: Option<ID3D12Resource> = None;
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: SIDE,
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
        let none = D3D12_RESOURCE_FLAG_NONE;
        let upload = committed(D3D12_HEAP_TYPE_UPLOAD, none, D3D12_RESOURCE_STATE_GENERIC_READ);
        let back = committed(D3D12_HEAP_TYPE_READBACK, none, D3D12_RESOURCE_STATE_COPY_DEST);
        let out = committed(D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON);
        let mapped = |b: &ID3D12Resource| {
            let mut at = std::ptr::null_mut();
            b.Map(0, None, Some(&mut at)).expect("mapped");
            at.cast::<u32>()
        };
        let (up, read) = (mapped(&upload), mapped(&back));

        let views: ID3D12DescriptorHeap = device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: 4096,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                ..Default::default()
            })
            .expect("a view heap");
        let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
        let range = |kind, count, at| D3D12_DESCRIPTOR_RANGE {
            RangeType: kind,
            NumDescriptors: count,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: at,
        };
        let ranges = [range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 2, 0), range(D3D12_DESCRIPTOR_RANGE_TYPE_CBV, 1, 2)];
        let root = |kind, register| D3D12_ROOT_PARAMETER {
            ParameterType: kind,
            Anonymous: D3D12_ROOT_PARAMETER_0 { Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: register, RegisterSpace: 0 } },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        };
        let params = [
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 2, pDescriptorRanges: ranges.as_ptr() },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            },
            root(D3D12_ROOT_PARAMETER_TYPE_SRV, 2),
            root(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 1, RegisterSpace: 0, Num32BitValues: 3 },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            },
        ];
        let desc = D3D12_ROOT_SIGNATURE_DESC { NumParameters: 4, pParameters: params.as_ptr(), ..Default::default() };
        let mut blob = None;
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None).expect("a root signature");
        let blob = blob.expect("a root signature");
        let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
        let signature: ID3D12RootSignature = device.CreateRootSignature(0, bytes).expect("a root signature");
        let mut code = None;
        D3DCompile(SOURCE.as_ptr().cast(), SOURCE.len(), None, None, None, s!("main"), s!("cs_5_1"), 0, 0, &mut code, None)
            .expect("the program");
        let code = code.expect("the program");
        let mut pso = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::ManuallyDrop::new(Some(signature.clone())),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.GetBufferPointer(), BytecodeLength: code.GetBufferSize() },
            ..Default::default()
        };
        let pipeline: ID3D12PipelineState = device.CreateComputePipelineState(&pso).expect("a pipeline");
        std::mem::ManuallyDrop::drop(&mut pso.pRootSignature);

        let queue = |kind| -> ID3D12CommandQueue {
            device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: kind, ..Default::default() }).expect("a queue")
        };
        let (copy_queue, direct) = (queue(D3D12_COMMAND_LIST_TYPE_COPY), queue(D3D12_COMMAND_LIST_TYPE_DIRECT));
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
        let value = std::cell::Cell::new(0u64);
        let run = |kind, queue: &ID3D12CommandQueue, record: &dyn Fn(&ID3D12GraphicsCommandList)| {
            let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(kind).expect("an allocator");
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, kind, &alloc, None).expect("a list");
            record(&list);
            list.Close().expect("the list closes");
            queue.ExecuteCommandLists(&[Some(list.cast().expect("a list"))]);
            value.set(value.get() + 1);
            queue.Signal(&fence, value.get()).expect("a signal");
            fence.SetEventOnCompletion(value.get(), windows::Win32::Foundation::HANDLE::default()).expect("the wait");
        };

        struct Held {
            buffer: ID3D12Resource,
            piece: Piece,
            spot: Spot,
            words: Vec<u32>,
        }
        let pack: Mutex<Pack<ID3D12Resource>> = Mutex::new(Pack::new());
        let heaps = std::cell::Cell::new(0u32);
        let clock = std::cell::Cell::new(IDLE);
        let place = |len: u64, zeroed: bool| {
            let (buffer, spot, piece) = take(&pack, clock.get(), len, true, zeroed, || {
                heaps.set(heaps.get() + 1);
                // (Without a resource state, as `part` asks for it.)
                let kind = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
                let desc = D3D12_RESOURCE_DESC { Width: SHARED, ..out.GetDesc() };
                Some(crate::host::stateless_buffer(&device, &kind, &desc).expect("a buffer"))
            })
            .expect("a place");
            Held { buffer, piece, spot, words: vec![0; len as usize / 4] }
        };
        let fill = |held: &mut [Held], pick: &dyn Fn(usize) -> bool, seed: u32| {
            let mut at = 0u64;
            let mut sends = Vec::new();
            for (n, h) in held.iter_mut().enumerate().filter(|(n, _)| pick(*n)) {
                for (w, word) in h.words.iter_mut().enumerate() {
                    *word = seed ^ (n as u32) << 18 ^ w as u32 ^ 0x8000_0000;
                    up.add(at as usize / 4 + w).write(*word);
                }
                sends.push((n, at));
                // (As a first upload: zeros behind the bytes, to the end of the place.)
                let room = (h.spot.width - h.spot.base) as usize / 4;
                (h.words.len()..room).for_each(|w| up.add(at as usize / 4 + w).write(0));
                at += room as u64 * 4;
            }
            assert!(at <= SIDE);
            run(D3D12_COMMAND_LIST_TYPE_COPY, &copy_queue, &|l| {
                for &(n, at) in &sends {
                    l.CopyBufferRegion(&held[n].buffer, held[n].spot.base, &upload, at, held[n].spot.width - held[n].spot.base);
                }
            });
        };
        let check = |held: &[Held], when: &str| {
            let mut at = 0u32;
            let mut from = Vec::new();
            for (n, h) in held.iter().enumerate() {
                let (words, base) = (h.words.len() as u32, h.spot.base);
                let cpu = |k: usize| D3D12_CPU_DESCRIPTOR_HANDLE {
                    ptr: views.GetCPUDescriptorHandleForHeapStart().ptr + (n * 3 + k) * step,
                };
                let srv = |format, first, count, flags| D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: format,
                    ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_SRV { FirstElement: first, NumElements: count, StructureByteStride: 0, Flags: flags },
                    },
                };
                let raw = srv(DXGI_FORMAT_R32_TYPELESS, base / 4, words, D3D12_BUFFER_SRV_FLAG_RAW);
                let threes = srv(DXGI_FORMAT_R32G32B32_UINT, base / 12, words / 3, D3D12_BUFFER_SRV_FLAG_NONE);
                device.CreateShaderResourceView(&h.buffer, Some(&raw), cpu(0));
                device.CreateShaderResourceView(&h.buffer, Some(&threes), cpu(1));
                let constants = D3D12_CONSTANT_BUFFER_VIEW_DESC {
                    BufferLocation: h.buffer.GetGPUVirtualAddress() + base,
                    SizeInBytes: (words * 4).min(65536).next_multiple_of(256),
                };
                device.CreateConstantBufferView(Some(&constants), cpu(2));
                from.push(at);
                at += words * 16 + ZEROS as u32;
            }
            assert!(u64::from(at) <= SIDE);
            run(D3D12_COMMAND_LIST_TYPE_DIRECT, &direct, &|l| {
                l.SetDescriptorHeaps(&[Some(views.clone())]);
                l.SetComputeRootSignature(&signature);
                l.SetPipelineState(&pipeline);
                l.SetComputeRootUnorderedAccessView(2, out.GetGPUVirtualAddress());
                for (n, h) in held.iter().enumerate() {
                    let gpu = views.GetGPUDescriptorHandleForHeapStart().ptr + (n * 3 * step) as u64;
                    l.SetComputeRootDescriptorTable(0, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu });
                    l.SetComputeRootShaderResourceView(1, h.buffer.GetGPUVirtualAddress() + h.spot.base);
                    let k = [h.words.len() as u32, from[n], ZEROS as u32 / 4];
                    l.SetComputeRoot32BitConstants(3, 3, k.as_ptr().cast(), 0);
                    l.Dispatch(1, 1, 1);
                }
                l.ResourceBarrier(&[crate::host::transition(
                    &out,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                )]);
                l.CopyBufferRegion(&back, 0, &out, 0, u64::from(at));
            });
            for (n, h) in held.iter().enumerate() {
                for (view, name) in ["raw", "12-byte", "root", "constant"].iter().enumerate() {
                    let first = from[n] as usize / 4 + view * h.words.len();
                    let got = std::slice::from_raw_parts(read.add(first), h.words.len());
                    assert!(got == h.words, "{when}: copy {n} at {:?} through its {name} view", h.spot);
                }
                let behind = std::slice::from_raw_parts(read.add(from[n] as usize / 4 + 4 * h.words.len()), ZEROS as usize / 4);
                assert!(behind.iter().all(|&w| w == 0), "{when}: zeros behind copy {n} at {:?} through a root view", h.spot);
            }
        };

        // (12 bytes a multiple: every view reads whole elements.)
        let mut held: Vec<Held> = (0..300u64).map(|n| place(12 * (1 + n * 7919 % [20, 300, 1500, 9000][(n % 16 / 5) as usize]), false)).collect();
        let buffers: std::collections::HashSet<_> = held.iter().map(|h| h.buffer.as_raw() as usize).collect();
        assert!(buffers.len() < 10, "{} buffers", buffers.len());
        check(&held, "made");
        let mut still = 0u32;
        fill(&mut held, &|_| true, 0x5a5a);
        check(&held, "filled");
        fill(&mut held, &|n| n % 3 == 0, 0x1234_5678);
        check(&held, "a third written again");
        // A program writes a part in the list that reads others of its buffer, before and after it and at once:
        // the short copy's words four times over, one for each view.
        let words = |n: usize| held[n].words.len();
        let (short, long) = (0..held.len())
            .flat_map(|a| (0..held.len()).map(move |b| (a, b)))
            .find(|&(a, b)| a != b && words(b) >= 4 * words(a) && held[a].buffer == held[b].buffer)
            .expect("a short copy and a long one in one buffer");
        run(D3D12_COMMAND_LIST_TYPE_DIRECT, &direct, &|l| {
            l.SetDescriptorHeaps(&[Some(views.clone())]);
            l.SetComputeRootSignature(&signature);
            l.SetPipelineState(&pipeline);
            for (n, to) in [(short, &out), (short, &held[long].buffer), (short, &out)] {
                let base = if *to == out { 0 } else { held[long].spot.base };
                let gpu = views.GetGPUDescriptorHandleForHeapStart().ptr + (n * 3 * step) as u64;
                l.SetComputeRootDescriptorTable(0, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu });
                l.SetComputeRootShaderResourceView(1, held[n].buffer.GetGPUVirtualAddress() + held[n].spot.base);
                l.SetComputeRootUnorderedAccessView(2, to.GetGPUVirtualAddress() + base);
                let k = [words(n) as u32, 0, 0];
                l.SetComputeRoot32BitConstants(3, 3, k.as_ptr().cast(), 0);
                l.Dispatch(1, 1, 1);
                // (As the layer's own: over all memory, naming no buffer.)
                l.ResourceBarrier(&[D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() }]);
            }
        });
        let four = held[short].words.repeat(4);
        held[long].words[..four.len()].copy_from_slice(&four);
        check(&held, "a part written by a program beside the parts it read");
        // The copy queue writes every other copy, over and over so that it is at it still, while the
        // other queue reads those between them in the same buffer.
        for round in 0..8u32 {
            let (mut odd, mut even): (Vec<_>, Vec<_>) = (Vec::new(), Vec::new());
            for (n, h) in held.drain(..).enumerate() {
                if n % 2 == 1 { odd.push(h) } else { even.push(h) }
            }
            let mut from = vec![0u64];
            for (n, h) in odd.iter_mut().enumerate() {
                let at = *from.last().unwrap() as usize / 4;
                for (w, word) in h.words.iter_mut().enumerate() {
                    *word = 0x4000_0000 | round << 24 | (n as u32) << 14 ^ w as u32;
                    up.add(at + w).write(*word);
                }
                from.push(((at + h.words.len()) * 4) as u64);
            }
            assert!(*from.last().unwrap() <= SIDE);
            let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY).expect("an allocator");
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &alloc, None).expect("a list");
            for _ in 0..100 {
                for (h, &at) in odd.iter().zip(&from) {
                    list.CopyBufferRegion(&h.buffer, h.spot.base, &upload, at, h.words.len() as u64 * 4);
                }
            }
            list.Close().expect("the list closes");
            let copied: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
            copy_queue.ExecuteCommandLists(&[Some(list.cast().expect("a list"))]);
            copy_queue.Signal(&copied, 1).expect("a signal");
            check(&even, "read while their neighbours are written");
            still += u32::from(copied.GetCompletedValue() == 0);
            copied.SetEventOnCompletion(1, windows::Win32::Foundation::HANDLE::default()).expect("the wait");
            let mut odd = odd.into_iter();
            for h in even {
                held.push(h);
                held.extend(odd.next());
            }
            check(&held, "after they were written");
        }
        eprintln!("the copies ran still after the reads in {still} of 8 rounds");
        let before = heaps.get();
        for n in (0..held.len()).rev().step_by(4) {
            let Held { buffer, piece, .. } = held.remove(n);
            drop(buffer);
            assert!(pack.lock().unwrap().put_back(piece).is_none());
        }
        held.extend((0..60).map(|n| place(12 * (1 + n * 31), true)));
        check(&held, "some let go, new ones on zeros");
        let zeroed = heaps.get();
        held.extend((0..60).map(|n| place(12 * (1 + n * 13), false)));
        assert_eq!(heaps.get(), zeroed, "the places that came back are used ({before} heaps before)");
        let first = held.len() - 60;
        fill(&mut held, &|n| n >= first, 0x0f0f_0f0f);
        check(&held, "places used again");

        // A list that reads a copy, recorded and not sent, when the copy is let go with nothing running on the
        // card. (Its buffer is kept here only for the debug layer, which asks for it at the submission.)
        let one = held.swap_remove(first);
        let bytes = one.words.len() as u64 * 4;
        let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
        let waiting: ID3D12GraphicsCommandList =
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).expect("a list");
        waiting.CopyBufferRegion(&back, 0, &one.buffer, one.spot.base, bytes);
        waiting.Close().expect("the list closes");
        let now = |frame| Clock { started: value.get(), finished: value.get(), frame };
        pack.lock().unwrap().rest(one.piece, now(100));
        let in_its_place = |h: &Held| h.piece.heap == one.piece.heap && h.piece.from < one.piece.to && one.piece.from < h.piece.to;
        for frame in 100..100 + FRAMES {
            clock.set(now(frame));
            let first = held.len();
            held.extend((0..40).map(|n| place(12 * (1 + n * 3), false)));
            assert!(!held[first..].iter().any(in_its_place), "frame {frame}");
            // (A submission of others, finished.)
            fill(&mut held, &|n| n >= first, 0x3300_0000 | frame as u32);
        }
        direct.ExecuteCommandLists(&[Some(waiting.cast().expect("a list"))]);
        value.set(value.get() + 1);
        direct.Signal(&fence, value.get()).expect("a signal");
        fence.SetEventOnCompletion(value.get(), windows::Win32::Foundation::HANDLE::default()).expect("the wait");
        assert!(std::slice::from_raw_parts(read, one.words.len()) == one.words, "the waiting list read its copy's bytes");
        clock.set(now(100 + FRAMES));
        let first = held.len();
        held.extend((0..40).map(|n| place(12 * (1 + n * 3), false)));
        assert!(held[first..].iter().any(in_its_place), "rested, the place is used");
        fill(&mut held, &|n| n >= first, 0x4400_0000);
        check(&held, "after the wait");

        let bad: Vec<String> = (0..info.GetNumStoredMessages())
            .filter_map(|i| {
                let mut len = 0usize;
                info.GetMessage(i, None, &mut len).ok()?;
                let mut room = vec![0u64; len.div_ceil(8)];
                let m = room.as_mut_ptr().cast::<D3D12_MESSAGE>();
                info.GetMessage(i, Some(m), &mut len).ok()?;
                let m = &*m;
                (m.Severity.0 <= D3D12_MESSAGE_SEVERITY_WARNING.0)
                    .then(|| String::from_utf8_lossy(std::slice::from_raw_parts(m.pDescription, m.DescriptionByteLength)).into_owned())
            })
            .collect();
        assert!(bad.is_empty(), "the debug layer: {} messages, first {:?}", bad.len(), bad.first());
        device.GetDeviceRemovedReason().expect("the device is there");
    }
}

#[test]
fn copies_share_their_lines_only_where_asked() {
    use Switch::{Auto, Off, On};
    let card = crate::caps::Caps { dedicated_memory: 8 << 30, ..Default::default() };
    let shared = crate::caps::Caps { uma: true, ..card };
    let on = |asked, caps, root_end| chosen_for(asked, Some(caps), root_end).on;
    assert!(on(Auto, &card, true) && !on(Auto, &shared, true) && !chosen_for(Auto, None, true).on);
    assert!([&card, &shared].iter().all(|c| on(On, c, true) && !on(Off, c, true)));
    assert!(!on(On, &card, false) && !on(Auto, &card, false), "a read past a copy would find a neighbour");
}

/// On the system's software device with the debug layer, or with `LARP_TEST_ON_CARD=1` on the largest card: many
/// rounds of uploads into parts of one buffer in one list of the graphics queue, most parts written two to four
/// times over in a round (first whole with the zeros behind, then their bytes alone), cut as the layer cuts them
/// and with nothing between the copies. Every part ends with its newest bytes and its zeros. In a buffer with a
/// resource state and in one without (`crate::host` `stateless_buffer`).
#[test]
#[ignore = "sets the debug layer for the process; the software device or the card, by name"]
fn uploads_that_overlap_in_one_list_leave_the_newest_bytes() {
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
    const PARTS: u64 = 256;
    /// A part's bytes with its zeros, and without at the most.
    const ROOM: u64 = 7168;
    const BYTES: u64 = 4096;
    const WHOLE: u64 = PARTS * ROOM;
    const ROUNDS: u32 = 200;
    let on_card = std::env::var("LARP_TEST_ON_CARD").is_ok_and(|v| v == "1");
    // SAFETY: plain creations and copies inside the buffers; everything lives until the fence is reached.
    unsafe {
        let mut debug: Option<ID3D12Debug> = None;
        D3D12GetDebugInterface(&mut debug).expect("the debug layer");
        debug.expect("the debug layer").EnableDebugLayer();
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
        let adapter: IDXGIAdapter = if on_card { largest_card(&factory) } else { factory.EnumWarpAdapter().expect("an adapter") };
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device");
        let device = device.expect("a device");
        let info: ID3D12InfoQueue = device.cast().expect("the debug layer's messages");
        let buffer = |kind, bytes, flags, state: Option<D3D12_RESOURCE_STATES>| {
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
            let Some(state) = state else { return crate::host::stateless_buffer(&device, &heap, &desc).expect("a buffer") };
            let mut made: Option<ID3D12Resource> = None;
            device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made).expect("a buffer");
            made.expect("a buffer")
        };
        let none = D3D12_RESOURCE_FLAG_NONE;
        let forms = [Some(D3D12_RESOURCE_STATE_COMMON), None]
            .map(|state| buffer(D3D12_HEAP_TYPE_DEFAULT, WHOLE, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, state));
        let upload = buffer(D3D12_HEAP_TYPE_UPLOAD, 4 * WHOLE, none, Some(D3D12_RESOURCE_STATE_GENERIC_READ));
        let back = buffer(D3D12_HEAP_TYPE_READBACK, WHOLE, none, Some(D3D12_RESOURCE_STATE_COPY_DEST));
        let mapped = |b: &ID3D12Resource| {
            let mut at = std::ptr::null_mut();
            b.Map(0, None, Some(&mut at)).expect("mapped");
            at.cast::<u32>()
        };
        let (up, read) = (mapped(&upload), mapped(&back));
        let direct = D3D12_COMMAND_LIST_TYPE_DIRECT;
        let queue: ID3D12CommandQueue =
            device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: direct, ..Default::default() }).expect("a queue");
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
        let mut value = 0;
        let mut run = |record: &dyn Fn(&ID3D12GraphicsCommandList)| {
            let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(direct).expect("an allocator");
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, direct, &alloc, None).expect("a list");
            record(&list);
            list.Close().expect("the list closes");
            queue.ExecuteCommandLists(&[Some(list.cast().expect("a list"))]);
            value += 1;
            queue.Signal(&fence, value).expect("a signal");
            fence.SetEventOnCompletion(value, windows::Win32::Foundation::HANDLE::default()).expect("the wait");
            device.GetDeviceRemovedReason().expect("the card stays");
        };
        let mut overlapped = 0;
        for round in 0..ROUNDS {
            let parts = &forms[round as usize % 2];
            // (part, turn): turn 0 whole with its zeros; each turn of a part has words of its own.
            let own = |part: u64| 256 * (1 + part % (BYTES / 256));
            let sends: Vec<(u64, u64)> =
                (0..4).flat_map(|turn| (0..PARTS).filter(move |p| turn == 0 || p % 4 >= turn).map(move |p| (p, turn))).collect();
            overlapped += sends.len() as u64 - PARTS;
            let word = |part: u64, turn: u64, at: u64| (round << 20) | ((part as u32) << 12) | ((turn as u32) << 10) | (at as u32 & 0x3FF);
            let from = |&(part, turn): &(u64, u64)| turn * WHOLE + part * ROOM;
            let len = |&(part, turn): &(u64, u64)| if turn == 0 { ROOM } else { own(part) };
            for send in &sends {
                for at in 0..len(send) / 4 {
                    let w = if at * 4 < own(send.0) { word(send.0, send.1, at) } else { 0 };
                    up.add((from(send) / 4 + at) as usize).write(w);
                }
            }
            let cut = crate::host::newest_bytes(sends.len(), |i| Some((1, sends[i].0 * ROOM, len(&sends[i]))));
            run(&|l| {
                for &(i, skip, to) in &cut {
                    let n = to.expect("a part's") - skip;
                    l.CopyBufferRegion(parts, sends[i].0 * ROOM + skip, &upload, from(&sends[i]) + skip, n);
                }
            });
            run(&|l| l.CopyBufferRegion(&back, 0, parts, 0, WHOLE));
            for part in 0..PARTS {
                for at in 0..ROOM / 4 {
                    let want = if at * 4 < own(part) { word(part, part % 4, at) } else { 0 };
                    let got = read.add((part * ROOM / 4 + at) as usize).read();
                    assert_eq!(got, want, "round {round}, part {part}, word {at}");
                }
            }
        }
        eprintln!("{ROUNDS} rounds, {overlapped} uploads over older ones");
        assert_eq!(info.GetNumStoredMessages(), 0, "the debug layer has something to say");
    }
}
