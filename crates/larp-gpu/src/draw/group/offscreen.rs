//! Exercise the actual graphics replay on a 33-pixel render target. Each
//! indirect UAV points at a different pixel index. A regular draw follows.
use super::super::{Arg, Binds, DeferredMesh, Had, replay};
use crate::{host, hostmem::Pool};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::s;

#[test]
#[ignore = "requires D3D12, no title"]
fn clamp_reuse_preserves_dispatch_and_draw_arguments() {
    use crate::{barriers, indirect, meshrecords};
    let host = host::host().expect("D3D12");
    const N: usize = 32;
    let size = N as u64 * indirect::BATCH_RECORD_BYTES;
    let (src, mapped) = host.upload_buffer(Pool::Bind, (N * 16) as u64).unwrap();
    let ring = host.uav_buffer(Pool::Bind, 65536).unwrap();
    // SAFETY: four words per record. All buffers stay alive through the
    // synchronous execute. Only read the copied words after it returned.
    unsafe {
        let gpu = ring.GetGPUVirtualAddress();
        for i in 0..N {
            mapped
                .cast::<[u32; 4]>()
                .add(i)
                .write([1 + i as u32 % 7, 1, 1, u32::from(i % 4 != 0)]);
        }
        let run = |reuse| {
            let read = host.read_back_buffer(Pool::Bind, size).unwrap();
            let list = host.new_list().unwrap();
            let batch = indirect::mesh_records_batch_start(&list, reuse).unwrap();
            meshrecords::compute_to_compute(&list);
            let mut outputs = Vec::new();
            for i in 0..N {
                let at = i as u64 * 16;
                let record = |offset| {
                    indirect::mesh_records_batch_args(
                        &batch,
                        (&src, offset),
                        (i % 2 == 0).then_some((&src, at + 12)),
                        16,
                        (5, 3 + i as u32, 64),
                        (gpu, 65536),
                    )
                };
                if i == 7 {
                    assert!(record(at + 1).is_none());
                }
                outputs.push(record(at).unwrap());
            }
            barriers::wait(&list, barriers::Wait::CopyBefore);
            for (i, (out, at)) in outputs.iter().enumerate() {
                list.list
                    .CopyBufferRegion(&read, i as u64 * 48, out, *at, 48);
            }
            list.close();
            host.execute(&[&list]);
            let mut ptr = std::ptr::null_mut();
            read.Map(0, None, Some(&mut ptr)).unwrap();
            let mut records = std::slice::from_raw_parts(ptr.cast::<[u32; 12]>(), N).to_vec();
            read.Unmap(0, None);
            list.release();
            // Parallel clamps allocate disjoint ranges in arbitrary order.
            // Verify both addresses, then compare every other word exactly.
            let mut ranges = Vec::new();
            for (i, words) in records.iter_mut().enumerate() {
                let groups = if i % 4 == 0 {
                    0
                } else {
                    (1 + i as u32 % 7).min(5)
                };
                assert_eq!(words[2], groups);
                assert_eq!(words[7], 3 + i as u32);
                assert_eq!(words[8], groups);
                assert_eq!(words[..2], words[5..7]);
                let addr = u64::from(words[0]) | u64::from(words[1]) << 32;
                let offset = addr.checked_sub(gpu).unwrap();
                if groups != 0 {
                    assert_eq!(offset % 256, 0);
                    ranges.push((
                        offset,
                        offset + (64 * u64::from(groups)).next_multiple_of(256),
                    ));
                } else {
                    assert_eq!(offset, 0);
                }
                words[..2].fill(0);
                words[5..7].fill(0);
            }
            ranges.sort_unstable();
            assert_eq!(ranges[0].0, 0);
            assert!(ranges.windows(2).all(|p| p[0].1 == p[1].0));
            assert!(ranges.last().unwrap().1 <= 65536);
            records
        };
        assert_eq!(run(false), run(true));
    }
}

