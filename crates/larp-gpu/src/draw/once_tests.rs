//! Mesh executions whose draw takes nothing of the title's, bound once
//! ([`State::bind_mesh_records_once`], `LARP_MESH_DEPTH_BIND`), among others that take a constant, on the
//! software device: the same picture as with two binds, and the same state for what comes after.
//! `LARP_WARP=1 cargo test --release -p larp-gpu --lib draw::once_tests -- --ignored --test-threads=1 --nocapture`

use super::*;
use crate::pipeline::host::MeshRecords;
use larp_shader::emit::{SLOT_MESH_PLACE, SLOT_MESH_RECORDS};
use std::sync::atomic::Ordering::Relaxed;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_D32_FLOAT, DXGI_SAMPLE_DESC};

/// A record is its execution's number. `alone` draws the column of that number; `told` the column its
/// own constant says, at a depth of the record's.
const SOURCE: &str = "
cbuffer Item : register(b0) { uint item; };
RWByteAddressBuffer records : register(u0);
RWByteAddressBuffer place : register(u1);
// (Behind the number, a record's count of triangles and their corners, for the look of `check`.)
[numthreads(1, 1, 1)] void write(uint3 id : SV_GroupID) {
    uint at = place.Load(0) + id.x * 256u, live = item & 255;
    records.Store2(at, uint2(item, live));
    for (uint t = 0; t < live && t < 60; t++) records.Store(at + 16 + 4 * t, 1);
}
float4 corner(uint v, float column, float depth) {
    float x = (column + (v == 1 ? 1.0 : 0.0)) / 32.0 - 1.0;
    return float4(x, v == 2 ? -7.0 : 1.0, depth, 1);
}
uint record(uint group) { return records.Load(place.Load(0) + group * 256u); }
float4 alone(uint v : SV_VertexID, uint group : SV_InstanceID) : SV_Position { return corner(v, record(group), 0.75); }
float4 told(uint v : SV_VertexID, uint group : SV_InstanceID) : SV_Position {
    return corner(v, item, (record(group) + 1) / 256.0);
}
// As a mesh's record: its number of triangles in the low byte, those past it nowhere. Each its column,
// from the record's on (its top three bits are the copies).
float4 many(uint v : SV_VertexID, uint group : SV_InstanceID) : SV_Position {
    uint r = record(group), t = v / 3;
    return t < (r & 255) ? corner(v % 3, (r >> 8 & 255) + t, 0.5) : float4(0, 0, 0, 1);
}
";
const WIDTH: u32 = 64;
/// The most triangles of a record of `many`.
const MOST: u32 = 128;
const ROW: u32 = 256;

struct Kit {
    alone: HostPipeline,
    told: HostPipeline,
    many: HostPipeline,
    args: ID3D12Resource,
    depth: ID3D12Resource,
    view: D3D12_CPU_DESCRIPTOR_HANDLE,
    _heap: ID3D12DescriptorHeap,
}

fn compiled(entry: windows::core::PCSTR, target: windows::core::PCSTR) -> windows::Win32::Graphics::Direct3D::ID3DBlob {
    let mut code = None;
    // SAFETY: the source lives through the call; the out pointer is ours.
    unsafe { D3DCompile(SOURCE.as_ptr().cast(), SOURCE.len(), None, None, None, entry, target, 0, 0, &mut code, None) }.unwrap();
    code.unwrap()
}

/// The records and their place at parameters 0 and 1, with `constant` one dword at 2.
fn root(host: &crate::host::Host, constant: bool) -> ID3D12RootSignature {
    let mut params = vec![
        crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
        crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 1),
    ];
    if constant {
        params.push(crate::host::root_param_constants(0, 1));
    }
    crate::host::root_signature_from_params(&host.device, &params).unwrap()
}

