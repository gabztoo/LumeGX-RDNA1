//! The group's meetings that seven programs get by hash (`by_hash::FAR_TREES`, `by_hash::WATER_SUMS`):
//! that the group may wait there, on the title's own programs, and what they mend, on a card and on
//! the software device. And the same of a tile's flags in the replacement of CS_TraceShadowRays_Full.

use super::by_hash::TEST_MEETS;
use super::lower::{TEST_HOST_WAVE32, TEST_MET};
use super::{HostShader, translate};

const TREES: [u64; 6] = [
    0x1c4b_3c05_47e3_e6fa,
    0x651c_3e09_4924_61e5,
    0x038b_dace_6570_bb21,
    0x508b_d37c_5156_bbe2,
    0xa808_75c4_2562_d595,
    0x6798_8243_e32a_d516,
];
const SUMS: u64 = 0x6d3b_a582_b26a_ca9e;

/// The title's program `hash` from `LARP_SHADER_CORPUS` (a private folder of containers), if there.
fn container(hash: u64) -> Option<Vec<u8>> {
    let dir = std::path::PathBuf::from(std::env::var_os("LARP_SHADER_CORPUS")?);
    Some(std::fs::read(dir.join(format!("{hash:016x}.bin"))).expect("the program is in the folder"))
}

/// Its translation with the meetings or without, for a host whose widest waves are 32 lanes or
/// 64, and where the group was made to meet.
fn made(bytes: &[u8], meets: bool, widest_32: bool) -> (HostShader, Vec<(usize, bool)>) {
    let was = (TEST_MEETS.replace(Some(meets)), TEST_HOST_WAVE32.replace(Some(widest_32)));
    TEST_MET.take();
    let shader = translate(bytes).expect("translates");
    TEST_MEETS.set(was.0);
    TEST_HOST_WAVE32.set(was.1);
    (shader, TEST_MET.take())
}

/// Every place is one the whole group is shown to pass once, so it waits there; a host with waves of
/// 64 gets the far scenery's programs as they were.
#[test]
fn the_group_waits_only_where_every_thread_comes_by() {
    for hash in TREES {
        let Some(bytes) = container(hash) else { return eprintln!("LARP_SHADER_CORPUS names no folder: skipped") };
        let (with, met) = made(&bytes, true, true);
        let (without, none) = made(&bytes, false, true);
        assert!(matches!(met[..], [(_, true)]), "{hash:016x}: {met:x?}");
        assert!(none.is_empty() && with.dxil != without.dxil);
        assert_eq!(with.lds_meetings, without.lds_meetings, "the meetings that were there stay");
        let (wide, met) = made(&bytes, true, false);
        assert!(met.is_empty() && wide.dxil == made(&bytes, false, false).0.dxil, "{hash:016x}: waves of 64");
    }
    let bytes = container(SUMS).unwrap();
    for widest_32 in [true, false] {
        let (_, met) = made(&bytes, true, widest_32);
        assert_eq!(met, [0x78, 0xD0, 0x128, 0x180, 0x1D8].map(|at| (at, true)));
        assert!(made(&bytes, false, widest_32).1.is_empty());
    }
}

#[cfg(windows)]
mod gpu {
    use super::*;
    use crate::emit::buffer_tests::gpu::{buffer, build_cs_full, device, transition, waves};
    use crate::emit::by_hash::{Lowering, TEST_LOWERING};
    use crate::emit::host::{GPU_TEST_LOCK, Host};
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::core::Interface;

    const S_WAITCNT_VSCNT: u32 = 0xBBFD_0000;
    const NONE: u32 = 0x80; // the constant 0

    fn vop1(op: u32, vdst: u32, src0: u32) -> u32 {
        0x7E00_0000 | vdst << 17 | op << 9 | src0
    }
    fn v_mov(vdst: u32, src0: u32) -> u32 {
        vop1(1, vdst, src0)
    }
    /// `v_cmp_*_u32 vcc, src0, v1` and its `v_cmpx` (exec for vcc).
    fn vopc(op: u32, src0: u32, vsrc1: u32) -> u32 {
        0x7C00_0000 | op << 17 | vsrc1 << 9 | src0
    }
    const EQ: u32 = 0xC2;
    const LT: u32 = 0xC1;
    const NE: u32 = 0xC5;
    const CMPX_GT: u32 = 0xD4;
    fn vop2(op: u32, vdst: u32, src0: u32, vsrc1: u32) -> u32 {
        op << 25 | vdst << 17 | vsrc1 << 9 | src0
    }
    fn v(n: u32) -> u32 {
        256 + n
    }
    /// On the buffer in `s[8:11]`, at byte `at` and, with one, a register's.
    fn mubuf(op: u32, vdata: u32, vaddr: Option<u32>, at: u32) -> [u32; 2] {
        [0xE000_0000 | op << 18 | u32::from(vaddr.is_some()) << 12 | at, NONE << 24 | 2 << 16 | vdata << 8 | vaddr.unwrap_or(0)]
    }
    const LOAD: u32 = 0x0C;
    const STORE: u32 = 0x1C;
    const ATOMIC_ADD: u32 = 0x32;
    const SAVE_AND_VCC: u32 = 0xBE82_246A; // s_and_saveexec_b64 s[2:3], vcc
    const RESTORE: u32 = 0xBEFE_0402; // s_mov_b64 exec, s[2:3]