const SHADER: &str = r#"
RWByteAddressBuffer record : register(u0);
cbuffer Extra : register(b0) { uint bias; }
float4 vs(uint v : SV_VertexID) : SV_Position {
    return float4(v == 2 ? 3 : -1, v == 1 ? 3 : -1, 0, 1);
}
uint ps(float4 pos : SV_Position) : SV_Target {
    uint index = record.Load(0);
    if ((uint)pos.x != index) discard;
    return index + 1 + bias;
}
"#;

#[test]
#[ignore = "requires D3D12, no title"]
fn individual_and_grouped_draws_write_identical_pixels() {
    let host = host::host().expect("D3D12");
    let dev = &host.device;
    let root = host::root_signature_from_params(
        dev,
        &[
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_UAV,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Descriptor: D3D12_ROOT_DESCRIPTOR::default(),
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Constants: D3D12_ROOT_CONSTANTS {
                        Num32BitValues: 1,
                        ..Default::default()
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
        ],
    )
    .unwrap();
    let vs = host::compile(SHADER, s!("vs"), s!("vs_5_1")).unwrap();
    let ps = host::compile(SHADER, s!("ps"), s!("ps_5_1")).unwrap();
    let code = |b: &[u8]| D3D12_SHADER_BYTECODE {
        pShaderBytecode: b.as_ptr().cast(),
        BytecodeLength: b.len(),
    };
    let format = DXGI_FORMAT_R32_UINT;
    let mut formats = [DXGI_FORMAT_UNKNOWN; 8];
    formats[0] = format;
    let mut blend = D3D12_BLEND_DESC::default();
    blend.RenderTarget[0].RenderTargetWriteMask = D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8;
    let samples = DXGI_SAMPLE_DESC {
        Count: 1,
        Quality: 0,
    };
    // SAFETY: live root, shaders and descriptors. Each upload is bounded by
    // its mapped buffer. All command resources live until execute has waited.
    unsafe {
        let pso: ID3D12PipelineState = dev
            .CreateGraphicsPipelineState(&D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                VS: code(&vs),
                PS: code(&ps),
                BlendState: blend,
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                RTVFormats: formats,
                SampleDesc: samples,
                ..Default::default()
            })
            .unwrap();
        let (source, src) = host.upload_buffer(Pool::Bind, 33 * 256).unwrap();
        let records = host.uav_buffer(Pool::Bind, 33 * 256).unwrap();
        let gpu = records.GetGPUVirtualAddress();
        let (args, mapped) = host.upload_buffer(Pool::Bind, 2048).unwrap();
        let mut items = Vec::new();
        let mut slots = Vec::new();
        for i in 0..33usize {
            src.add(i * 256).cast::<u32>().write(i as u32);
            let at = i * 48;
            let address = gpu + i as u64 * 256;
            let words = [address as u32, (address >> 32) as u32, 3, 1, 0, 0];
            std::ptr::copy_nonoverlapping(words.as_ptr(), mapped.add(at + 20).cast::<u32>(), 6);
            items.push(DeferredMesh {
                cs: (pso.clone(), root.clone()),
                draw: Some((pso.clone(), root.clone())),
                first: Default::default(),
                compute_args: vec![],
                graphics_args: vec![],
                records_cs: 0,
                records_vs: Some(0),
                base: None,
                src: (args.clone(), 0),
                count: None,
                stride: 48,
                per_part: 1,
                corners: 3,
                rb: 256,
                note: None,
            });
            slots.push(Some((args.clone(), at as u64)));
        }
        crate::draw::cpu::Batch::check_pool(&mut items);
        use crate::draw::cpu::Pipeline;
        use windows::core::Interface;
        let render =
            |items: &[DeferredMesh], group: bool, enabled: bool, runs: usize, mode: Pipeline| {
                let n = items.len();
                let mut target: Option<ID3D12Resource> = None;
                dev.CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_DEFAULT,
                        ..Default::default()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                        Width: 33,
                        Height: 1,
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        Format: format,
                        SampleDesc: samples,
                        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                        ..Default::default()
                    },
                    D3D12_RESOURCE_STATE_RENDER_TARGET,
                    None,
                    &mut target,
                )
                .unwrap();
                let target = target.unwrap();
                let read = host.read_back_buffer(Pool::Bind, 256).unwrap();
                let list = host.new_list().unwrap();
                let l = &list.list;
                l.CopyBufferRegion(&records, 0, &source, 0, 33 * 256);
                l.ResourceBarrier(&[host::transition(
                    &records,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                )]);
                let rtv = host.rtv(0, Some(&target), None);
                l.ClearRenderTargetView(rtv, &[0.; 4], None);
                l.OMSetRenderTargets(1, Some(&rtv), false, None);
                l.RSSetViewports(&[D3D12_VIEWPORT {
                    Width: 33.,
                    Height: 1.,
                    MaxDepth: 1.,
                    ..Default::default()
                }]);
                l.RSSetScissorRects(&[RECT {
                    left: 0,
                    top: 0,
                    right: 33,
                    bottom: 1,
                }]);
                let mut current = 0;
                for item in items {
                    let (pipeline, signature) = item.draw.as_ref().unwrap();
                    l.SetGraphicsRootSignature(signature);
                    mode.install(&mut current, pipeline.as_raw() as usize, || {
                        l.SetPipelineState(pipeline)
                    });
                }
                let mut binds = Binds {
                    enabled,
                    ..Default::default()
                };
                let saved = replay(&list, items, &slots[..n], true, false, group, &mut binds);
                assert_eq!(saved, if group { n - runs } else { 0 });
                assert_eq!(binds.args, if enabled && !group { n - runs } else { 0 });
                assert_eq!(
                    binds.pipelines,
                    if enabled {
                        (n - saved).saturating_sub(1)
                    } else {
                        0
                    }
                );
                if n == 0 {
                    l.SetGraphicsRootSignature(&root);
                    l.SetPipelineState(&pso);
                    l.SetGraphicsRoot32BitConstant(1, 0, 0);
                }
                // Leave pipeline, topology and root signature as replay left them.
                l.SetGraphicsRootUnorderedAccessView(0, gpu + 32 * 256);
                l.DrawInstanced(3, 1, 0, 0);
                l.ResourceBarrier(&[host::transition(
                    &target,
                    D3D12_RESOURCE_STATE_RENDER_TARGET,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                )]);
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&target),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        SubresourceIndex: 0,
                    },
                };
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&read),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: 0,
                            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                                Format: format,
                                Width: 33,
                                Height: 1,
                                Depth: 1,
                                RowPitch: 256,
                            },
                        },
                    },
                };
                l.CopyTextureRegion(&to, 0, 0, 0, &from, None);
                list.close();
                host.execute(&[&list]);
                let mut ptr = std::ptr::null_mut();
                read.Map(0, None, Some(&mut ptr)).unwrap();
                let pixels = std::slice::from_raw_parts(ptr.cast::<u32>(), 33).to_vec();
                read.Unmap(0, None);
                list.release();
                pixels
            };
        for width in [32usize, 4] {
            let bias = |i: usize| 10 + (i / width) as u32;
            for (i, item) in items.iter_mut().enumerate() {
                item.graphics_args = vec![
                    Had::default(),
                    Had {
                        kind: Arg::Constants as u8,
                        value: 0,
                        words: vec![bias(i)],
                    },
                ];
            }
            for n in [0usize, 1, 2, 32] {
                let runs = n.div_ceil(width);
                let expected: Vec<_> = (0..33)
                    .map(|i| match i {
                        32 => 33 + if n > 0 { bias(n - 1) } else { 0 },
                        i if i < n => i as u32 + 1 + bias(i),
                        _ => 0,
                    })
                    .collect();
                for (group, enabled) in [(false, false), (false, true), (true, false), (true, true)]
                {
                    for mode in [Pipeline::Immediate, Pipeline::Replay] {
                        assert_eq!(
                            render(&items[..n], group, enabled, runs, mode),
                            expected,
                            "width={width} n={n} group={group} enabled={enabled} mode={mode:?}"
                        );
                    }
                }
            }
        }
    }
}
