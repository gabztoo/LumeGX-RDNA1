use std::sync::Arc;

use lgx_vk::HostBuffer;
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

use super::*;
use crate::tex::image::full_barrier;
use crate::tex::on_card::{Card, DEPTH, UNORDERED};
use crate::tex::twins::Part;

#[test]
fn the_compiled_programs_are_the_sources() {
    const SOURCES: u64 = 0x08d5_d8ec_13a0_26b2;
    let src = [include_str!("../depth_draw.vert"), include_str!("../depth_draw.frag")].map(|s| s.replace("\r\n", "\n"));
    assert_eq!(lgx_vk::pipeline::fnv(&[src[0].as_bytes(), src[1].as_bytes()]), SOURCES, "compile the programs again (the head says how), then set SOURCES");
}

fn desc(format: i32, flags: i32, [w, h]: [u32; 2], slices: u16, mips: u16) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(w),
        Height: h,
        DepthOrArraySize: slices,
        MipLevels: mips,
        Format: DXGI_FORMAT(format),
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAGS(flags),
        ..Default::default()
    }
}

/// A depth texture that is kept compressed; `None` (said) where the card cannot draw what copies would bring.
fn kept(desc: &D3D12_RESOURCE_DESC) -> Option<Arc<CardImage>> {
    let img = CardImage::depth(desc, true).unwrap();
    if !img.kept {
        assert!(!crate::host::vk().unwrap().dev.stencil_export && lgx_vk::pipeline::has_stencil(img.format), "{:?}", img.format);
        eprintln!("skipped: the card's programs write no stencil ({:?})", img.format);
        return None;
    }
    Some(img)
}

fn rows(card: &Card, bytes: &[u8]) -> HostBuffer {
    let b = HostBuffer::new(&card.host.dev, bytes.len() as u64, vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_SRC, false).unwrap();
    // SAFETY: fresh host memory of that length.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), b.ptr, bytes.len()) };
    b
}

/// A colour texture of `format` with the texels `bytes`.
fn colour(card: &Card, format: i32, [w, h]: [u32; 2], bytes: &[u8]) -> Arc<CardImage> {
    let img = CardImage::new(&desc(format, UNORDERED, [w, h], 1, 1)).unwrap();
    let from = rows(card, bytes);
    let region = vk::BufferImageCopy {
        image_subresource: vk::ImageSubresourceLayers { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, base_array_layer: 0, layer_count: 1 },
        image_extent: vk::Extent3D { width: w, height: h, depth: 1 },
        ..Default::default()
    };
    card.run(|cb| {
        full_barrier(&card.host.dev.raw, cb);
        // SAFETY: a recording command buffer; the image is in GENERAL, the buffer as long as its texels.
        unsafe { card.host.dev.raw.cmd_copy_buffer_to_image(cb, from.buffer, img.image, vk::ImageLayout::GENERAL, &[region]) };
        full_barrier(&card.host.dev.raw, cb);
    });
    img
}

fn draw(card: &Card, img: &CardImage, mip: u32, layer: u32, pieces: &[Piece]) {
    card.run(|cb| {
        full_barrier(&card.host.dev.raw, cb);
        assert!(record(cb, img, mip, layer, pieces));
        full_barrier(&card.host.dev.raw, cb);
    });
}

fn size(img: &CardImage, mip: u32) -> [u32; 2] {
    [img.extent.width, img.extent.height].map(|v| (v >> mip).max(1))
}

/// The depths of a mip and slice, or its stencils.
fn plane(card: &Card, img: &CardImage, mip: u32, layer: u32, stencil: bool) -> Vec<u32> {
    let view = source(img, mip, layer, img.format, stencil).unwrap();
    card.texels(view, stencil, size(img, mip)).into_iter().map(|t| t[0]).collect()
}