impl Kit {
    fn new(host: &crate::host::Host) -> Kit {
        let uavs = [(SLOT_MESH_RECORDS, 0), (SLOT_MESH_PLACE, 1)];
        // SAFETY: plain D3D12 calls on live objects; the descriptions point at data that outlives them.
        unsafe {
            let code = |b: &windows::Win32::Graphics::Direct3D::ID3DBlob| D3D12_SHADER_BYTECODE {
                pShaderBytecode: b.GetBufferPointer(),
                BytecodeLength: b.GetBufferSize(),
            };
            let mesh = |vs: windows::core::PCSTR, constant: bool, corners: u32| {
                let write = compiled(windows::core::s!("write"), windows::core::s!("cs_5_1"));
                let draw = compiled(vs, windows::core::s!("vs_5_1"));
                let (cs_root, vs_root) = (root(host, true), root(host, constant));
                let compute: ID3D12PipelineState = host
                    .device
                    .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                        pRootSignature: std::mem::transmute_copy(&cs_root),
                        CS: code(&write),
                        ..Default::default()
                    })
                    .unwrap();
                let graphics: ID3D12PipelineState = host
                    .device
                    .CreateGraphicsPipelineState(&D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                        pRootSignature: std::mem::transmute_copy(&vs_root),
                        VS: code(&draw),
                        SampleMask: u32::MAX,
                        RasterizerState: D3D12_RASTERIZER_DESC {
                            FillMode: D3D12_FILL_MODE_SOLID,
                            CullMode: D3D12_CULL_MODE_NONE,
                            DepthClipEnable: true.into(),
                            ..Default::default()
                        },
                        DepthStencilState: D3D12_DEPTH_STENCIL_DESC {
                            DepthEnable: true.into(),
                            DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ALL,
                            DepthFunc: D3D12_COMPARISON_FUNC_LESS,
                            ..Default::default()
                        },
                        DSVFormat: DXGI_FORMAT_D32_FLOAT,
                        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        ..Default::default()
                    })
                    .unwrap();
                let mut p = HostPipeline::for_test(false, &graphics, &vs_root, &uavs, constant.then_some(2));
                p.records = Some(Box::new(MeshRecords {
                    cs: HostPipeline::for_test(true, &compute, &cs_root, &uavs, Some(2)),
                    record_bytes: 256,
                    corners,
                    draw: true,
                    writes_indices: false,
                    indexed: false,
                    header: None,
                }));
                p
            };
            let (alone, told) = (mesh(windows::core::s!("alone"), false, 3), mesh(windows::core::s!("told"), true, 3));
            let mut many = mesh(windows::core::s!("many"), false, 3 * MOST);
            many.records.as_mut().unwrap().header = Some(crate::pipeline::fullest::Header { table: 1, at: 32, ways: Some(0) });
            assert!(alone.draws_records_alone() && !told.draws_records_alone());
            let (args, words) = host.upload_buffer(crate::hostmem::Pool::Bind, 12).unwrap();
            words.cast::<[u32; 3]>().write([1, 1, 1]);
            let heap: ID3D12DescriptorHeap = host
                .device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_DSV, NumDescriptors: 1, ..Default::default() })
                .unwrap();
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(WIDTH),
                Height: 2,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_D32_FLOAT,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
                ..Default::default()
            };
            let mut depth: Option<ID3D12Resource> = None;
            let own = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            host.device
                .CreateCommittedResource(&own, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_DEPTH_WRITE, None, &mut depth)
                .unwrap();
            let (depth, view) = (depth.unwrap(), heap.GetCPUDescriptorHandleForHeapStart());
            host.device.CreateDepthStencilView(&depth, None, view);
            Kit { alone, told, many, args, depth, view, _heap: heap }
        }
    }

    /// One mesh execution, number `item`, as the title's.
    fn mesh(&self, state: &mut State, list: &HostList, item: u32, told: bool) {
        set(&mut state.graphics, 0, Root::Constants(vec![item]));
        let p = if told { &self.told } else { &self.alone };
        assert!(state.defer_mesh(list, p, p.records.as_deref().unwrap(), (&self.args, 0), None, 12));
    }
}

/// The depth of every column after a list that `record` fills, with the depth buffer and its viewport set.
fn drawn(kit: &Kit, once: bool, record: impl FnOnce(&mut State, &HostList)) -> Vec<f32> {
    let host = crate::host::host().expect("D3D12");
    crate::meshrecords::TEST_ONCE.store(u8::from(once), Relaxed);
    let bytes = u64::from(ROW);
    // SAFETY: plain D3D12 calls on live objects; the list is run and waited for before the bytes are read.
    let read = unsafe {
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
        let mut back: Option<ID3D12Resource> = None;
        let desc = D3D12_RESOURCE_DESC { Width: bytes, Flags: D3D12_RESOURCE_FLAG_NONE, ..kit.args.GetDesc() };
        host.device
            .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut back)
            .unwrap();
        let back = back.unwrap();
        let list = host.new_list().unwrap();
        let l = list.list();
        l.ClearDepthStencilView(kit.view, D3D12_CLEAR_FLAG_DEPTH, 1.0, 0, None);
        l.OMSetRenderTargets(0, None, false, Some(&kit.view));
        l.RSSetViewports(&[D3D12_VIEWPORT { Width: WIDTH as f32, Height: 2.0, MaxDepth: 1.0, ..Default::default() }]);
        l.RSSetScissorRects(&[windows::Win32::Foundation::RECT { left: 0, top: 0, right: WIDTH as i32, bottom: 2 }]);
        let mut state = State::default();
        record(&mut state, &list);
        l.ResourceBarrier(&[crate::host::transition(&kit.depth, D3D12_RESOURCE_STATE_DEPTH_WRITE, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&back),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS,
                        Width: WIDTH,
                        Height: 1,
                        Depth: 1,
                        RowPitch: ROW,
                    },
                },
            },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&kit.depth),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        l.CopyTextureRegion(&to, 0, 0, 0, &from, Some(&D3D12_BOX { left: 0, top: 0, front: 0, right: WIDTH, bottom: 1, back: 1 }));
        l.ResourceBarrier(&[crate::host::transition(&kit.depth, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_DEPTH_WRITE)]);
        list.close();
        host.execute(&[&list]);
        let mut at = std::ptr::null_mut();
        back.Map(0, None, Some(&mut at)).unwrap();
        let read = std::slice::from_raw_parts(at.cast::<f32>(), WIDTH as usize).to_vec();
        list.release();
        read
    };
    crate::meshrecords::TEST_ONCE.store(2, Relaxed);
    read
}