    /// What the far scenery's programs do at the end of a batch, small: 64 threads. Thread 0 hands
    /// a word to all through group memory, and all go on by it. Every thread reads the count at byte
    /// 4 (the upper half later, held up by `turns` additions to byte 12) and stores it at 0x100 + 4 n;
    /// behind the first-lane read thread 0 puts 1 in its place. The body, and the byte offsets of an
    /// instruction in the wait's loop, of the first-lane read, and of one that thread 0 alone runs.
    fn closing(turns: u32, writes_again: bool) -> (Vec<u32>, [u32; 3]) {
        let mut b = vec![v_mov(1, NONE), vopc(EQ, NONE, 0), SAVE_AND_VCC, 0xBF88_0003, v_mov(2, NONE + 1)];
        b.extend([0xD834_0000, 2 << 8 | 1]); // ds_write_b32 v1, v2
        b.push(RESTORE);
        b.extend([S_WAITCNT_VSCNT, 0xD8D8_0000, 1 << 24 | 1]); // ds_read_b32 v1, v1
        b.push(vopc(NE, NONE + 1, 1));
        let skip = b.len();
        b.push(0); // s_cbranch_vccnz past all
        b.extend([v_mov(5, NONE), v_mov(6, 255), turns, v_mov(4, NONE + 1), vopc(LT, NONE + 31, 0)]);
        b.push(vop2(0x01, 7, NONE, 6)); // v_cndmask_b32 v7, 0, v6, vcc
        b.push(0xBE82_047E); // s_mov_b64 s[2:3], exec
        let turn = b.len();
        b.push(vop2(0x25, 5, NONE + 1, 5)); // v_add_nc_u32 v5, 1, v5
        b.extend(mubuf(ATOMIC_ADD, 4, None, 12));
        b.push(vopc(CMPX_GT, v(7), 5));
        b.push(0xBF89_0000 | (turn as i32 - b.len() as i32 - 1) as u32 & 0xFFFF); // s_cbranch_execnz
        b.push(RESTORE);
        b.extend(mubuf(LOAD, 4, None, 4));
        b.push(vop2(0x1A, 3, NONE + 2, 0)); // v_lshlrev_b32 v3, 2, v0
        b.extend(mubuf(STORE, 4, Some(3), 0x100));
        let first = b.len();
        b.push(vop1(2, 12, v(1))); // v_readfirstlane_b32 s12, v1
        b.extend([vopc(EQ, NONE, 0), SAVE_AND_VCC, 0xBF88_0003]);
        let alone = b.len();
        b.push(v_mov(2, 12));
        b.extend(mubuf(STORE, 2, None, 4));
        b.push(RESTORE);
        if writes_again {
            b.extend([v_mov(1, NONE), 0xD834_0000, 1 << 8 | 1]);
        }
        b[skip] = 0xBF87_0000 | (b.len() - skip - 1) as u32;
        // (seven words stand ahead of a body)
        (b, [turn, first, alone].map(|at| 4 * (7 + at as u32)))
    }

    /// Two host waves of 32 for the group, which meets before the instructions at `meets_before`.
    fn build(body: &[u32], meets_before: &'static [u32]) -> (HostShader, Vec<(usize, bool)>) {
        let l = Lowering { meets_before, meetings_order_views: !meets_before.is_empty(), ..Lowering::default() };
        let was = TEST_HOST_WAVE32.replace(Some(true));
        TEST_LOWERING.set(Some(l));
        TEST_MET.take();
        let shader = build_cs_full(body, false, [64, 1, 1], true, true, None, 1, |_| {});
        TEST_LOWERING.set(None);
        TEST_HOST_WAVE32.set(was);
        (shader, TEST_MET.take())
    }

