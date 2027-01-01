use super::*;
use crate::barriers::title_entry_for_test;
use crate::object::This;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

#[test]
fn nothing_is_left_out_unasked() {
    assert!(!leaves_out(PROGRAM) && !leaves_out("c381deaed1adb29e"));
}

const SIZE: u32 = 64;
const UNORDERED: (u32, u32, u32) = (1, 0x10, 3);
const DEPTH_WRITE: (u32, u32, u32) = (1, 0x20, 4);
const COPY_SOURCE: (u32, u32, u32) = (1, 0x800, 7);
const UNDEFINED: (u32, u32, u32) = (0, 0x8000_0000, u32::MAX);

/// `record` in a title list of its own, run on the card.
fn run(host: &crate::host::Host, record: impl FnOnce(&crate::host::HostList)) {
    let list = crate::list::host_list(crate::list::test_list_on_card()).unwrap();
    record(list);
    list.close();
    host.execute(&[list]);
}

/// The texels of `copy`, which the title has in COPY_SOURCE.
fn texels(host: &crate::host::Host, texture: This, copy: &Arc<HostTexture>) -> Vec<f32> {
    // SAFETY: a buffer of ours, and lists that have run before it is read.
    unsafe {
        let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: u64::from(SIZE * SIZE * 4),
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut back: Option<ID3D12Resource> = None;
        host.device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut back).unwrap();
        let back = back.unwrap();
        run(host, |list| {
            // (As a title's copy: what a list left for later is done ahead of it.)
            list.uses(texture, copy, 0x800);
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&back),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R32_TYPELESS, Width: SIZE, Height: SIZE, Depth: 1, RowPitch: SIZE * 4 },
                    },
                },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&copy.texture),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            list.list().CopyTextureRegion(&to, 0, 0, 0, &from, None);
        });
        let mut p = std::ptr::null_mut();
        back.Map(0, None, Some(&mut p)).unwrap();
        std::slice::from_raw_parts(p.cast::<f32>(), (SIZE * SIZE) as usize).to_vec()
    }
}

/// A depth texture shaders write too, all of it 0.5, its twin the same, in UNORDERED_ACCESS.
fn written(host: &crate::host::Host) -> (This, Arc<HostTexture>, Arc<Twin>) {
    let texture = crate::resource::test_texture(SIZE, SIZE, 39, 0, 6);
    let (copy, twin) = crate::resource::host_side(texture).unwrap();
    let twin = twin.expect("a twin");
    assert!(clears_whole(&copy, &twin));
    run(host, |list| {
        title_entry_for_test(list, texture as usize, (1, 0, 1), DEPTH_WRITE);
        let view = D3D12_DEPTH_STENCIL_VIEW_DESC { Format: DXGI_FORMAT_D32_FLOAT, ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D, ..Default::default() };
        // SAFETY: an open list and a live texture in the depth-write layout.
        unsafe { list.list().ClearDepthStencilView(host.dsv(&copy.texture, Some(&view)), D3D12_CLEAR_FLAG_DEPTH, 0.5, 0, None) };
        title_entry_for_test(list, texture as usize, DEPTH_WRITE, UNORDERED);
    });
    (texture, copy, twin)
}

/// Whatever comes behind the dispatch left out, the texture holds the far end, never what was there; and what
/// reads it is found out.
#[test]
fn a_depth_left_out_is_never_left_unwritten() {
    let Some(host) = crate::host::host() else {
        eprintln!("no host GPU; skipped");
        return;
    };
    read_for_test();
    let filled = || COUNTS[1].load(Relaxed);
    // Without it the test's own 0.5 comes back through the twin.
    let (texture, copy, _) = written(host);
    run(host, |list| title_entry_for_test(list, texture as usize, UNORDERED, COPY_SOURCE));
    assert_eq!(texels(host, texture, &copy)[..4], [0.5; 4]);

    // To a depth target, as the title does it: a clear of the depth texture, the twin untouched.
    let (texture, copy, twin) = written(host);
    let before = filled();
    run(host, |list| {
        list.leave_upscale(copy.clone(), twin.clone());
        assert!(list.upscale_left(&copy));
        title_entry_for_test(list, texture as usize, UNORDERED, DEPTH_WRITE);
        assert!(!list.upscale_left(&copy) && copy.left_out.load(Relaxed));
    });
    assert_eq!(filled(), before);
    assert!(!read_for_test());
    // A barrier that takes it to be read says so.
    run(host, |list| title_entry_for_test(list, texture as usize, DEPTH_WRITE, COPY_SOURCE));
    assert!(read_for_test() && !copy.left_out.load(Relaxed));
    assert!(texels(host, texture, &copy).iter().all(|&d| d == 0.0));

    // To another layout, and with no barrier in its list: through the twin.
    for own_list in [false, true] {
        let (texture, copy, twin) = written(host);
        let before = filled();
        run(host, |list| {
            list.leave_upscale(copy.clone(), twin.clone());
            if !own_list {
                title_entry_for_test(list, texture as usize, UNORDERED, COPY_SOURCE);
            }
        });
        if own_list {
            run(host, |list| title_entry_for_test(list, texture as usize, UNORDERED, COPY_SOURCE));
        }
        assert_eq!(filled(), before + 1, "{own_list}");
        assert!(!read_for_test() && !copy.left_out.load(Relaxed));
        assert!(texels(host, texture, &copy).iter().all(|&d| d == 0.0), "{own_list}");
    }

    // Ended by the title, as in every frame captured: no reader. Then drawn against: one.
    for ended in [true, false] {
        let (texture, copy, twin) = written(host);
        run(host, |list| {
            list.leave_upscale(copy.clone(), twin.clone());
            title_entry_for_test(list, texture as usize, UNORDERED, DEPTH_WRITE);
            if ended {
                title_entry_for_test(list, texture as usize, DEPTH_WRITE, UNDEFINED);
            } else {
                list.uses(texture, &copy, 0x20);
            }
        });
        assert_eq!(read_for_test(), !ended);
        assert!(!copy.left_out.load(Relaxed));
    }
    assert!(!host.checked().1, "device removed");
}
