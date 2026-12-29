//! The title's own filter of the probes' light on the card, behind our step before it (`inject`), for the benches: translated from the
//! file `LARP_BENCH_TITLE_FILTER` names (it is the title's, so it is not here), with what play binds for it.

use super::super::super::inject::tests::{half, texels};
use super::*;
use larp_shader::RootType;
use larp_shader::emit::{HostShader, ROOT_CBV_SPACE, SLOT_SHIFTS, SLOT_TABLES, USER_GROUP_BASE, USER_VIEW_END};

const ATLAS: u32 = 2048;
const DOWN: u32 = PROBES.div_ceil(256) * 8;
/// The entries of a table's list, and the places of the heap (the last a null view).
const LIST: u32 = 256;
const PLACES: u32 = 40;

/// What a frame leaves to the next.
struct Past {
    light: Vec<u32>,
    far: Vec<u8>,
    backs: Vec<u8>,
    ages: Vec<u8>,
    marks: Vec<u8>,
}
pub(super) struct TitleFilter {
    shader: HostShader,
    root: ID3D12RootSignature,
    program: ID3D12PipelineState,
    step: super::super::super::inject::Inject,
    past: Option<Past>,
    /// The probes' lengths of history behind the last frame, and its time on the card.
    pub(super) age: f32,
}
fn un_e5(w: u32) -> V3 {
    let s = 2f32.powi((w >> 27) as i32 - 24);
    [w & 511, w >> 9 & 511, w >> 18 & 511].map(|v| v as f32 * s)
}
impl TitleFilter {
    /// None where no file is named.
    pub(super) fn new(card: &Card) -> Option<TitleFilter> {
        let file = std::env::var("LARP_BENCH_TITLE_FILTER").ok()?;
        larp_shader::emit::set_host_max_wave(64);
        larp_shader::emit::set_host_amd(true);
        larp_shader::emit::set_view_heap_limit(PLACES - 1);
        larp_shader::emit::set_view_title_limit(PLACES - 1);
        let shader = larp_shader::emit::translate(&std::fs::read(file).expect("the title's program")).expect("it is translated");
        if let Ok(to) = std::env::var("LARP_BENCH_DUMP") {
            std::fs::write(to, &shader.dxil).expect("written");
        }
        let mut params = vec![crate::host::root_param_constants(0, shader.user_data_dwords())];
        for &t in &shader.root_srvs {
            params.push(D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_SRV,
                Anonymous: D3D12_ROOT_PARAMETER_0 { Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: u32::from(t), RegisterSpace: ROOT_CBV_SPACE } },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            });
        }
        assert_eq!((&shader.root_srvs[..], shader.root_cbvs.len(), shader.root_uavs.len()), (&[SLOT_TABLES, SLOT_SHIFTS][..], 0, 0), "it reads by its tables alone");
        let samplers: Vec<_> = shader
            .static_samplers
            .iter()
            .enumerate()
            .map(|(n, s)| D3D12_STATIC_SAMPLER_DESC {
                Filter: D3D12_FILTER(s.filter as i32),
                AddressU: D3D12_TEXTURE_ADDRESS_MODE(s.address[0] as i32),
                AddressV: D3D12_TEXTURE_ADDRESS_MODE(s.address[1] as i32),
                AddressW: D3D12_TEXTURE_ADDRESS_MODE(s.address[2] as i32),
                MaxAnisotropy: s.max_anisotropy,
                ComparisonFunc: D3D12_COMPARISON_FUNC(s.comparison as i32),
                BorderColor: D3D12_STATIC_BORDER_COLOR(s.border as i32),
                MaxLOD: s.max_lod,
                ShaderRegister: n as u32,
                ..Default::default()
            })
            .collect();
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            NumStaticSamplers: samplers.len() as u32,
            pStaticSamplers: samplers.as_ptr(),
            Flags: D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED,
        };
        // SAFETY: the description points at live arrays; the blob's bytes are used before it is dropped.
        let (root, bytes): (ID3D12RootSignature, Vec<u8>) = unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None).expect("a root signature");
            let blob = blob.expect("a blob");
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            (card.device.CreateRootSignature(0, bytes).expect("a root signature"), bytes.to_vec())
        };
        let program = crate::pipeline::ours_compute(&card.device, &root, &bytes, &shader.dxil).expect("the title's program");
        let step = super::super::super::inject::Inject::new(&card.device).expect("our step");
        Some(TitleFilter { shader, root, program, step, past: None, age: 0.0 })
    }

    /// `rays`, as `every_keep` leaves them, `each` a probe, through our step and the title's filter: the light of the probes' 64 parts, in
    /// the scene's units. `seen`: the probes' records; `looks`: the camera. `exposure`: the picture's.
    pub(super) fn frame(&mut self, card: &Card, (seen, looks): (&[u32], &[u32]), rays: u64, each: u32, exposure: f32) -> Vec<V3> {
        // SAFETY: a live buffer.
        let gpu = |b: &ID3D12Resource| unsafe { b.GetGPUVirtualAddress() };
        let all = (ATLAS * DOWN) as usize;
        let records = card.buffer(&bytes32(seen));
        let scale = card.buffer(&bytes32(&[K.to_bits(), (1.0 / K).to_bits(), 1f32.to_bits(), 0]));
        let zeroes = |bytes: u32| card.buffer(&vec![0u8; bytes as usize]);
        let (backs, means) = (zeroes(PROBES * 4), zeroes(PROBES * 4));
        let light = card.texture(ATLAS, DOWN, DXGI_FORMAT_R32_UINT, 4, &vec![0u8; all * 4], true);
        let far = card.texture(ATLAS, DOWN, DXGI_FORMAT_R16_FLOAT, 2, &vec![0u8; all * 2], true);
        let to = super::super::super::inject::Frame {
            probes: u64::from(PROBES),
            each,
            rays,
            records: gpu(&records),
            scale: gpu(&scale),
            exposure: None,
            backs: gpu(&backs),
            means: gpu(&means),
            light: &light,
            far: &far,
        };
        self.step.record(&card.device, &card.list, &to);
        card.run();
        let now = words_of(&texels(card, &light, DXGI_FORMAT_R32_UINT, ATLAS, DOWN, 4));
        let went = texels(card, &far, DXGI_FORMAT_R16_FLOAT, ATLAS, DOWN, 2);
        let first = self.past.is_none();
        let past = self.past.take().unwrap_or_else(|| Past { light: vec![0; all], far: went.clone(), backs: vec![0; PROBES as usize * 4], ages: vec![0; PROBES as usize], marks: vec![0; PROBES as usize * 2] });

        // The title's pictures of light are read as numbers; here they are made of them.
        let picture = |w: &[u32]| card.texture(ATLAS, DOWN, DXGI_FORMAT_R32G32B32A32_FLOAT, 16, &w.iter().flat_map(|w| { let [r, g, b] = un_e5(*w); [r, g, b, 1.0f32] }).flat_map(f32::to_le_bytes).collect::<Vec<_>>(), false);
        let lengths = |b: &[u8]| card.texture(ATLAS, DOWN, DXGI_FORMAT_R16_FLOAT, 2, b, false);
        let (light_now, light_before, far_now, far_before) = (picture(&now), picture(&past.light), lengths(&went), lengths(&past.far));
        let still = card.texture(W, H, DXGI_FORMAT_R16G16_FLOAT, 4, &vec![0u8; (W * H * 4) as usize], false);
        let shown = card.texture(1, 1, DXGI_FORMAT_R32G32B32A32_FLOAT, 16, &[exposure; 4].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>(), false);
        let out = card.texture(ATLAS, DOWN, DXGI_FORMAT_R32_UINT, 4, &vec![0u8; all * 4], true);
        let unused = card.texture(ATLAS, DOWN, DXGI_FORMAT_R32G32B32A32_FLOAT, 16, &vec![0u8; all * 16], true);
        let mut camera = looks.to_vec();
        (camera[19], camera[20]) = ((1.0 / W as f32).to_bits(), (1.0 / H as f32).to_bits());
        let mut globals = vec![0u32; 512];
        (globals[0x704 / 4], globals[0x708 / 4], globals[0x70c / 4]) = (ACROSS, PROBES / ACROSS, TILE);
        (globals[0x714 / 4], globals[0x718 / 4]) = ((1.0 / ATLAS as f32).to_bits(), (1.0 / DOWN as f32).to_bits());
        // Its constants, as the title fills them for a camera at rest (the values of its file).
        let mut c = vec![0u32; 0x230 / 4];
        (c[0x20 / 4], c[0x2c / 4], c[0x1c8 / 4], c[0x1f4 / 4]) = (u32::from(!first), 1, 32, 1);
        for (at, v) in [(0x38, 1.0f32), (0x54, 1.0), (0x70, 0.995), (0x80, 8.0), (0x1d4, 1.0), (0x1e4, 1.0), (0x210, 0.0), (0x214, 1.0), (0x218, 1.0), (0x21c, 1.5)] {
            c[at / 4] = v.to_bits();
        }
        for row in 0..3 {
            c[0x150 / 4 + row * 4..][..3].copy_from_slice(&camera[4 + row * 3..][..3]);
        }
        let marks = card.buffer(&vec![0u8; PROBES as usize * 2]);
        let (backs_out, ages_out) = (zeroes(PROBES * 4), zeroes(PROBES));
        let raw = |w: &[u32]| card.buffer(&bytes32(w));
        let (camera, globals, constants) = (raw(&camera), raw(&globals), raw(&c));
        let (backs_before, ages_before, marks_before) = (card.buffer(&past.backs), card.buffer(&past.ages), card.buffer(&past.marks));

        // SAFETY: a heap of ours; live resources; an open list, waited for before anything goes.
        unsafe {
            let heap: ID3D12DescriptorHeap = card.device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, NumDescriptors: PLACES, Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, NodeMask: 0 }).expect("a heap");
            let (start, size) = (heap.GetCPUDescriptorHandleForHeapStart().ptr, card.device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize);
            let place = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start + k as usize * size };
            let mut lists = vec![PLACES - 1; (LIST * 2) as usize];
            let mut next = 0u32;
            let mut put = |table: u32, entry: u32, make: &dyn Fn(D3D12_CPU_DESCRIPTOR_HANDLE)| {
                make(place(next));
                lists[(table * LIST + entry) as usize] = next;
                next += 1;
            };
            let read = |r: &ID3D12Resource, format: DXGI_FORMAT, each: u32| {
                let bytes = r.GetDesc().Width as u32;
                let raw = format == DXGI_FORMAT_R32_TYPELESS;
                let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: format,
                    ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_SRV { FirstElement: 0, NumElements: bytes / each, StructureByteStride: 0, Flags: if raw { D3D12_BUFFER_SRV_FLAG_RAW } else { D3D12_BUFFER_SRV_FLAG_NONE } },
                    },
                };
                (r.clone(), desc)
            };
            card.device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&srv(DXGI_FORMAT_R32_FLOAT, 0)), place(PLACES - 1));
            let raw = DXGI_FORMAT_R32_TYPELESS;
            for (table, entry, (r, desc)) in [
                (0, 23, read(&scale, raw, 4)),
                (0, 28, read(&globals, raw, 4)),
                (0, 35, read(&records, raw, 4)),
                (0, 38, read(&scale, raw, 4)),
                (1, 0, read(&backs_before, DXGI_FORMAT_R32_UINT, 4)),
                (1, 1, read(&ages_before, DXGI_FORMAT_R8_UINT, 1)),
                (1, 2, read(&marks_before, DXGI_FORMAT_R8G8_UINT, 2)),
                (1, 3, read(&camera, raw, 4)),
                (1, 4, read(&records, raw, 4)),
                (1, 5, read(&backs, DXGI_FORMAT_R32_UINT, 4)),
                (1, 16, read(&constants, raw, 4)),
            ] {
                put(table, entry, &|at| card.device.CreateShaderResourceView(&r, Some(&desc), at));
            }
            for (table, entry, r, format) in [
                (0, 65, &still, DXGI_FORMAT_R16G16_FLOAT),
                (0, 80, &shown, DXGI_FORMAT_R32G32B32A32_FLOAT),
                (1, 6, &far_now, DXGI_FORMAT_R16_FLOAT),
                (1, 7, &light_before, DXGI_FORMAT_R32G32B32A32_FLOAT),
                (1, 8, &light_now, DXGI_FORMAT_R32G32B32A32_FLOAT),
                (1, 9, &far_before, DXGI_FORMAT_R16_FLOAT),
            ] {
                put(table, entry, &|at| card.device.CreateShaderResourceView(r, Some(&srv(format, 0)), at));
            }
            for (entry, r, format, each) in [(10, &marks, DXGI_FORMAT_R8G8_UINT, 2u32), (11, &backs_out, DXGI_FORMAT_R32_UINT, 4), (12, &ages_out, DXGI_FORMAT_R8_UINT, 1)] {
                let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: format,
                    ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                    Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Buffer: D3D12_BUFFER_UAV { NumElements: PROBES * 4 / each.max(4) * (4 / each), ..Default::default() } },
                };
                let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC { Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Buffer: D3D12_BUFFER_UAV { NumElements: PROBES, ..Default::default() } }, ..desc };
                put(1, entry, &|at| card.device.CreateUnorderedAccessView(r, None::<&ID3D12Resource>, Some(&desc), at));
            }
            put(1, 13, &|at| card.device.CreateUnorderedAccessView(&unused, None::<&ID3D12Resource>, Some(&uav(DXGI_FORMAT_R32G32B32A32_FLOAT)), at));
            put(1, 14, &|at| card.device.CreateUnorderedAccessView(&out, None::<&ID3D12Resource>, Some(&uav(DXGI_FORMAT_R32_UINT)), at));
            // (Both before anything is bound: making a buffer runs the list. Every view here begins where the title's would.)
            let (lists, shifts) = (card.buffer(&bytes32(&lists)), card.buffer(&[0u8; 4096]));
            let user: Vec<u32> = {
                let mut user = vec![0u32; self.shader.user_data_dwords() as usize];
                for u in &self.shader.user_data {
                    user[u.index as usize] = match u.root {
                        // (The byte its list starts at, eight times.)
                        RootType::Table => u32::from(u.slot) * LIST * 4 * 8,
                        RootType::Other(USER_VIEW_END) => PLACES,
                        // (The number of the first group: all go at once.)
                        RootType::Other(USER_GROUP_BASE) => 0,
                        other => panic!("a word of {other:?}"),
                    };
                }
                user
            };
            card.list.SetDescriptorHeaps(&[Some(heap.clone())]);
            card.list.SetComputeRootSignature(&self.root);
            card.list.SetPipelineState(&self.program);
            card.list.SetComputeRoot32BitConstants(0, user.len() as u32, user.as_ptr().cast(), 0);
            card.list.SetComputeRootShaderResourceView(1, gpu(&lists));
            card.list.SetComputeRootShaderResourceView(2, gpu(&shifts));
            card.list.Dispatch(PROBES, 1, 1);
            card.run();
        }
        let filtered = words_of(&texels(card, &out, DXGI_FORMAT_R32_UINT, ATLAS, DOWN, 4));
        let ages = card.read(&ages_out, 0, u64::from(PROBES));
        self.age = ages.iter().map(|&a| f32::from(a)).sum::<f32>() / PROBES as f32;
        self.past = Some(Past { light: filtered.clone(), far: went, backs: card.read(&backs_out, 0, u64::from(PROBES) * 4), ages, marks: card.read(&marks, 0, u64::from(PROBES) * 2) });
        let at = |p: u32, i: u32| ((p >> 8) * 8 + i / 8) * ATLAS + (p & 255) * 8 + i % 8;
        (0..PROBES * 64).map(|i| un_e5(filtered[at(i / 64, i % 64) as usize]).map(|v| v * K)).collect()
    }
}
fn words_of(b: &[u8]) -> Vec<u32> {
    b.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
}
#[test]
fn a_half_is_read_back() {
    assert_eq!([0x3c00u16, 0x4000, 0x3800].map(|h| half(&h.to_le_bytes())), [1.0, 2.0, 0.5]);
}

