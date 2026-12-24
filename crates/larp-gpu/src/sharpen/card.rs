//! The two passes on a device, without the title: `jobs.txt` in the folder `LARP_SHARPEN_LAB` names a
//! picture, a result, `sdr` or `hdr`, NIS's strength and the second pass's a line; a picture is its width
//! and height (u32) and its RGBA halves. Without the folder: a made-up picture, and what must hold.

use super::*;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};

const FORMAT: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;

fn transition(t: &ID3D12Resource, from: D3D12_RESOURCE_STATES, to: D3D12_RESOURCE_STATES) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                // SAFETY: a borrowed pointer the barrier never releases.
                pResource: unsafe { std::mem::transmute_copy(t) },
                Subresource: 0,
                StateBefore: from,
                StateAfter: to,
            }),
        },
    }
}

/// `picture` (RGBA halves) through NIS at `nis` and the second pass at `more`, each where over 0, and the
/// milliseconds of the passes and their copies on the card.
fn passes(picture: &[u16], [w, h]: [u32; 2], hdr: bool, nis: f32, more: f32) -> (Vec<u16>, f64) {
    let host = crate::host::host().expect("a device");
    let device = &host.device;
    let pass = Pass::new(device).expect("the pass");
    let pitch = (w * 8).next_multiple_of(256);
    let make = |heap, desc: &D3D12_RESOURCE_DESC, state| {
        let mut made: Option<ID3D12Resource> = None;
        let heap = D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() };
        // SAFETY: plain creation.
        unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, desc, state, None, &mut made) }.unwrap();
        made.unwrap()
    };
    let one = DXGI_SAMPLE_DESC { Count: 1, Quality: 0 };
    let buffer = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: u64::from(pitch) * u64::from(h) + 16,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: one,
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let texture = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(w),
        Height: h,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: FORMAT,
        SampleDesc: one,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let (dest, source) = (D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE);
    let (uav, read) = (D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
    let up = make(D3D12_HEAP_TYPE_UPLOAD, &buffer, D3D12_RESOURCE_STATE_GENERIC_READ);
    let back = make(D3D12_HEAP_TYPE_READBACK, &buffer, dest);
    let (output, copy) = (make(D3D12_HEAP_TYPE_DEFAULT, &texture, dest), make(D3D12_HEAP_TYPE_DEFAULT, &texture, dest));
    let place = |t: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: a borrowed pointer the location never releases.
        pResource: unsafe { std::mem::transmute_copy(t) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
    };
    let rows = |b: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: as above.
        pResource: unsafe { std::mem::transmute_copy(b) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: FORMAT, Width: w, Height: h, Depth: 1, RowPitch: pitch },
            },
        },
    };
    let row = w as usize * 4;
    // SAFETY: buffers of h rows of `pitch` bytes; a list recorded, closed, run once and waited for while all
    // it names lives; the timestamps are read after it.
    unsafe {
        let mut p = std::ptr::null_mut();
        up.Map(0, None, Some(&mut p)).unwrap();
        for (y, line) in picture.chunks_exact(row).enumerate() {
            std::ptr::copy_nonoverlapping(line.as_ptr(), p.byte_add(y * pitch as usize).cast(), row);
        }
        up.Unmap(0, None);
        let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
        let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).unwrap();
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind).unwrap();
        let l: ID3D12GraphicsCommandList = device.CreateCommandList(0, kind, &allocator, None).unwrap();
        let mut times: Option<ID3D12QueryHeap> = None;
        let two = D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2, NodeMask: 0 };
        device.CreateQueryHeap(&two, &mut times).unwrap();
        let times = times.unwrap();
        l.CopyTextureRegion(&place(&output), 0, 0, 0, &rows(&up), None);
        l.ResourceBarrier(&[transition(&output, dest, uav)]);
        l.EndQuery(&times, D3D12_QUERY_TYPE_TIMESTAMP, 0);
        for (at, (second, strength)) in [(false, nis), (true, more)].into_iter().enumerate().filter(|(_, p)| p.1 > 0.0) {
            l.ResourceBarrier(&[transition(&output, uav, source)]);
            l.CopyTextureRegion(&place(&copy), 0, 0, 0, &place(&output), None);
            l.ResourceBarrier(&[transition(&output, source, uav), transition(&copy, dest, read)]);
            let slot = |i: usize| (at * 2 + i) * pass.step as usize;
            let cpu = |i| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + slot(i) };
            device.CreateShaderResourceView(&copy, None, cpu(0));
            device.CreateUnorderedAccessView(&output, None::<&ID3D12Resource>, None, cpu(1));
            let constants = if second {
                more_constants(strength, w, h)
            } else {
                std::mem::transmute::<Config, [u32; CONSTANTS as usize]>(config(strength, w, h, hdr))
            };
            l.SetDescriptorHeaps(&[Some(pass.views.clone())]);
            l.SetComputeRootSignature(&pass.root);
            l.SetPipelineState(pass.pipeline(device, hdr, second).expect("the pipeline"));
            l.SetComputeRoot32BitConstants(0, CONSTANTS, constants.as_ptr().cast(), 0);
            l.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu + slot(0) as u64 });
            let block = if second { 8 } else { BLOCK };
            l.Dispatch(w.div_ceil(block), h.div_ceil(block), 1);
            l.ResourceBarrier(&[transition(&copy, read, dest)]);
        }
        // Its end waits for the writes.
        l.ResourceBarrier(&[transition(&output, uav, source)]);
        l.EndQuery(&times, D3D12_QUERY_TYPE_TIMESTAMP, 1);
        l.CopyTextureRegion(&rows(&back), 0, 0, 0, &place(&output), None);
        let end = u64::from(pitch) * u64::from(h);
        l.ResolveQueryData(&times, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &back, end);
        l.Close().unwrap();
        queue.ExecuteCommandLists(&[Some(l.cast().unwrap())]);
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        let event = CreateEventW(None, false, false, None).unwrap();
        queue.Signal(&fence, 1).unwrap();
        fence.SetEventOnCompletion(1, event).unwrap();
        WaitForSingleObject(event, INFINITE);
        device.GetDeviceRemovedReason().unwrap();
        let mut p = std::ptr::null_mut();
        back.Map(0, None, Some(&mut p)).unwrap();
        let mut out = vec![0u16; row * h as usize];
        for (y, line) in out.chunks_exact_mut(row).enumerate() {
            std::ptr::copy_nonoverlapping(p.byte_add(y * pitch as usize).cast(), line.as_mut_ptr(), row);
        }
        let ticks = p.byte_add(end as usize).cast::<[u64; 2]>().read();
        (out, (ticks[1] - ticks[0]) as f64 * 1000.0 / queue.GetTimestampFrequency().unwrap() as f64)
    }
}

