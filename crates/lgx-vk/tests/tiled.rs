//! Which of the console's tiled textures the card samples where they lie: texels are written to title memory in the
//! console's order and read through a raw T# with each of the card's own 2D tiling modes.
//! Skips without a Vulkan device or llc.

mod common;

use ash::vk;
use lgx_isa::Translated;
use lgx_vk::Device;
use lgx_vk::desc::{BufferKind, Descriptors, ImageDesc};
use lgx_vk::frame::Stage;
use lgx_vk::mem::{Placement, TitleMemory};
use lgx_vk::pipeline::{CarrierKey, Interface, Pipelines, StageSet};
use lgx_vk::submit::{Submitter, user_data};
use std::sync::Arc;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

const SIDE: u64 = 256;
const POINTS: u64 = 1024;

/// The lowest eight address bits of the console's `S` and `D` modes, for texels of 1 to 16 bytes.
const MICRO: [[&str; 5]; 2] = [
    ["x0x1x2x3y0y1y2y3", "--x0x1x2y0y1y2x3", "----x0x1y0y1y2x2", "------x0y0y1x1x2", "--------y0y1x0x1"],
    ["x0x1x2y1y0y2x3y3", "--x0x1x2y0y1y2x3", "----x0x1y0y1x2y2", "------x0y0x1x2y1", "--------x0y0x1y1"],
];

/// Where texel (x, y) lies in a surface of `SIDE` texels, in blocks of `1 << block` bytes.
fn place(kind: usize, log: usize, block: u32, x: u64, y: u64) -> u64 {
    let (mut at, mut next) = (0, [0u32, 0]);
    let m = MICRO[kind][log].as_bytes();
    for bit in 0..block {
        let (axis, n) = if bit < 8 {
            let c = &m[2 * bit as usize..][..2];
            if c[0] == b'-' { continue }
            (usize::from(c[0] == b'y'), u32::from(c[1] - b'0'))
        } else {
            let axis = usize::from(bit % 2 == 0);
            (axis, next[axis])
        };
        next[axis] = next[axis].max(n + 1);
        at |= ([x, y][axis] >> n & 1) << bit;
    }
    let (bw, bh) = (1 << next[0], 1 << next[1]);
    at + ((y / bh * SIDE.div_ceil(bw) + x / bw) << block)
}

fn value(log: usize, x: u64, y: u64) -> u32 {
    let v = (y << 8 | x) as u32;
    if log == 0 { (v ^ v >> 8).wrapping_mul(167) & 0xff } else { v }
}

/// Thread t loads texel (t * 29, t * 17 + t / 256) of the first component and stores it at out + 4t.
fn program(ud: u8) -> String {
    format!(
        "s_mov_b32 s20, s{ud}
        s_mov_b32 s21, 0
        s_load_b256 s[8:15], s[20:21], 0x0
        s_load_b128 s[24:27], s[20:21], 0x30
        v_and_b32 v1, 0x3ff, v0
        v_lshl_add_u32 v1, s{group}, 6, v1
        v_mul_lo_u32 v2, v1, 29
        v_and_b32 v2, 0xff, v2
        v_mul_lo_u32 v3, v1, 17
        v_lshrrev_b32 v4, 8, v1
        v_add_nc_u32 v3, v3, v4
        v_and_b32 v3, 0xff, v3
        s_wait_kmcnt 0x0
        image_load v6, [v2, v3], s[8:15] dmask:0x1 dim:SQ_RSRC_IMG_2D
        s_wait_loadcnt 0x0
        v_lshlrev_b32 v7, 2, v1
        buffer_store_b32 v6, v7, s[24:27], null offen
        s_endpgm",
        group = ud + 1
    )
}