/// Batches, commands between them and an ordinary draw behind them.
fn picture(kit: &Kit, once: bool) -> Vec<f32> {
    drawn(kit, once, |state, list| {
        // (A number, and whether its draw takes the constant.)
        for (n, told) in [(1, false), (2, false), (3, true), (4, false), (5, true), (6, true), (7, false)] {
            kit.mesh(state, list, n, told);
        }
        state.flush_mesh(list);
        // A batch of one kind each, and one that begins as the last ended.
        for batch in [&[(8, false)][..], &[(9, true)], &[(10, true), (11, false)], &[(12, false), (13, false), (14, true)]] {
            for &(n, told) in batch {
                kit.mesh(state, list, n, told);
            }
            state.flush_mesh(list);
        }
        // An ordinary draw behind a batch that ended with a draw bound once: it finds nothing taken for
        // set that is not. (It reads the first record of the batch before.)
        kit.mesh(state, list, 15, true);
        kit.mesh(state, list, 16, false);
        state.flush_mesh(list);
        for n in [40, 41] {
            set(&mut state.graphics, 0, Root::Constants(vec![n]));
            assert!(state.bind(list, &kit.told, false));
            // SAFETY: an open list with all of it bound.
            unsafe {
                list.list().IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY(4));
                list.list().DrawInstanced(3, 1, 0, 0);
            }
        }
        // And executions behind ordinary draws, up to the end of the list.
        kit.mesh(state, list, 17, false);
        kit.mesh(state, list, 18, true);
        state.flush_mesh(list);
    })
}

#[test]
#[ignore = "the software device: LARP_WARP=1; run alone"]
fn draws_bound_once_give_the_same_picture() {
    let _one = crate::softdevice::one();
    let host = crate::host::host().expect("D3D12");
    let kit = Kit::new(host);
    crate::meshrecords::taken_for_test();
    let two = picture(&kit, false);
    assert_eq!(crate::meshrecords::taken_for_test(), 0);
    let mut expected = vec![1.0f32; WIDTH as usize];
    for n in [1, 2, 4, 7, 8, 11, 12, 13, 16, 17] {
        expected[n] = 0.75;
    }
    for n in [3, 5, 6, 9, 10, 14, 15, 18] {
        expected[n] = (n as f32 + 1.0) / 256.0;
    }
    // (The record at the buffer's start: the batch before wrote its first there, or the one before that.)
    let ordinary = two[40];
    assert!(ordinary < 1.0 && two[41] == ordinary, "the draws behind the batch are there: {two:?}");
    (expected[40], expected[41]) = (ordinary, ordinary);
    assert_eq!(two, expected, "bound twice");
    assert_eq!(picture(&kit, true), expected, "bound once");
    assert_eq!(crate::meshrecords::taken_for_test(), 10, "the binds left out");
}