/// Every kind of depth texture, every mip and slice, in memory that was another's and full.
#[test]
fn a_kept_image_starts_as_zeros() {
    let Some(card) = Card::get() else { return };
    let ones = rows(&card, &[1.0f32.to_le_bytes(); 64 * 64].concat());
    let full = rows(&card, &[0xff; 4 * 64 * 64]);
    for format in [53, 55, 39, 40, 19, 20, 118] {
        let desc = desc(format, DEPTH, [64, 32], 3, 4);
        for round in 0..2 {
            let Some(img) = kept(&desc) else { break };
            let stencils = lgx_vk::pipeline::has_stencil(img.format);
            let parts = || (0..img.mips).flat_map(|m| (0..img.layers).map(move |l| (m, l)));
            for (mip, layer) in parts() {
                assert!(plane(&card, &img, mip, layer, false).iter().all(|&z| z == 0), "format {format}, round {round}, mip {mip}, slice {layer}");
                assert!(!stencils || plane(&card, &img, mip, layer, true).iter().all(|&s| s == 0), "format {format}, round {round}, mip {mip}, slice {layer}: stencil");
            }
            let narrow = matches!(img.format, vk::Format::D16_UNORM | vk::Format::D16_UNORM_S8_UINT);
            for (mip, layer) in parts() {
                let of = |stencil, from: &HostBuffer| Piece { stencil, at: [0; 2], size: size(&img, mip), from: From::Rows(from.addr, 256) };
                let mut pieces = vec![of(false, if narrow { &full } else { &ones })];
                if stencils {
                    pieces.push(of(true, &full));
                }
                draw(&card, &img, mip, layer, &pieces);
                assert!(plane(&card, &img, mip, layer, false).iter().all(|&z| z == 1.0f32.to_bits()), "format {format}: filled");
                assert!(!stencils || plane(&card, &img, mip, layer, true).iter().all(|&s| s == 0xff), "format {format}: stencil filled");
            }
            // (Let go: its memory is the next one's.)
            drop(img);
            crate::mem::retire::collect(&card.host.dev.raw);
        }
    }
}

/// Each of the 65,536 depths of 16 bits, from rows and from a texture.
#[test]
fn sixteen_bits_stay_what_they_are() {
    let Some(card) = Card::get() else { return };
    const W: u32 = 256;
    let up: Vec<u8> = (0..=u16::MAX).flat_map(u16::to_le_bytes).collect();
    let down: Vec<u8> = (0..=u16::MAX).rev().flat_map(u16::to_le_bytes).collect();
    let (from, twin) = (rows(&card, &up), colour(&card, 56, [W; 2], &down));
    for format in [53, 118] {
        let Some(img) = kept(&desc(format, DEPTH, [W; 2], 1, 1)) else { continue };
        let of = |from| [Piece { stencil: false, at: [0; 2], size: [W; 2], from }];
        draw(&card, &img, 0, 0, &of(From::Rows(from.addr, 2 * W)));
        assert!(crate::tex::look::texels(card.host, &img).unwrap() == up, "format {format}: from rows");
        draw(&card, &img, 0, 0, &of(From::Image(source(&twin, 0, 0, img.format, false).unwrap(), [0; 2])));
        assert!(crate::tex::look::texels(card.host, &img).unwrap() == down, "format {format}: from a texture");
    }
}