#[test]
#[ignore = "makes a device"]
fn the_second_pass_sharpens_within_its_bounds() {
    if let Ok(folder) = std::env::var("LARP_SHARPEN_LAB") {
        for job in std::fs::read_to_string(format!("{folder}/jobs.txt")).unwrap().lines() {
            let j: Vec<_> = job.split_whitespace().collect();
            let bytes = std::fs::read(format!("{folder}/{}", j[0])).unwrap();
            let word = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
            let size = [word(0), word(4)];
            let halves: Vec<u16> = bytes[8..].chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
            let (out, ms) = passes(&halves, size, j[2] == "hdr", j[3].parse().unwrap(), j[4].parse().unwrap());
            println!("{job}: {ms:.3} ms");
            let out: Vec<u8> = bytes[..8].iter().copied().chain(out.into_iter().flat_map(u16::to_le_bytes)).collect();
            std::fs::write(format!("{folder}/{}", j[1]), out).unwrap();
        }
        return;
    }
    // Greys: a dark and a light half (0.25, 0.5), a lone bright pixel (1), a black one, one that is no number.
    const W: usize = 64;
    let mut picture = vec![0x3C00u16; W * 32 * 4];
    let mut put = |x: usize, y: usize, v: u16| picture[(y * W + x) * 4..][..3].fill(v);
    (0..W * 32).for_each(|i| put(i % W, i / W, if i % W < 32 { 0x3400 } else { 0x3800 }));
    put(10, 10, 0x3C00);
    put(20, 10, 0);
    put(10, 20, 0x7E00);
    for hdr in [false, true] {
        let (out, _) = passes(&picture, [W as u32, 32], hdr, 0.0, 1.0);
        let got = |x: usize, y: usize| out[(y * W + x) * 4 + 1];
        assert_eq!((got(5, 5), got(60, 5)), (0x3400, 0x3800), "flat ground stays, HDR {hdr}");
        assert_eq!((got(10, 10), got(20, 10)), (0x3C00, 0), "the lone pixels get no further, HDR {hdr}");
        assert!((0x3000..0x3400).contains(&got(31, 5)) && (0x3801..0x3866).contains(&got(32, 5)), "the edge, HDR {hdr}");
        assert!(out.iter().enumerate().all(|(i, &v)| v <= 0x3C00 || i / 4 == 20 * W + 10), "nothing past 1, HDR {hdr}");
        assert!(out.chunks_exact(4).all(|p| p[3] == 0x3C00), "alpha stays, HDR {hdr}");
    }
}