/// `crate::meshrecords::args_once`: the same items for the batch, which records from them alone, and the
/// same picture, with draws bound twice and once, with room for all and not; fewer calls where executions are gathered.
#[test]
#[ignore = "the software device: LARP_WARP=1; run alone"]
fn arguments_noted_for_the_batch_alone_give_the_same() {
    use crate::meshrecords::{TEST_ARGS, args_left_for_test};
    let _one = crate::softdevice::one();
    let host = crate::host::host().expect("D3D12");
    let mut kit = Kit::new(host);
    for early in [false, true] {
        crate::meshrecords::TEST_EARLY.store(early, Relaxed);
        for once in [false, true] {
            TEST_ARGS.set(Some(false));
            args_left_for_test();
            let before = picture(&kit, once);
            assert_eq!(args_left_for_test(), 0);
            TEST_ARGS.set(Some(true));
            assert_eq!(picture(&kit, once), before, "early {early}, once {once}");
            // (18 executions, each at least its compute signature and three arguments.)
            assert!(args_left_for_test() >= 18 * 4);
        }
    }
    crate::meshrecords::TEST_EARLY.store(false, Relaxed);
    // What each item holds, field by field, after an ordinary bind and after a batch.
    let known = |args: &[Had]| -> Vec<(usize, u8, u64, Vec<u32>)> {
        let of = |h: &Had| if h.kind == Arg::Constants as u8 { (0, h.words.clone()) } else { (h.value, Vec::new()) };
        args.iter().enumerate().filter(|(_, h)| h.kind != 0).map(|(p, h)| (p, h.kind, of(h).0, of(h).1)).collect()
    };
    let items = |quiet: bool, once: bool| {
        TEST_ARGS.set(Some(quiet));
        crate::meshrecords::TEST_ONCE.store(u8::from(once), Relaxed);
        let list = host.new_list().unwrap();
        let mut state = State::default();
        let mut all = Vec::new();
        set(&mut state.graphics, 0, Root::Constants(vec![40]));
        assert!(state.bind(&list, &kit.told, false));
        for _ in 0..2 {
            for (n, told) in [(1, true), (2, false), (3, true), (3, true), (4, false)] {
                kit.mesh(&mut state, &list, n, told);
            }
            all.extend(state.deferred.iter().map(|it| {
                let roots = [it.cs.1.as_raw() as usize, it.draw.as_ref().unwrap().1.as_raw() as usize];
                (roots, known(&it.compute_args), known(&it.graphics_args), it.records_cs, it.records_vs, it.place_cs, it.place_vs, it.base)
            }));
            state.flush_mesh(&list);
            assert!(!state.sent.ahead && !state.sent.quiet && state.host_roots == [0; 2]);
        }
        list.close();
        list.release();
        all
    };
    for once in [false, true] {
        assert_eq!(items(true, once), items(false, once), "once {once}");
    }
    // An execution noted, then a bind that sends with no batch between (as where a gathered bind fails):
    // it takes nothing for set.
    TEST_ARGS.set(Some(true));
    crate::meshrecords::TEST_ONCE.store(0, Relaxed);
    let got = drawn(&kit, false, |state, list| {
        kit.mesh(state, list, 20, true);
        state.deferred.clear();
        assert!(state.sent.ahead && state.host_roots[0] != 0);
        set(&mut state.graphics, 0, Root::Constants(vec![20]));
        assert!(state.bind(list, &kit.told, false));
        assert!(!state.sent.ahead);
        // SAFETY: an open list with all of it bound.
        unsafe {
            list.list().IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY(4));
            list.list().DrawInstanced(3, 1, 0, 0);
        }
    });
    assert!(got[20] < 1.0, "{got:?}");
    // What has no room runs after its batch from the same items.
    let room = crate::meshrecords::batch_room(crate::meshrecords::records().unwrap());
    for p in [&mut kit.alone, &mut kit.told] {
        p.records.as_mut().unwrap().record_bytes = (room / 5) as u32 & !255;
    }
    let crowded = |quiet: bool, once: bool| {
        TEST_ARGS.set(Some(quiet));
        drawn(&kit, once, |state, list| {
            (1..=12).for_each(|n| kit.mesh(state, list, n, n % 4 == 3));
            crate::meshrecords::set_again_for_test(true);
            state.flush_mesh(list);
            crate::meshrecords::set_again_for_test(false);
        })
    };
    for once in [false, true] {
        let before = crowded(false, once);
        assert!((1..=12).all(|n| before[n] < 1.0));
        assert_eq!(crowded(true, once), before, "once {once}");
    }
    // With the debug layer (LARP_D3D12_DEBUG=1): it has nothing against any of it.
    if let Ok(queue) = host.device.cast::<ID3D12InfoQueue>() {
        // SAFETY: a live device's queue; each message is read into memory of the size it asked for.
        let said: Vec<String> = (0..unsafe { queue.GetNumStoredMessages() })
            .filter_map(|n| unsafe {
                let mut bytes = 0;
                queue.GetMessage(n, None, &mut bytes).ok()?;
                let mut room = vec![0u64; bytes.div_ceil(8)];
                let message = room.as_mut_ptr().cast::<D3D12_MESSAGE>();
                queue.GetMessage(n, Some(message), &mut bytes).ok()?;
                let m = &*message;
                (m.Severity.0 <= D3D12_MESSAGE_SEVERITY_ERROR.0)
                    .then(|| String::from_utf8_lossy(std::slice::from_raw_parts(m.pDescription, m.DescriptionByteLength)).into_owned())
            })
            .collect();
        println!("debug layer: {} errors", said.len());
        assert!(said.is_empty(), "{said:#?}");
    }
    TEST_ARGS.set(None);
    crate::meshrecords::TEST_ONCE.store(2, Relaxed);
}

/// [`batch_names`]: the same picture, no mark for what is only gathered, and the programs in the
/// batch's own marks.
#[test]
#[ignore = "the software device: LARP_WARP=1; run alone"]
fn a_batch_names_its_programs_in_its_own_marks() {
    let _one = crate::softdevice::one();
    let host = crate::host::host().expect("D3D12");
    let kit = Kit::new(host);
    for (p, names) in [(&kit.alone, ["compute a", "draws: vertex a"]), (&kit.told, ["compute t", "draws: vertex t"])] {
        p.records.as_ref().unwrap().cs.card_name.set(names[0]).unwrap();
        p.card_name.set(names[1]).unwrap();
    }
    let run = |names: bool, once: bool| {
        BATCH_NAMES_FOR_TEST.set(Some(names));
        let mut marks = Default::default();
        let picture = drawn(&kit, once, |state, list| {
            for (n, told) in [(1, false), (2, false), (3, true)] {
                kit.mesh(state, list, n, told);
            }
            state.flush_mesh(list);
            set(&mut state.graphics, 0, Root::Constants(vec![40]));
            assert!(state.bind(list, &kit.told, false));
            marks = crate::cardzones::card_marks(list).named();
        });
        BATCH_NAMES_FOR_TEST.set(None);
        (picture, marks)
    };
    let (before, (all, none)) = run(false, false);
    let (after, (marks, within)) = run(true, false);
    assert_eq!(after, before);
    assert_eq!(run(true, true), (after, (marks.clone(), within.clone())), "bound once");
    assert!(before[1] == 0.75 && before[3] < 1.0);
    assert!(all.len() > marks.len() && all.iter().any(|n| n == "compute a") && none.is_empty(), "{all:?}, {none:?}");
    let batch = ["clamps", "compute", "draws"].map(|what| format!("layer: mesh records batch, {what}"));
    // (And the bind behind the batch has its mark as ever.)
    assert_eq!(marks, [&batch[..], &["draws: vertex t".to_owned()]].concat());
    assert_eq!(within, [(2, "compute a"), (2, "compute t"), (3, "draws: vertex a"), (3, "draws: vertex t")]);
}