/// Depths of 32 bits from the smallest normal one to 1 stay what they are; what lies outside 0 to 1 is held to it.
#[test]
fn thirty_two_bits_stay_what_they_are_from_zero_to_one() {
    let Some(card) = Card::get() else { return };
    const W: u32 = 64;
    let (least, one) = (f32::MIN_POSITIVE.to_bits(), 1.0f32.to_bits());
    let mut given: Vec<u32> = (0..W * W).map(|i| least + i * ((one - least) / (W * W))).collect();
    let mut want = given.clone();
    for (i, (g, w)) in [(0.0f32, 0.0f32), (1.0, 1.0), (-1.0, 0.0), (-0.25, 0.0), (1.5, 1.0), (1e30, 1.0)].into_iter().enumerate() {
        (given[i], want[i]) = (g.to_bits(), w.to_bits());
    }
    let bytes: Vec<u8> = given.iter().flat_map(|v| v.to_le_bytes()).collect();
    let (from, twin) = (rows(&card, &bytes), colour(&card, 41, [W; 2], &bytes));
    for format in [39, 19] {
        let Some(img) = kept(&desc(format, DEPTH, [W; 2], 1, 1)) else { continue };
        for from in [From::Rows(from.addr, 4 * W), From::Image(source(&twin, 0, 0, img.format, false).unwrap(), [0; 2])] {
            // (Not what the round before left.)
            let zeros = rows(&card, &vec![0; bytes.len()]);
            let of = |from| [Piece { stencil: false, at: [0; 2], size: [W; 2], from }];
            draw(&card, &img, 0, 0, &of(From::Rows(zeros.addr, 4 * W)));
            draw(&card, &img, 0, 0, &of(from));
            let got = crate::tex::look::texels(card.host, &img).unwrap();
            for (i, (g, w)) in got.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).zip(&want).enumerate() {
                assert!(g == f32::from_bits(*w), "format {format}, {from:?}, texel {i}: {g:e} for {:e}", f32::from_bits(*w));
            }
        }
    }
}

/// Each of the 256 stencils, from rows and from a texture; the depths beside them stay.
#[test]
fn stencils_stay_what_they_are() {
    let Some(card) = Card::get() else { return };
    const W: u32 = 16;
    let up: Vec<u8> = (0..=u8::MAX).collect();
    let down: Vec<u8> = (0..=u8::MAX).rev().collect();
    let (from, twin) = (rows(&card, &up), colour(&card, 62, [W; 2], &down));
    let ones = rows(&card, &[1.0f32.to_le_bytes(); 256].concat());
    let full = rows(&card, &[0xff; 512]);
    for format in [19, 118] {
        let Some(img) = kept(&desc(format, DEPTH, [W; 2], 1, 1)) else { continue };
        let of = |stencil, from| Piece { stencil, at: [0; 2], size: [W; 2], from };
        let depths = if format == 19 { From::Rows(ones.addr, 4 * W) } else { From::Rows(full.addr, 2 * W) };
        // (Both planes in one pass, then one alone.)
        draw(&card, &img, 0, 0, &[of(false, depths), of(true, From::Rows(from.addr, W))]);
        let check = |want: &[u8]| {
            assert!(plane(&card, &img, 0, 0, true).iter().zip(want).all(|(&g, &w)| g == u32::from(w)), "format {format}");
            assert!(plane(&card, &img, 0, 0, false).iter().all(|&z| z == 1.0f32.to_bits()), "format {format}: depth");
        };
        check(&up);
        draw(&card, &img, 0, 0, &[of(true, From::Image(source(&twin, 0, 0, img.format, true).unwrap(), [0; 2]))]);
        check(&down);
    }
}