/// The filter alone, on rays that all bring the same light: it leaves that light, frame after frame, and the debug layer has nothing to say.
#[test]
#[ignore = "sets the debug layer for the process, by its whole name, alone, on the card (the software device's compiler falls over the program): LARP_D3D12_DEBUG=1 and LARP_BENCH_TITLE_FILTER; LARP_BENCH_CHECKED=1 for the layer's checks on the card"]
fn the_titles_filter_leaves_an_even_light() {
    assert!(std::env::var_os("LARP_D3D12_DEBUG").is_some(), "LARP_D3D12_DEBUG=1 is not set");
    crate::softdevice::layer();
    if std::env::var_os("LARP_BENCH_CHECKED").is_some() {
        let mut debug: Option<ID3D12Debug1> = None;
        // SAFETY: before the process's first device.
        unsafe {
            D3D12GetDebugInterface(&mut debug).expect("the debug layer");
            debug.expect("the debug layer").SetEnableGPUBasedValidation(true);
        }
    }
    let card = Card::debugged();
    let mut filter = TitleFilter::new(&card).expect("LARP_BENCH_TITLE_FILTER names a file");
    let words = crate::softdevice::said(&card.device);
    assert!(words.is_empty(), "making it: {words:#?}");
    // (Half of white in the title's packing, 3 m away, in the middle of each ray's block.)
    let light = 256u32 | 256 << 9 | 256 << 18 | 15 << 27;
    let want = un_e5(light)[0] * K;
    let ray = |k: u32| if k < 16 { [light, 0x4200 | 128 << 16 | 128 << 24] } else { [0, 0] };
    let rays = card.buffer(&bytes32(&(0..PROBES * 64).flat_map(|i| ray(i % 64)).collect::<Vec<_>>()));
    let records: Vec<u32> = (0..PROBES).flat_map(|p| [(p % ACROSS * TILE + TILE / 2) | (p / ACROSS * TILE + TILE / 2).min(H - 1) << 13 | 0x8000_0000, 5f32.to_bits(), 0x00ff_8080]).collect();
    let mut looks = vec![0u32; 72];
    looks[2] = NEAR.to_bits();
    for (i, v) in [1.0f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0].iter().enumerate() {
        looks[4 + i] = v.to_bits();
    }
    (looks[17], looks[18]) = ((W as f32).to_bits(), (H as f32).to_bits());
    for frame in 0..3 {
        // SAFETY: a live buffer.
        let at = unsafe { rays.GetGPUVirtualAddress() };
        let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| filter.frame(&card, (&records, &looks), at, 16, 1.0)));
        // Two things it says are known: that the bench asks a texture for a buffer's address (745), and that a view of whole numbers is read as
        // floats (1483), which every translated program does, for the bits.
        let mut words = crate::softdevice::said(&card.device);
        words.retain(|w| !w.contains("GetGPUVirtualAddress returns NULL for non-buffer") && !w.contains("resource format channel class differs"));
        let got = got.expect("the frame ends");
        let (low, high) = got.iter().fold((f32::MAX, 0f32), |(l, h), v| (l.min(v[0]), h.max(v[0])));
        println!("  frame {frame}: {low:.4} to {high:.4}, want {want:.4}; history {:.1} frames", filter.age);
        assert!(words.is_empty() && low > want * 0.98 && high < want * 1.02);
    }
}