/// What a batch has no room for is drawn after it, bound once as bound twice; without that run some
/// are missing, so the batch was too large.
#[test]
#[ignore = "the software device: LARP_WARP=1; run alone"]
fn what_has_no_room_is_drawn_bound_once_too() {
    let _one = crate::softdevice::one();
    let host = crate::host::host().expect("D3D12");
    let mut kit = Kit::new(host);
    let room = crate::meshrecords::batch_room(crate::meshrecords::records().unwrap());
    // (Five fit; each writes its group's first words alone.)
    let record = (room / 5) as u32 & !255;
    for p in [&mut kit.alone, &mut kit.told] {
        p.records.as_mut().unwrap().record_bytes = record;
    }
    let told = |n: u32| n % 4 == 3;
    let mut expected = vec![1.0f32; WIDTH as usize];
    for n in 1..=12 {
        expected[n as usize] = if told(n) { (n as f32 + 1.0) / 256.0 } else { 0.75 };
    }
    crate::meshrecords::taken_for_test();
    for once in [false, true] {
        for again in [true, false] {
            let got = drawn(&kit, once, |state, list| {
                (1..=12).for_each(|n| kit.mesh(state, list, n, told(n)));
                assert_eq!(state.deferred.len(), 12, "one batch");
                crate::meshrecords::set_again_for_test(again);
                state.flush_mesh(list);
                crate::meshrecords::set_again_for_test(false);
            });
            if again {
                assert_eq!(got, expected, "once {once}");
            } else {
                assert!(got != expected && got.iter().zip(&expected).all(|(g, e)| g == e || *g == 1.0), "once {once}: {got:?}");
            }
        }
        assert_eq!(crate::meshrecords::taken_for_test(), if once { 18 } else { 0 }, "the binds left out");
    }
}

/// A thread's later batches work in the vectors of its first, which hold nothing between them.
#[test]
#[ignore = "the software device: LARP_WARP=1; run alone"]
fn a_threads_batches_share_their_room() {
    let _one = crate::softdevice::one();
    let host = crate::host::host().expect("D3D12");
    let kit = Kit::new(host);
    let list = host.new_list().unwrap();
    let mut state = State::default();
    let mut batch = |many: u32| {
        (0..many).for_each(|n| kit.mesh(&mut state, &list, n, false));
        state.flush_mesh(&list);
        let (items, room) = (ITEMS.take(), crate::indirect::FoldRoom::take());
        assert!(items.is_empty() && room.out.is_empty());
        let at = (items.as_ptr() as usize, room.out.as_ptr() as usize, items.capacity(), room.out.capacity());
        ITEMS.set(items);
        room.give_back();
        at
    };
    let first = batch(12);
    assert!(first.2 >= 12 && first.3 >= 12);
    assert_eq!([batch(3), batch(12), batch(1)], [first; 3]);
    list.close();
    list.release();
}

/// The signatures of indirect executions are lent: one object a kind and stride for every thread, and an
/// ask takes no reference of it.
#[test]
#[ignore = "the software device: LARP_WARP=1; run alone"]
fn a_signature_is_lent_not_counted() {
    let _one = crate::softdevice::one();
    let held = |s: &ID3D12CommandSignature| {
        let other = std::mem::ManuallyDrop::new(s.cast::<windows::core::IUnknown>().unwrap());
        // SAFETY: a live object; the reference taken above is given back by hand.
        unsafe { (other.vtable().Release)(other.as_raw()) }
    };
    // (Draws, indexed draws, dispatches.)
    for (kind, stride) in [(0, 16), (1, 20), (2, 12)] {
        let mine = host_signature(kind, stride).unwrap();
        let before = held(mine);
        (0..1000).for_each(|_| assert!(std::ptr::eq(host_signature(kind, stride).unwrap(), mine)));
        let others = std::thread::spawn(move || std::ptr::from_ref(host_signature(kind, stride).unwrap()) as usize).join().unwrap();
        assert_eq!((others, held(mine)), (std::ptr::from_ref(mine) as usize, before));
    }
}