/// A rectangle from the middle of rows and of a texture goes to its place in one mip and slice; nothing else changes.
#[test]
fn a_part_leaves_the_rest() {
    let Some(card) = Card::get() else { return };
    const W: u32 = 32;
    let (at, take, part) = ([5, 3], [7, 2], [6, 9]);
    let texels: Vec<u8> = (0..(W * W) as u16).flat_map(|i| (i + 1).to_le_bytes()).collect();
    let (from, twin) = (rows(&card, &texels), colour(&card, 56, [W; 2], &texels));
    for by_rows in [true, false] {
        // Mip 1, slice 1 of a texture of twice the size.
        let img = kept(&desc(53, DEPTH, [2 * W; 2], 3, 2)).expect("no stencil in it");
        // (An odd texel: the address is no multiple of 4.)
        let first = u64::from((take[1] * W + take[0]) * 2);
        let from = if by_rows { From::Rows(from.addr + first, 2 * W) } else { From::Image(source(&twin, 0, 0, img.format, false).unwrap(), take) };
        draw(&card, &img, 1, 1, &[Piece { stencil: false, at, size: part, from }]);
        for (mip, layer) in (0..2).flat_map(|m| (0..3).map(move |l| (m, l))) {
            let [w, _] = size(&img, mip);
            for (i, z) in plane(&card, &img, mip, layer, false).into_iter().enumerate() {
                let (x, y) = (i as u32 % w, i as u32 / w);
                let inside = (mip, layer) == (1, 1) && (at[0]..at[0] + part[0]).contains(&x) && (at[1]..at[1] + part[1]).contains(&y);
                let want = if inside { (y - at[1] + take[1]) * W + x - at[0] + take[0] + 1 } else { 0 };
                assert_eq!((f32::from_bits(z) * 65535.0).round() as u32, want, "by rows {by_rows}, mip {mip}, slice {layer}, ({x}, {y})");
            }
        }
    }
}

/// Both planes go into the twins and, once the texture was overwritten, come back, in every slice.
#[test]
fn twins_go_in_and_come_back() {
    let Some(card) = Card::get() else { return };
    const W: u32 = 16;
    let stencils: Vec<u8> = (0..=u8::MAX).collect();
    let narrow: Vec<u8> = (0..256u16).flat_map(|i| (i * 257).to_le_bytes()).collect();
    let wide: Vec<u8> = (0..256u16).flat_map(|i| (f32::from(i) / 255.0).to_le_bytes()).collect();
    let (marks, zeros) = (rows(&card, &stencils), rows(&card, &[0; 4 * 256]));
    for (format, depths, pitch) in [(118, &narrow, 2 * W), (53, &narrow, 2 * W), (39, &wide, 4 * W), (19, &wide, 4 * W)] {
        let Some(img) = kept(&desc(format, DEPTH | UNORDERED, [W; 2], 2, 1)) else { continue };
        let Some(twins) = &img.twins else {
            eprintln!("skipped: the card has no copies between planes and colour");
            return;
        };
        let has_stencil = lgx_vk::pipeline::has_stencil(img.format);
        let from = rows(&card, depths);
        let fill = |z: &HostBuffer, s: &HostBuffer| {
            for layer in 0..2 {
                let mut pieces = vec![Piece { stencil: false, at: [0; 2], size: [W; 2], from: From::Rows(z.addr, pitch) }];
                if has_stencil {
                    pieces.push(Piece { stencil: true, at: [0; 2], size: [W; 2], from: From::Rows(s.addr, W) });
                }
                draw(&card, &img, 0, layer, &pieces);
            }
        };
        let whole = Part::of_index(&img, u32::MAX);
        let copy = |into: bool| {
            card.run(|cb| {
                full_barrier(&card.host.dev.raw, cb);
                assert_eq!(twins.copy(cb, &img, &whole, into), !into, "drawn on the way back alone");
                full_barrier(&card.host.dev.raw, cb);
            });
        };
        fill(&from, &marks);
        let before: Vec<_> = (0..2).map(|l| plane(&card, &img, 0, l, false)).collect();
        assert!(before[0].iter().any(|&z| z != 0), "format {format}");
        copy(true);
        fill(&zeros, &zeros);
        assert!(plane(&card, &img, 0, 1, false).iter().all(|&z| z == 0), "format {format}: overwritten");
        copy(false);
        for layer in 0..2 {
            assert!(plane(&card, &img, 0, layer, false) == before[layer as usize], "format {format}, slice {layer}");
            assert!(!has_stencil || plane(&card, &img, 0, layer, true).iter().zip(&stencils).all(|(&g, &w)| g == u32::from(w)), "format {format}, slice {layer}: stencil");
        }
    }
}
