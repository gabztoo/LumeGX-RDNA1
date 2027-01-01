use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;

use ash::vk::{self};
use lgx_vk::device::HostBuffer;
use windows::Win32::Graphics::Direct3D12::{D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION, D3D12_RESOURCE_FLAGS, D3D12_TEXTURE_LAYOUT};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

use crate::obj::This;
use crate::obj::root::Spill;
use crate::pso::template::{ComputeTemplate, Program, Stage, Template};
use crate::rec::freeze::parse;
use crate::rec::freeze::tests::{container, hash_of, kept, packet, put_back, words};
use crate::rec::state::ListState;
use crate::tex::depth_draw::{self, From, Piece};
use crate::tex::image::{CardImage, ViewKey};
use crate::tex::on_card::Card;

fn texture(desc: &[u32; 8]) -> Arc<CardImage> {
    let [kind, w, h, slices, mips, format, flags, layout] = *desc;
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION(kind as i32),
        Width: u64::from(w),
        Height: h,
        DepthOrArraySize: slices as u16,
        MipLevels: mips as u16,
        Format: DXGI_FORMAT(format as i32),
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT(layout as i32),
        Flags: D3D12_RESOURCE_FLAGS(flags as i32),
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let mut this: This = std::ptr::null();
    assert_eq!(crate::obj::resource::create_committed(std::ptr::null(), &heap, 0, &desc, 0, std::ptr::null(), &crate::obj::IID_UNKNOWN, &mut this), 0);
    crate::obj::resource::image(this).unwrap()
}

/// Draws what `r` would copy from the buffer at `base` into `img`, a depth image that cannot be copied into.
fn drawn(cb: vk::CommandBuffer, img: &CardImage, base: u64, r: &vk::BufferImageCopy) {
    let (at, e) = (r.image_subresource, r.image_extent);
    let pitch = e.width * crate::tex::look::texel(img.format).unwrap().0 as u32;
    for layer in 0..at.layer_count {
        let from = From::Rows(base + r.buffer_offset + u64::from(layer) * u64::from(pitch) * u64::from(e.height), pitch);
        let piece = Piece { stencil: false, at: [0; 2], size: [e.width, e.height], from };
        assert!(depth_draw::record(cb, img, at.mip_level, layer, &[piece]));
    }
}