/// What a bind of such a draw leaves for the batch is what [`own_draw_args`] gives, also where the
/// vector is another item's.
#[test]
#[ignore = "the software device: LARP_WARP=1; run alone"]
fn the_arguments_are_those_of_a_bind() {
    let _one = crate::softdevice::one();
    let host = crate::host::host().expect("D3D12");
    let kit = Kit::new(host);
    let list = host.new_list().unwrap();
    let mut state = State::default();
    assert!(state.bind(&list, &kit.alone, false));
    let known = |args: &[Had]| -> Vec<(usize, u8, u64)> {
        args.iter().enumerate().filter(|(_, h)| h.kind != 0).map(|(p, h)| (p, h.kind, h.value)).collect()
    };
    let bound = known(&state.sent.had[0]);
    assert_eq!(bound.len(), 2);
    let used = Had { kind: Arg::Constants as u8, value: 7, words: vec![1, 2] };
    for mut args in [Vec::new(), vec![used.clone(), used.clone(), used.clone(), used]] {
        assert!(own_draw_args(&kit.alone, &mut args));
        assert_eq!(known(&args), bound);
    }
    // A bind once leaves the graphics half of the state as it was.
    let before = (state.host_roots[0], known(&state.sent.had[0]));
    crate::meshrecords::TEST_ONCE.store(1, Relaxed);
    kit.mesh(&mut state, &list, 1, false);
    crate::meshrecords::TEST_ONCE.store(2, Relaxed);
    assert_eq!((state.host_roots[0], known(&state.sent.had[0])), before);
    assert_eq!(known(&state.deferred[0].graphics_args), bound);
    state.flush_mesh(&list);
    assert_eq!((state.host_roots, known(&state.sent.had[0]), known(&state.sent.had[1])), ([0, 0], vec![], vec![]));
    list.close();
    list.release();
}

/// A piece at `address` that holds a mesh with these groups, as its making leaves it, and the table a
/// draw of the mesh has: the view of its header in the second entry.
fn mesh_at(address: u64, id: u64, groups: &[u32]) -> (Vec<u8>, Box<[[u64; 4]; 2]>) {
    use crate::pieces::{fullest, source_tests};
    let bytes = fullest::tests::header(groups);
    source_tests::place(address, id, &bytes);
    fullest::known(address, *groups.iter().max().unwrap() as u8);
    (bytes, Box::new([[0; 4], crate::descriptor::placed_for_test(address)]))
}

/// Binds `table` as the draw's second root parameter, as a table the title filled for the draw, or
/// as one of its lasting ones.
fn bind_table(state: &mut State, table: u64, filled: bool) {
    set(&mut state.graphics, 1, Root::Table(table));
    let slots = &mut state.table_slots[0];
    if slots.len() < 2 {
        slots.resize_with(2, SlotTable::default);
    }
    slots[1].table = table;
    slots[1].described = if filled { Described::Transient(0) } else { Described::Persistent(0) };
}