#[test]
fn console_tiling_read_in_place() {
    let Some(dev) = Device::shared() else { return };
    if common::assemble("tiled-probe", "s_endpgm").is_none() {
        return println!("no llc: skipped");
    }
    let mem = TitleMemory::new(&dev).unwrap();
    let sub = Arc::new(Submitter::new(&dev).unwrap());
    let desc = Descriptors::new(&dev);
    let p = Pipelines::new(&dev, None, 0);
    let carrier = p.carrier(&CarrierKey { set: StageSet::Compute, iface: Interface { push_dwords: 15, ..Default::default() }, state: None }).unwrap();
    let f = carrier.frame(Stage::Compute).unwrap();
    let code = common::assemble("tiled", &program(f.user_sgprs[0])).unwrap();
    let pipe = p.make_pipeline(&carrier, &[(Stage::Compute, &Translated { code, sgprs: 32, vgprs: 16, ..Default::default() })]).unwrap();
    let base = 0x7900_0000u64;
    let len = 8u64 << 20;
    let p0 = unsafe { VirtualAlloc(base as *const std::ffi::c_void, len as usize, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
    assert_eq!(p0 as u64, base);
    mem.reserve(base, len, Placement::Host).unwrap();
    mem.commit(base, len).unwrap();
    let (table, out, tex) = (base + 0x1000, base + 0x2000, base + 0x10_0000);
    let o = desc.buffer(out, POINTS * 4, BufferKind::Storage);
    unsafe { std::ptr::copy_nonoverlapping(o.as_ptr(), (table + 0x30) as *mut u8, 16) };
    let formats = [vk::Format::R8_UINT, vk::Format::R16_UINT, vk::Format::R32_UINT, vk::Format::R32G32_UINT, vk::Format::R32G32B32A32_UINT];
    let mut found = Vec::new();
    for (log, format) in formats.into_iter().enumerate() {
        let id = ImageDesc::tex2d(format, SIDE as u32, SIDE as u32, 1, false);
        let own = desc.image(&id, tex).unwrap();
        let word = |t: &[u8; 32], i: usize| u32::from_le_bytes(t[4 * i..][..4].try_into().unwrap());
        println!("{} bytes: the driver's own mode {}", 1 << log, word(&own, 3) >> 20 & 0x1f);
        for (kind, letter) in ["S", "D"].into_iter().enumerate() {
            for (block, name) in [(8u32, "256B"), (12, "4KB"), (16, "64KB")] {
                unsafe { std::ptr::write_bytes(tex as *mut u8, 0xee, 4 << 20) };
                for (x, y) in (0..SIDE * SIDE).map(|i| (i % SIDE, i / SIDE)) {
                    let at = (tex + (place(kind, log, block, x, y))) as *mut u8;
                    unsafe { std::ptr::copy_nonoverlapping(value(log, x, y).to_le_bytes().as_ptr(), at, 4.min(1 << log)) };
                }
                let mut good = Vec::new();
                for mode in 1..5u32 {
                    let mut t = own;
                    t[12..16].copy_from_slice(&(word(&own, 3) & !(0x1f << 20) | mode << 20).to_le_bytes());
                    unsafe {
                        std::ptr::copy_nonoverlapping(t.as_ptr(), table as *mut u8, 32);
                        std::ptr::write_bytes(out as *mut u8, 0xcd, POINTS as usize * 4);
                    }
                    let mut ud = [0u32; 15];
                    ud[0] = table as u32;
                    let right = (0..POINTS / 64).map(|g| {
                        ud[1] = g as u32;
                        let c = sub.begin().unwrap();
                        unsafe { dev.raw.cmd_bind_pipeline(c.cb, pipe.bind_point, pipe.raw) };
                        user_data(&dev.raw, c.cb, pipe.layout, pipe.push_stages, &ud);
                        unsafe { dev.raw.cmd_dispatch(c.cb, 1, 1, 1) };
                        sub.submit_wait(c).unwrap();
                    }).count() as u64 * 64;
                    assert_eq!(right, POINTS);
                    let same = (0..POINTS).filter(|t| {
                        let (x, y) = (t * 29 & 255, (t * 17 + t / 256) & 255);
                        unsafe { *((out + 4 * t) as *const u32) == value(log, x, y) }
                    }).count() as u64;
                    if same == POINTS { good.push(mode) }
                }
                println!("  console {name}_{letter}: {}", if good.is_empty() { "no mode reads it".into() } else { format!("read right by the card's mode {good:?}") });
                found.push(((log, kind, block), good));
            }
        }
    }
    p.destroy(pipe);
    mem.release(base).unwrap();
    unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
    // The `D` order of 8 and 16 bytes is the card's own (GFX12: modes 1 to 3); an older card keeps the console's.
    if unsafe { dev.instance.get_physical_device_properties(dev.pd) }.device_id == 0x7551 {
        for ((log, kind, block), good) in found {
            assert_eq!(good == [block / 4 - 1], kind == 1 && log >= 3, "{} bytes, kind {kind}, block {block}: {good:?}", 1 << log);
        }
    }
}