    fn leaked(at: u32) -> &'static [u32] {
        Vec::leak(vec![at])
    }

    /// The group does not wait where threads may part or come by again, nor where the word all go
    /// on by may be written once more; there the views are fenced alone.
    #[test]
    fn nobody_waits_where_threads_may_part() {
        let (body, [turn, first, alone]) = closing(4, false);
        for (at, waits) in [(turn, false), (first, true), (alone, false)] {
            assert_eq!(build(&body, leaked(at)).1, [(at as usize, waits)]);
        }
        let (body, [_, first, _]) = closing(4, true);
        assert_eq!(build(&body, leaked(first)).1, [(first as usize, false)]);
    }

    /// What a view of slot 0 is made of.
    enum Slot<'a> {
        /// A raw buffer with these words.
        Words(&'a [u32]),
        /// A texture of `DXGI_FORMAT_R32_UINT`, as wide as this, with these texels.
        Texels(u32, &'a [u32]),
    }

    /// Dispatches `shader` once in `groups` groups with a view of `slot` in the heap's every slot; what it
    /// holds then. Root views the translation declares read zeros, so that every table begins at slot 0.
    fn run(host: &Host, shader: &HostShader, slot: &Slot, groups: u32) -> Result<Vec<u32>, String> {
        let made = host.compute_pipeline(shader)?;
        // (as `Host::root_signature_for` declares them: by slot, then kind)
        let mut views: Vec<(u8, u8)> = shader.root_cbvs.iter().map(|&r| (r, 0)).collect();
        views.extend(shader.root_srvs.iter().map(|&r| (r, 1)));
        views.extend(shader.root_uavs.iter().map(|&r| (r, 2)));
        views.sort_unstable();
        views.dedup();
        dispatch(host, made, &views, shader.user_data_dwords().max(1), slot, groups)
    }

    /// The kind of a root table over the heap.
    const TABLE: u8 = 3;

    /// [`run`] of a pipeline with `user` root constants first and then `views` (slot, kind).
    fn dispatch(
        host: &Host,
        (root, pso): (ID3D12RootSignature, ID3D12PipelineState),
        views: &[(u8, u8)],
        user: u32,
        slot: &Slot,
        groups: u32,
    ) -> Result<Vec<u32>, String> {
        let err = |e: windows::core::Error| e.to_string();
        let device = &host.device;
        let (Slot::Words(words) | Slot::Texels(_, words)) = slot;
        let row = match slot {
            Slot::Words(_) => 0,
            Slot::Texels(w, _) => 4 * w,
        };
        let pitch = row.next_multiple_of(256);
        let bytes = if row == 0 { 4 * words.len() as u64 } else { u64::from(pitch) * words.len() as u64 / u64::from(row / 4) };
        let place = |i: usize| if row == 0 { i } else { i / (row as usize / 4) * (pitch as usize / 4) + i % (row as usize / 4) };
        const UAV: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        // SAFETY: D3D12 calls on live objects with valid descriptions; what the list names outlives its execution,
        // waited for below. The mapped buffers are read and written within their sizes.
        unsafe {
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).map_err(err)?;
            let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).map_err(err)?;
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).map_err(err)?;
            let up = buffer(device, bytes, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
            let back = buffer(device, bytes, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
            let mut p = std::ptr::null_mut();
            up.Map(0, None, Some(&mut p)).map_err(err)?;
            for (i, w) in words.iter().enumerate() {
                p.cast::<u32>().add(place(i)).write(*w);
            }
            up.Unmap(0, None);
            let heap: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 16,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .map_err(err)?;
            let mut target: Option<ID3D12Resource> = None;
            let view = match slot {
                Slot::Words(w) => {
                    target = Some(buffer(device, bytes, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON));
                    let mut view = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                        Format: DXGI_FORMAT_R32_TYPELESS,
                        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                        ..Default::default()
                    };
                    view.Anonymous.Buffer.NumElements = w.len() as u32;
                    view.Anonymous.Buffer.Flags = D3D12_BUFFER_UAV_FLAG_RAW;
                    view
                }
                Slot::Texels(width, w) => {
                    let desc = D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                        Width: u64::from(*width),
                        Height: w.len() as u32 / width,
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        Format: DXGI_FORMAT_R32_UINT,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                        ..Default::default()
                    };
                    let on = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
                    device
                        .CreateCommittedResource(&on, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut target)
                        .map_err(err)?;
                    D3D12_UNORDERED_ACCESS_VIEW_DESC {
                        Format: DXGI_FORMAT_R32_UINT,
                        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                        ..Default::default()
                    }
                }
            };
            let target = target.ok_or("no target")?;
            let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            for k in 0..16 {
                let at = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: heap.GetCPUDescriptorHandleForHeapStart().ptr + k * step };
                device.CreateUnorderedAccessView(&target, None, Some(&view), at);
            }
            let copy = |list: &ID3D12GraphicsCommandList, buffer: &ID3D12Resource, up: bool| {
                if row == 0 {
                    let (to, from) = if up { (&target, buffer) } else { (buffer, &target) };
                    return list.CopyBufferRegion(to, 0, from, 0, bytes);
                }
                let mut foot = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::ManuallyDrop::new(Some(buffer.clone())),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    ..Default::default()
                };
                foot.Anonymous.PlacedFootprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: DXGI_FORMAT_R32_UINT,
                        Width: row / 4,
                        Height: words.len() as u32 / (row / 4),
                        Depth: 1,
                        RowPitch: pitch,
                    },
                };
                let mut whole = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::ManuallyDrop::new(Some(target.clone())),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    ..Default::default()
                };
                let (to, from) = if up { (&whole, &foot) } else { (&foot, &whole) };
                list.CopyTextureRegion(to, 0, 0, 0, from, None);
                std::mem::ManuallyDrop::drop(&mut foot.pResource);
                std::mem::ManuallyDrop::drop(&mut whole.pResource);
            };
            list.ResourceBarrier(&[transition(&target, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST)]);
            copy(&list, &up, true);
            list.ResourceBarrier(&[transition(&target, D3D12_RESOURCE_STATE_COPY_DEST, UAV)]);
            list.SetDescriptorHeaps(&[Some(heap.clone())]);
            list.SetComputeRootSignature(&root);
            list.SetPipelineState(&pso);
            let zeros = buffer(device, 1 << 16, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON);
            let mut scratch = Vec::new();
            for (k, &(_, kind)) in views.iter().enumerate() {
                match kind {
                    0 => list.SetComputeRootConstantBufferView(1 + k as u32, zeros.GetGPUVirtualAddress()),
                    1 => list.SetComputeRootShaderResourceView(1 + k as u32, zeros.GetGPUVirtualAddress()),
                    TABLE => list.SetComputeRootDescriptorTable(1 + k as u32, heap.GetGPUDescriptorHandleForHeapStart()),
                    _ => {
                        let b = buffer(device, 1 << 16, D3D12_HEAP_TYPE_DEFAULT, UAV);
                        list.SetComputeRootUnorderedAccessView(1 + k as u32, b.GetGPUVirtualAddress());
                        scratch.push(b);
                    }
                }
            }
            // (tables at slot 0, and the dispatch's first group: none)
            let user = vec![0u32; user as usize];
            list.SetComputeRoot32BitConstants(0, user.len() as u32, user.as_ptr().cast(), 0);
            list.Dispatch(groups, 1, 1);
            list.ResourceBarrier(&[transition(&target, UAV, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            copy(&list, &back, false);
            list.Close().map_err(err)?;
            queue.ExecuteCommandLists(&[Some(list.cast().map_err(err)?)]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(err)?;
            queue.Signal(&fence, 1).map_err(err)?;
            let start = std::time::Instant::now();
            while fence.GetCompletedValue() < 1 {
                device.GetDeviceRemovedReason().map_err(|e| format!("device removed: {e}"))?;
                if start.elapsed().as_secs() > 60 {
                    return Err("the dispatch did not complete".to_owned());
                }
                std::thread::yield_now();
            }
            device.GetDeviceRemovedReason().map_err(|e| format!("device removed: {e}"))?;
            back.Map(0, None, Some(&mut p)).map_err(err)?;
            let got = (0..words.len()).map(|i| p.cast::<u32>().add(place(i)).read()).collect();
            back.Unmap(0, None);
            Ok(got)
        }
    }

    /// `each` on the card (`LARP_HOST_ADAPTER`) and on the software device, those there are; with
    /// `lanes`, those that have waves of so many.
    fn on_devices(lanes: Option<u32>, mut each: impl FnMut(&str, &Host)) {
        let _one = GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for (name, warp) in [("the card", false), ("the software device", true)] {
            match device(warp) {
                Ok(host) if lanes.is_none_or(|n| waves(&host).contains(&n)) => each(name, &host),
                Ok(host) => eprintln!("{name}: waves of {:?} lanes, not {lanes:?}; skipped", waves(&host)),
                Err(e) => eprintln!("{name}: {e}; skipped"),
            }
        }
    }

    /// The half that comes later reads the count as it was, not the one put in its place.
    #[test]
    fn the_later_half_reads_the_count_before_it_is_replaced() {
        let (body, [_, first, _]) = closing(5000, false);
        let shaders = [build(&body, &[]).0, build(&body, leaked(first)).0];
        let mut words = vec![0u32; 256];
        words[1] = 5;
        on_devices(Some(32), |name, host| {
            let wrong = shaders.each_ref().map(|shader| {
                (0..20)
                    .map(|_| {
                        let got = run(host, shader, &Slot::Words(&words), 1).expect(name);
                        assert_eq!(got[1], 1, "{name}: the count is replaced");
                        got[64..128].iter().filter(|&&n| n != 5).count()
                    })
                    .sum::<usize>()
            });
            eprintln!("{name}: {} of 1280 lanes read the count too late without the meeting, {} with it", wrong[0], wrong[1]);
            assert_eq!(wrong[1], 0, "{name}");
        });
    }

    /// The title's own program adds up its 64 slices, on hosts of either wave width.
    #[test]
    fn the_waters_slices_add_up() {
        let Some(bytes) = container(SUMS) else { return eprintln!("LARP_SHADER_CORPUS names no folder: skipped") };
        const COLUMNS: u32 = 1024;
        let texels: Vec<u32> = (0..64 * COLUMNS).map(|i| i.wrapping_mul(0x9E37_79B1) >> 12).collect();
        let sum = |x: u32| (0..64).map(|y| texels[(y * COLUMNS + x) as usize]).sum::<u32>();
        on_devices(None, |name, host| {
            for widest_32 in [true, false] {
                let wrong = [false, true].map(|meets| {
                    let shader = made(&bytes, meets, widest_32).0;
                    (0..20)
                        .map(|_| {
                            let got = run(host, &shader, &Slot::Texels(COLUMNS, &texels), COLUMNS).expect(name);
                            (0..COLUMNS).filter(|&x| got[x as usize] != sum(x)).count()
                        })
                        .sum::<usize>()
                });
                eprintln!(
                    "{name}, as for {} lanes: {} of {} sums wrong without the meetings, {} with them",
                    if widest_32 { 32 } else { 64 }, wrong[0], 20 * COLUMNS, wrong[1]
                );
                assert_eq!(wrong[1], 0, "{name}");
            }
        });
    }

    /// The steps with which `shaders/replace/07c93bfb77fecebb.compute.hlsl` keeps a tile's flags, before
    /// (`MENDED=0`, its lines as they were) and now: the texel at byte 0, what each thread took from it at
    /// 0x100 + 4 n. The upper half is held up before it reads; its last thread alone finds what sets bit 1.
    const TILE_FLAGS: &str = r#"
        RWByteAddressBuffer view : register(u0);
        cbuffer unused : register(b0) { uint nothing; };
        groupshared uint found;
        [RootSignature("RootConstants(num32BitConstants=1, b0), DescriptorTable(UAV(u0))")]
        [WaveSize(32)]
        [numthreads(64, 1, 1)]
        void main(uint n : SV_GroupIndex)
        {
            found = nothing;
            GroupMemoryBarrierWithGroupSync();
            uint old;
            if (n >= 32u) { for (uint i = 0u; i < 5000u; i++) { view.InterlockedAdd(12, 1u, old); } }
            uint flags = WaveReadLaneFirst(view.Load(0));
            view.Store(0x100 + 4 * n, flags);
        #if MENDED
            InterlockedOr(found, WaveActiveAnyTrue(n == 63u) ? 2u : 0u);
            AllMemoryBarrierWithGroupSync();
            if (n == 0u) { view.Store(0, found | (flags & 16u) | 1u); }
        #else
            view.Store(0, 0u);
            GroupMemoryBarrierWithGroupSync();
            view.Store(0, WaveActiveAnyTrue(n == 63u) ? 2u : 0u);
            view.Store(0, WaveReadLaneFirst(view.Load(0)) | (flags & 16u));
            GroupMemoryBarrierWithGroupSync();
            if (n == 0u) { view.Store(0, view.Load(0) | 1u); }
        #endif
        }
    "#;

    const REPLACEMENTS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../shaders/replace");

    /// What a tile of 64 pixels says as a whole. `WAY` 2: as `shaders/replace/07c93bfb77fecebb.compute.hlsl` has it, through its
    /// own `tile_halves.hlsli`; 3: the same for the software device, whose waves are 4 lanes; 1: as it had it, each half by itself; 0: the console's form, one wave of 64. The pixels' light,
    /// age and width at 0x100, 0x200 and 0x300; what thread 0 goes by at byte 0, for groups 0x400 bytes apart.
    const TILE_WHOLE: &str = r#"
        RWByteAddressBuffer view : register(u0);
        cbuffer unused : register(b0) { uint nothing; };
        #if WAY > 2
        #define PARTS 16
        #else
        #define PARTS 2
        #endif
        #if WAY >= 2
        #define TILE_PARTS PARTS
        #include "tile_halves.hlsli"
        #endif
        [RootSignature("RootConstants(num32BitConstants=1, b0), DescriptorTable(UAV(u0))")]
        #if WAY == 0
        [WaveSize(64)]
        #else
        [WaveSize(64 / PARTS)]
        #endif
        [numthreads(64, 1, 1)]
        void main(uint n : SV_GroupIndex, uint3 group : SV_GroupID)
        {
            const uint at = 0x400 * group.x;
            const float light = asfloat(view.Load(at + 0x100 + 4 * n)), width = asfloat(view.Load(at + 0x300 + 4 * n));
            const uint age = view.Load(at + 0x200 + 4 * n), level = uint(255.0f * light + 0.5f);
            bool one_level, one_age; uint least; float sum, squares, nearest;
        #if WAY >= 2
            tile_half(n / (64 / PARTS), level, age, light, light * light, width);
            GroupMemoryBarrierWithGroupSync();
            const TileWhole t = tile_whole();
            one_level = t.one_level; one_age = t.one_age; least = t.least_age; sum = t.sum; squares = t.squares; nearest = t.nearest;
        #else
            one_level = WaveActiveAllTrue(level == WaveReadLaneFirst(level));
            one_age = WaveActiveAllTrue(age == WaveReadLaneFirst(age));
            least = WaveActiveMin(age); sum = WaveActiveSum(light); squares = WaveActiveSum(light * light); nearest = WaveActiveMin(width);
        #endif
            if (n == 0u)
            {
                view.Store4(at, uint4(asuint(0.015625f * sum), asuint(0.015625f * squares), one_level ? 1u : 0u, one_age ? 1u : 0u));
                view.Store2(at + 16, uint2(least, asuint(nearest)));
            }
        }
    "#;

    /// Thread 0 decides for a tile by all 64 of its pixels, as the console's one wave does.
    #[test]
    fn a_tile_is_judged_by_both_its_halves() {
        let ways = ["WAY=0", "WAY=1", "WAY=2", "WAY=3"].map(|way| compiled(TILE_WHOLE, way));
        let [Some(title), Some(old), Some(now), Some(narrow)] = ways else { return eprintln!("no dxc (DXC, or on the path): skipped") };
        const TILES: usize = 512;
        let mut seed = 7u32;
        let mut next = move || {
            seed = seed.wrapping_mul(0x9E37_79B1) ^ seed.rotate_left(13);
            seed >> 8
        };
        let mut words = vec![0u32; 256 * TILES];
        for tile in 0..TILES {
            // All alike, one pixel of either half apart, one half lit, and light of every kind.
            let odd = next() as usize % 64;
            for n in 0..64 {
                let light = match tile % 4 {
                    0 => 0.5,
                    1 => if n == odd { 0.25 } else { 0.5 },
                    2 => if n < 32 { 0.0 } else { 0.75 },
                    _ => (next() % 256) as f32 / 255.0,
                };
                let age = if tile % 8 < 4 || n == odd { 2 } else { 3 };
                words[256 * tile + 64 + n] = f32::to_bits(light);
                words[256 * tile + 128 + n] = age;
                words[256 * tile + 192 + n] = f32::to_bits(1.0 + (next() % 1000) as f32);
            }
        }
        let whole = |tile: usize| {
            let of = |k: usize| &words[256 * tile + 64 * k..256 * tile + 64 * (k + 1)];
            let light: Vec<f32> = of(1).iter().map(|&w| f32::from_bits(w)).collect();
            let same = |v: &[u32]| u32::from(v.iter().all(|x| *x == v[0]));
            let level: Vec<u32> = light.iter().map(|l| (255.0 * l + 0.5) as u32).collect();
            let least = of(3).iter().map(|&w| f32::from_bits(w)).fold(f32::MAX, f32::min);
            (light.iter().sum::<f32>() / 64.0, light.iter().map(|l| l * l).sum::<f32>() / 64.0, [same(&level), same(of(2)), *of(2).iter().min().unwrap(), least.to_bits()])
        };
        on_devices(None, |name, host| {
            let run = |code: &Vec<u8>| {
                // SAFETY: a root signature part of a compiled program, and the program.
                let root: ID3D12RootSignature = unsafe { host.device.CreateRootSignature(0, code) }.expect("its root signature");
                let pso = host.compute_pipeline_with(&root, code).expect("a pipeline");
                let got = dispatch(host, (root, pso), &[(0, TABLE)], 1, &Slot::Words(&words), TILES as u32).expect(name);
                let (mut off, mut wrong, mut share) = (0.0f32, 0, 0.0);
                for tile in 0..TILES {
                    let (mean, squares, rest) = whole(tile);
                    let g = &got[256 * tile..256 * tile + 6];
                    let [m, s] = [g[0], g[1]].map(f32::from_bits);
                    off = off.max((m - mean).abs()).max((s - squares).abs());
                    share += m / mean / TILES as f32;
                    wrong += usize::from(g[2..] != rest);
                }
                (off, wrong, share)
            };
            let say = |what: &str, (off, wrong, share): (f32, usize, f32)| {
                eprintln!("{name}: {what}: the mean is {share:.3} of the true one, {off:.6} off at most; {wrong} of {TILES} tiles judged otherwise");
            };
            if waves(host).contains(&64) {
                let title = run(&title);
                say("one wave of 64", title);
                assert!(title.0 < 1e-5 && title.1 == 0, "{name}: the reference");
            }
            // (Some graphics parts of a processor have neither width, or name one and refuse it.)
            let ours = if waves(host).contains(&32) { &now } else { &narrow };
            // SAFETY: a root signature part of a compiled program.
            let root: ID3D12RootSignature = unsafe { host.device.CreateRootSignature(0, ours) }.expect("its root signature");
            if host.compute_pipeline_with(&root, ours).is_err() {
                assert!(!waves(host).contains(&64), "{name}: refused");
                return eprintln!("{name}: waves of {:?} lanes, a program of ours is refused; skipped", waves(host));
            }
            let now = if waves(host).contains(&32) {
                say("each half by itself", run(&old));
                run(&now)
            } else {
                run(&narrow)
            };
            say("all its parts together", now);
            assert!(now.0 < 1e-5 && now.1 == 0, "{name}");
        });
    }

    fn compiled(source: &str, define: &str) -> Option<Vec<u8>> {
        let dir = std::env::temp_dir().join(format!("larp-tile-{:x}-{}-{define}", source.len(), std::process::id()));
        std::fs::create_dir_all(&dir).ok()?;
        let (from, to) = (dir.join("a.hlsl"), dir.join("a.dxil"));
        std::fs::write(&from, source).ok()?;
        let dxc = std::env::var_os("DXC").unwrap_or("dxc".into());
        let out = std::process::Command::new(dxc).args(["-nologo", "-T", "cs_6_6", "-E", "main", "-O3", "-I", REPLACEMENTS, "-D", define, "-Fo"]).arg(&to).arg(&from).output();
        let made = out.ok().map(|o| {
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            std::fs::read(&to).unwrap()
        });
        let _ = std::fs::remove_dir_all(&dir);
        made
    }

    /// Both halves of a tile take the flags the last picture left, and what either finds is kept.
    #[test]
    fn a_tiles_two_halves_read_the_same_flags() {
        let Some(old) = compiled(TILE_FLAGS, "MENDED=0") else { return eprintln!("no dxc (DXC, or on the path): skipped") };
        let codes = [old, compiled(TILE_FLAGS, "MENDED=1").unwrap()];
        let mut words = vec![0u32; 256];
        words[0] = 18;
        on_devices(Some(32), |name, host| {
            let [old, now] = codes.each_ref().map(|code| {
                (0..20).fold([0; 2], |[other, kept], _| {
                    // SAFETY: a root signature part of a compiled program, and the program.
                    let root: ID3D12RootSignature = unsafe { host.device.CreateRootSignature(0, code) }.expect("its root signature");
                    let pso = host.compute_pipeline_with(&root, code).expect("a pipeline");
                    let got = dispatch(host, (root, pso), &[(0, TABLE)], 1, &Slot::Words(&words), 1).expect(name);
                    [other + got[64..128].iter().filter(|&&f| f != 18).count(), kept + usize::from(got[0] == 19)]
                })
            });
            eprintln!(
                "{name}: before, {} of 1280 threads took other flags and {} of 20 tiles were kept right; now {} and {}",
                old[0], old[1], now[0], now[1]
            );
            assert_eq!(now, [0, 20], "{name}");
        });
    }

    /// What the shadows at full size (`4e816e1ef600ddcf`) add to that: their mean divides by the pixels a wave counts, which each of our
    /// two waves has half of. (Under `cfg(test)`: the shader cache keys on this file's other items.)
    #[cfg(test)]
    mod counted {
        use super::*;

        /// The mean of a tile by the pixels counted is that of all 64.
        #[test]
        fn a_tiles_mean_goes_by_all_its_pixels() {
            // `TILE_WHOLE` with that mean where the one of the squares goes.
            let mut source = TILE_WHOLE.to_owned();
            for (was, is) in [
                ("            bool one_level, one_age;", "            const uint4 there = WaveActiveBallot(true);\n            uint counted = countbits(there.x) + countbits(there.y);\n        #if WAY >= 2\n            counted *= TILE_PARTS;\n        #endif\n            bool one_level, one_age;"),
                ("asuint(0.015625f * squares)", "asuint(sum * (1.0f / float(counted & 255u)))"),
            ] {
                assert_eq!(source.matches(was).count(), 1, "{was}");
                source = source.replace(was, is);
            }
            let ways = ["WAY=0", "WAY=1", "WAY=2", "WAY=3"].map(|way| compiled(&source, way));
            let [Some(title), Some(old), Some(now), Some(narrow)] = ways else { return eprintln!("no dxc (DXC, or on the path): skipped") };
            const TILES: usize = 64;
            // (The upper half dark in every second tile, and light of every strength.)
            let light = |tile: usize, n: usize| if tile % 2 == 0 && n < 32 { 0.0 } else { ((tile * 37 + n * 101) % 256) as f32 / 255.0 };
            let mut words = vec![0u32; 256 * TILES];
            for tile in 0..TILES {
                for n in 0..64 {
                    words[256 * tile + 64 + n] = light(tile, n).to_bits();
                    words[256 * tile + 128 + n] = 2;
                    words[256 * tile + 192 + n] = 1f32.to_bits();
                }
            }
            on_devices(None, |name, host| {
                let off = |code: &Vec<u8>| -> Option<f32> {
                    // SAFETY: a root signature part of a compiled program, and the program.
                    let root: ID3D12RootSignature = unsafe { host.device.CreateRootSignature(0, code) }.expect("its root signature");
                    let pso = host.compute_pipeline_with(&root, code).ok()?;
                    let got = dispatch(host, (root, pso), &[(0, TABLE)], 1, &Slot::Words(&words), TILES as u32).expect(name);
                    let far = |tile: usize| (f32::from_bits(got[256 * tile + 1]) - (0..64).map(|n| light(tile, n)).sum::<f32>() / 64.0).abs();
                    Some((0..TILES).map(far).fold(0.0, f32::max))
                };
                if waves(host).contains(&64) {
                    assert!(off(&title).expect("the console's form") < 1e-5, "{name}: the reference");
                }
                let halves = waves(host).contains(&32);
                // (Some graphics parts of a processor name a width and refuse it.)
                let Some(is) = off(if halves { &now } else { &narrow }) else {
                    assert!(!waves(host).contains(&64), "{name}: refused");
                    return eprintln!("{name}: waves of {:?} lanes, a program of ours is refused; skipped", waves(host));
                };
                if halves {
                    let was = off(&old).expect("the form it had");
                    eprintln!("{name}: the mean by the pixels counted: {was:.6} off at most by one half, {is:.6} by both");
                    assert!(was > 0.2, "{name}: the mean of half a tile was another");
                }
                assert!(is < 1e-5, "{name}: {is}");
            });
        }

        /// Both programs that judge a tile of ray-traced lamp shadows by all of its pixels say so through the two halves, behind a
        /// barrier, and neither takes a sum or a least of one half's lanes any more.
        #[test]
        fn a_tiles_judges_go_by_both_halves() {
            for id in ["07c93bfb77fecebb", "4e816e1ef600ddcf"] {
                let code = std::fs::read_to_string(format!("{REPLACEMENTS}/{id}.compute.hlsl")).expect(id);
                let code: String = code.lines().map(|l| l.split("//").next().unwrap().trim_end()).collect::<Vec<_>>().join("\n");
                let (half, whole) = (code.find("tile_half(").expect(id), code.find("= tile_whole();").expect(id));
                assert!(half < whole && code[half..whole].contains("BarrierWithGroupSync();"), "{id}: read before the other half is there");
                assert!(!code.contains("WaveActiveSum(") && !code.contains("WaveActiveMin("), "{id}: half a tile's own");
            }
        }
    }
}