/// Meshes drawn up to their fullest group give the picture of those drawn in full: whatever the
/// groups hold, with copies packed and groups from a list, from both ways of clamping, and with every
/// way a mesh's bytes change between the recording and the submission. Each triangle has a column of its
/// own, so that one left out shows. And `check` finds on the card what lies past a number that is wrong.
#[test]
#[ignore = "the software device: LARP_WARP=1; run alone"]
fn a_mesh_drawn_up_to_its_fullest_group_is_the_same_picture() {
    use crate::pieces::{fullest, gpu_written, released, source_tests};
    let _one = crate::softdevice::one();
    let host = crate::host::host().expect("D3D12");
    let kit = Kit::new(host);
    // (Below 2^40, as the title's pieces are.)
    let base = source_tests::range_at(0x60_0000_0000);
    let records = kit.many.records.as_deref().unwrap();
    // Each execution draws one group: (its triangles, the mesh's other groups', copies as a power of two).
    let meshes = [(1u32, 1, 0), (2, 9, 0), (7, 7, 0), (3, 3, 1), (6, 3, 1), (4, 1, 2), (5, 128, 0), (1, 127, 0), (8, 8, 0)];
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Then {
        Nothing,
        Released,
        Written,
        Another,
    }
    let picture = |mode: u8, then: Then| {
        fullest::FOR_TEST.store(mode, Relaxed);
        let mut kept = Vec::new();
        let mut fewer = 0;
        let got = drawn(&kit, true, |state, list| {
            let mut column = 0;
            for (k, &(live, other, copies)) in meshes.iter().enumerate() {
                let address = base + 4096 * k as u64;
                // (A packed group holds up to 2^copies of the mesh's one.)
                let one = live.div_ceil(1 << copies).max(if copies == 0 { other } else { 1 });
                let (bytes, table) = mesh_at(address, 100 + k as u64, &[live.div_ceil(1 << copies), one]);
                // (The constant is the record too: its number, and in its top bits the copies.)
                let packed = if copies == 0 { 0 } else { 3 << 27 };
                // (By turns: every other execution of the batch in full.)
                fullest::turn_for_test(k % 2 == 0);
                let constant = copies << 29 | packed | column << 8 | live;
                bind_table(state, table.as_ptr() as u64, true);
                let corners = |state: &mut State, constant: u32| {
                    set(&mut state.graphics, 0, Root::Constants(vec![constant]));
                    state.fullest(list, records).map(|(corners, _)| corners)
                };
                // Groups from a list have the header's counts too; copies marked as the title never does say nothing.
                assert_eq!(corners(state, constant | 1 << 28), corners(state, constant));
                assert_eq!(corners(state, 1 << 29 | 1 << 28), None);
                set(&mut state.graphics, 0, Root::Constants(vec![constant]));
                // A table the title may write after the bind says nothing of what the card reads.
                bind_table(state, table.as_ptr() as u64, false);
                assert!(state.fullest(list, records).is_none());
                bind_table(state, table.as_ptr() as u64, true);
                assert!(state.defer_mesh(list, &kit.many, records, (&kit.args, 0), None, 12));
                let item = state.deferred.last().unwrap();
                fewer += usize::from(item.fullest.is_some());
                if let Some((corners, _)) = item.fullest {
                    assert!(corners >= 3 * live && corners < 3 * MOST, "{live} of {corners}");
                }
                column += live;
                kept.push((address, bytes, table));
            }
            state.flush_mesh(list);
            // Between the recording and the submission. (The records say the same: that nothing is cut is
            // seen in what the clamp was told.)
            for (address, bytes, _) in &kept {
                match then {
                    Then::Nothing => {}
                    Then::Released => released(bytes.as_ptr() as usize, bytes.len()),
                    Then::Written => gpu_written(*address, 4),
                    Then::Another => {
                        released(bytes.as_ptr() as usize, bytes.len());
                        source_tests::place(*address, 900, bytes);
                        fullest::known(*address, 1);
                    }
                }
            }
        });
        for (_, bytes, _) in &kept {
            released(bytes.as_ptr() as usize, bytes.len());
        }
        fullest::FOR_TEST.store(0, Relaxed);
        (got, fewer)
    };
    let mut expected = vec![1.0f32; WIDTH as usize];
    expected[..meshes.iter().map(|m| m.0 as usize).sum()].fill(0.5);
    let (full, fewer) = picture(1, Then::Nothing);
    assert_eq!((full, fewer), (expected.clone(), 0));
    fullest::taken_for_test();
    // All but the mesh with a full group.
    let some = meshes.len() - 1;
    for then in [Then::Nothing, Then::Released, Then::Written, Then::Another] {
        let (got, fewer) = picture(2, then);
        assert_eq!((got, fewer), (expected.clone(), some), "{then:?}");
        let back = fullest::taken_for_test();
        match then {
            Then::Nothing => assert_eq!(back, 0),
            // (Two are made again with the number they had.)
            Then::Another => assert_eq!(back, some as u64 - 2),
            _ => assert_eq!(back, some as u64),
        }
    }
    // By turns: one batch of both kinds, the same picture. (The mesh with a full group is at 6.)
    let (got, fewer) = picture(4, Then::Nothing);
    assert_eq!((got, fewer), (expected.clone(), meshes.iter().step_by(2).filter(|m| m.1 != 128).count()));
    assert_eq!(fullest::taken_for_test(), 0);
    // `check` on the card. (A list's words are read as the list is used again.)
    let looked = |wrong: bool| {
        fullest::looked_for_test();
        if wrong {
            // A header that says less than its group's 7: those past 2 are lost.
            fullest::FOR_TEST.store(3, Relaxed);
            let got = drawn(&kit, true, |state, list| {
                let (bytes, table) = mesh_at(base, 300, &[2]);
                set(&mut state.graphics, 0, Root::Constants(vec![7]));
                bind_table(state, table.as_ptr() as u64, true);
                assert!(state.defer_mesh(list, &kit.many, records, (&kit.args, 0), None, 12));
                state.flush_mesh(list);
                released(bytes.as_ptr() as usize, bytes.len());
                // (Kept as it was: the submission would set it back.)
                fullest::known(base, 2);
            });
            assert_eq!(got.iter().filter(|d| **d < 1.0).count(), 2);
        } else {
            assert_eq!(picture(3, Then::Nothing), (expected.clone(), some));
        }
        picture(1, Then::Nothing);
        fullest::looked_for_test()
    };
    assert_eq!(looked(false), [0, meshes.len() as u64]);
    assert_eq!(looked(true), [5, 1]);
    fullest::taken_for_test();
    source_tests::range_at(0);
}