/// Runs the dispatch kept in `LGX_INPUTS_DIR` on the textures and buffers kept with it, `LGX_INPUTS_TIMES` times (once
/// by default), each a submission of its own. Only prepared, not run, unless `LGX_FROZEN_RUN=1`: it may cost the card.
#[test]
#[ignore = "may cost the card"]
fn an_input_again() {
    let Some(card) = Card::get() else { return };
    let number = |name: &str| std::env::var(name).ok().map(|v| v.parse::<u32>().unwrap());
    let run = number("LGX_FROZEN_RUN") == Some(1);
    crate::setup::install().unwrap();
    let k = kept(std::env::var_os("LGX_INPUTS_DIR").expect("LGX_INPUTS_DIR").into());
    let text = std::fs::read_to_string(k.dir.join("images.txt")).unwrap();
    let emptied = put_back(&k);
    let bytes = std::fs::read(k.dir.join("images.bin")).unwrap();
    let staging = HostBuffer::new(&card.host.dev, bytes.len() as u64, vk::BufferUsageFlags::TRANSFER_SRC, false).unwrap();
    // SAFETY: fresh host memory of that length.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), staging.ptr, bytes.len()) };
    let mut images: Vec<(u64, Arc<CardImage>)> = Vec::new();
    let mut again = Vec::new();
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let l = parse(line);
        let place = l["image"][0];
        let img = match images.iter().find(|i| i.0 == place) {
            Some((_, i)) => i.clone(),
            None => {
                let img = texture(&words(&l, "desc"));
                let made: [u32; 3] = words(&l, "made");
                assert_eq!([img.format.as_raw() as u32, img.mips, img.layers], made, "{line}");
                let aspect_mask = vk::ImageAspectFlags::from_raw(l["aspect"][0] as u32);
                let regions: Vec<_> = l["mips"].iter().enumerate().map(|(mip, &at)| {
                    let e = |x: u32| (x >> mip).max(1);
                    let image_subresource = vk::ImageSubresourceLayers { aspect_mask, mip_level: mip as u32, base_array_layer: 0, layer_count: img.layers };
                    vk::BufferImageCopy { buffer_offset: at, image_subresource, image_extent: vk::Extent3D { width: e(img.extent.width), height: e(img.extent.height), depth: e(img.extent.depth) }, ..Default::default() }
                }).collect();
                card.run(|cb| {
                    if img.kept {
                        return regions.iter().for_each(|r| drawn(cb, &img, staging.addr, r));
                    }
                    // SAFETY: a recording command buffer; the image has had its layout from the prologue of this submission.
                    unsafe { card.host.dev.raw.cmd_copy_buffer_to_image(cb, staging.buffer, img.image, vk::ImageLayout::GENERAL, &regions) };
                });
                images.push((place, img.clone()));
                img
            }
        };
        let [format, view_type, mip, mips, layer, layers, depth_only, stencil, storage] = words(&l, "view");
        let key = ViewKey { format: vk::Format::from_raw(format as i32), view_type: vk::ImageViewType::from_raw(view_type as i32), mip, mips, layer, layers, depth_only: depth_only != 0, stencil: stencil != 0 };
        let new = img.words(key, storage != 0).expect("a view");
        let old: [u32; 8] = words(&l, "words");
        again.push((l["at"][0], old, new));
    }
    // (The program also picks textures out of the view heap by number.)
    let mut file = std::fs::File::open(k.dir.join("memory.bin")).unwrap();
    let mut shown = 0;
    let mut show = |at: u64, new: &[u8; 32]| {
        // SAFETY: a slot of a table or of the view heap, inside a run `put_back` committed.
        unsafe { (at as *mut [u8; 32]).write_unaligned(*new) };
        crate::mem::written(at, 32);
        shown += 1;
    };
    again.iter().for_each(|(at, _, new)| show(*at, new));
    for &(_, start, count) in k.heaps.iter().filter(|h| h.0 == 0) {
        let &(_, len, offset) = k.data.iter().find(|d| d.0 == start && d.1 == u64::from(count) * 32).expect("the view heap");
        let mut heap = vec![0u8; len as usize];
        file.seek(SeekFrom::Start(offset)).unwrap();
        file.read_exact(&mut heap).unwrap();
        for (i, slot) in heap.chunks_exact(32).enumerate() {
            let w: [u32; 8] = std::array::from_fn(|i| u32::from_le_bytes(slot[4 * i..][..4].try_into().unwrap()));
            if let Some((_, _, new)) = again.iter().find(|a| a.1 == w) {
                show(start + 32 * i as u64, new);
            }
        }
    }
    println!("{} textures made again, {shown} slots name them, {emptied} emptied", images.len());
    text.lines().filter(|l| l.starts_with('#')).for_each(|l| println!("{l}"));
    let work = std::fs::read_to_string(k.dir.join("work.txt")).unwrap();
    let l = parse(work.lines().next().unwrap());
    let hash = hash_of(&l, "compute");
    let code = container(&hash);
    let heaps: Vec<usize> = (1..=k.heaps.len()).collect();
    let alloc = crate::rec::AllocState::new(0);
    let g: [u32; 3] = words(&l, "groups");
    let [sp_words, sp_all, sp_heaps] = words(&l, "spill");
    for n in 0..number("LGX_INPUTS_TIMES").unwrap_or(1) {
        let mut s = ListState::new(0);
        s.allocator = Some(std::ptr::NonNull::from(&alloc));
        s.heaps = std::array::from_fn(|i| heaps.get(i).copied().unwrap_or(0));
        s.c.packet = packet(crate::obj::pso::of_template(Template::Compute(ComputeTemplate { cs: hash }), vec![Program { stage: Stage::Compute, hash, container: &code }]));
        s.c.user = words(&l, "user");
        s.c.spill = Spill { words: sp_words as u8, all: sp_all != 0, heaps: sp_heaps as u8 };
        let mut why = "";
        let from = std::time::Instant::now();
        card.run(|cb| {
            s.record_into(Some(cb));
            let Some((cb, host, made)) = crate::rec::dispatch::ready(&mut s) else { return why = s.skip };
            if crate::rec::dispatch::bind(&mut s, cb, host, &made).is_none() {
                return why = s.skip;
            }
            if run {
                // SAFETY: a recording command buffer, its pipeline and user data just bound.
                unsafe { host.dev.raw.cmd_dispatch(cb, g[0], g[1], g[2]) };
            }
        });
        println!("{n}: dispatch {g:?} {} in {} ms", if !why.is_empty() { why } else if run { "ended" } else { "prepared" }, from.elapsed().as_millis());
        assert_eq!(why, "", "nothing was sent");
        assert!(crate::rec::trail::alive(&card.host.dev), "LOST at {n}");
        if !run {
            break;
        }
    }
    println!("all ended");
}