/// ns an execution to gather a mesh whose fullest group is known, in full and up to it, in turns
/// (`LARP_BENCH_DEPTH=1` for the figures).
#[test]
#[ignore = "the software device: LARP_WARP=1; run alone"]
fn benchmark_fullest() {
    use crate::pieces::{fullest, released, source_tests};
    let _one = crate::softdevice::one();
    let host = crate::host::host().expect("D3D12");
    let kit = Kit::new(host);
    let base = source_tests::range_at(0x60_0000_0000);
    let records = kit.many.records.as_deref().unwrap();
    // As many meshes as a scene's, a cache line of bytes and one of a record each.
    let meshes: Vec<_> = (0..4096u64).map(|k| mesh_at(base + (k << 14), 100 + k, &[3, 9])).collect();
    let rounds = if std::env::var_os("LARP_BENCH_DEPTH").is_some() { 400 } else { 2 };
    let many = 32.min(crate::meshrecords::batch_now() - 1);
    let mut took = [Vec::new(), Vec::new()];
    let mut next = 0;
    crate::meshrecords::TEST_ONCE.store(1, Relaxed);
    for round in 0..rounds {
        for on in [round % 2 == 0, round % 2 != 0] {
            fullest::FOR_TEST.store(1 + u8::from(on), Relaxed);
            let list = host.new_list().unwrap();
            let mut state = State::default();
            for _ in 0..8 {
                set(&mut state.graphics, 0, Root::Constants(vec![1]));
                let started = std::time::Instant::now();
                for _ in 0..many {
                    // (The bind of a real draw has read the record.)
                    next = (next + 1_021) % meshes.len();
                    let table = meshes[next].1.as_ptr() as u64;
                    std::hint::black_box(crate::descriptor::whole_record(table + 32));
                    bind_table(&mut state, table, true);
                    assert!(state.defer_mesh(&list, &kit.many, records, (&kit.args, 0), None, 12));
                }
                state.flush_mesh(&list);
                took[usize::from(on)].push(started.elapsed().as_nanos() as u64 / many as u64);
            }
            list.close();
            list.release();
        }
    }
    crate::meshrecords::TEST_ONCE.store(2, Relaxed);
    fullest::FOR_TEST.store(0, Relaxed);
    for (bytes, _) in &meshes {
        released(bytes.as_ptr() as usize, bytes.len());
    }
    source_tests::range_at(0);
    let [full, known] = took.map(|mut t| {
        t.sort_unstable();
        (t[t.len() / 10], t[t.len() / 2])
    });
    println!("gathering and its batch, ns an execution (10 %, median): in full {full:?}, up to the fullest group {known:?}, {many} a batch");
}

/// ns an execution to gather, bound twice and once, in turns (`LARP_BENCH_DEPTH=1` for the figures).
#[test]
#[ignore = "the software device: LARP_WARP=1; run alone"]
fn benchmark_gathering() {
    let _one = crate::softdevice::one();
    let host = crate::host::host().expect("D3D12");
    let kit = Kit::new(host);
    let rounds = if std::env::var_os("LARP_BENCH_DEPTH").is_some() { 400 } else { 2 };
    let mut took = [Vec::new(), Vec::new()];
    let many = 32.min(crate::meshrecords::batch_now() - 1);
    for round in 0..rounds {
        for once in [round % 2 == 0, round % 2 != 0] {
            crate::meshrecords::TEST_ONCE.store(u8::from(once), Relaxed);
            let list = host.new_list().unwrap();
            let mut state = State::default();
            for _ in 0..8 {
                let started = std::time::Instant::now();
                for n in 0..many {
                    kit.mesh(&mut state, &list, n as u32, false);
                }
                took[usize::from(once)].push(started.elapsed().as_nanos() as u64 / many as u64);
                state.flush_mesh(&list);
            }
            list.close();
            list.release();
        }
    }
    crate::meshrecords::TEST_ONCE.store(2, Relaxed);
    let [two, one] = took.map(|mut t| {
        t.sort_unstable();
        (t[t.len() / 10], t[t.len() / 2])
    });
    println!("gathering, ns an execution (10 %, median): bound twice {two:?}, once {one:?}, {many} a batch");
}

/// What an execution costs the recording thread, gathering and batch together, with its arguments sent
/// twice and once (`crate::meshrecords::args_once`): `LARP_BENCH_ARGS=1`.
#[test]
#[ignore = "the software device: LARP_WARP=1; run alone"]
fn benchmark_arguments_once() {
    let _one = crate::softdevice::one();
    let host = crate::host::host().expect("D3D12");
    let kit = Kit::new(host);
    let rounds = if std::env::var_os("LARP_BENCH_ARGS").is_some() { 400 } else { 2 };
    let mut took = [Vec::new(), Vec::new()];
    let many = 32.min(crate::meshrecords::batch_now() - 1);
    for round in 0..rounds {
        for quiet in [round % 2 == 0, round % 2 != 0] {
            crate::meshrecords::TEST_ARGS.set(Some(quiet));
            let list = host.new_list().unwrap();
            let mut state = State::default();
            for _ in 0..8 {
                let started = std::time::Instant::now();
                (0..many).for_each(|n| kit.mesh(&mut state, &list, n as u32, true));
                state.flush_mesh(&list);
                took[usize::from(quiet)].push(started.elapsed().as_nanos() as u64 / many as u64);
            }
            list.close();
            list.release();
        }
    }
    crate::meshrecords::TEST_ARGS.set(None);
    let [twice, once] = took.map(|mut t| {
        t.sort_unstable();
        (t[t.len() / 10], t[t.len() / 2])
    });
    println!("an execution, ns (10 %, median): arguments sent twice {twice:?}, once {once:?}, {many} a batch");
}
