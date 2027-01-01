//! Linear title textures read in place: the driver's linear pitch for the movie planes is the console's, and a T#
//! based at title memory reads its texels there (what `lgx_gpu::tex::image::linear_in_place` relies on).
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

const W: u64 = 1920;
const H: u64 = 1080;
const PITCH: u64 = 2048;

fn texel(x: u64, y: u64) -> u8 {
    ((x * 7 + y * 13) & 0xFF) as u8
}

/// Thread t loads texel (t * 29 % W, t * 17 % H) and stores it as a dword at out + 4t.
fn program(ud: u8) -> String {
    format!(
        "s_mov_b32 s20, s{ud}
        s_mov_b32 s21, 0
        s_load_b256 s[8:15], s[20:21], 0x0
        s_load_b128 s[24:27], s[20:21], 0x30
        v_and_b32 v1, 0x3ff, v0
        v_mul_lo_u32 v2, v1, 29
        v_cvt_f32_u32 v4, v2
        v_mul_f32 v4, 0x3a088889, v4
        v_floor_f32 v4, v4
        v_cvt_u32_f32 v4, v4
        v_mul_lo_u32 v4, v4, {W}
        v_sub_nc_u32 v2, v2, v4
        v_mul_lo_u32 v3, v1, 17
        v_cvt_f32_u32 v5, v3
        v_mul_f32 v5, 0x3a72b9d6, v5
        v_floor_f32 v5, v5
        v_cvt_u32_f32 v5, v5
        v_mul_lo_u32 v5, v5, {H}
        v_sub_nc_u32 v3, v3, v5
        s_wait_kmcnt 0x0
        image_load v6, [v2, v3], s[8:15] dmask:0x1 dim:SQ_RSRC_IMG_2D
        s_wait_loadcnt 0x0
        v_lshlrev_b32 v7, 2, v1
        buffer_store_b32 v6, v7, s[24:27], null offen
        s_endpgm"
    )
}

#[test]
fn driver_linear_pitches() {
    let Some(dev) = Device::shared() else { return };
    let desc = Descriptors::new(&dev);
    for (w, h, pitch) in [(3840, 2160, 3840), (1920, 1080, 1920), (2048, 2048, 2048)] {
        let got = desc.linear_row_pitch(&ImageDesc::tex2d(vk::Format::R8_UNORM, w, h, 1, true)).unwrap();
        assert_eq!(got, pitch, "R8 {w}x{h}");
    }
}

#[test]
fn linear_plane_read_in_place() {
    let Some(dev) = Device::shared() else { return };
    if common::assemble("linear-probe", "s_endpgm").is_none() {
        return println!("no llc: skipped");
    }
    let mem = TitleMemory::new(&dev).unwrap();
    let sub = Arc::new(Submitter::new(&dev).unwrap());
    let desc = Descriptors::new(&dev);
    let p = Pipelines::new(&dev, None, 0);
    let carrier = p.carrier(&CarrierKey { set: StageSet::Compute, iface: Interface { push_dwords: 15, ..Default::default() }, state: None }).unwrap();
    let f = carrier.frame(Stage::Compute).unwrap();
    let code = common::assemble("linear", &program(f.user_sgprs[0])).unwrap();
    let pipe = p.make_pipeline(&carrier, &[(Stage::Compute, &Translated { code, sgprs: 32, vgprs: 16, ..Default::default() })]).unwrap();

    let base = 0x7900_0000u64;
    let len = 4u64 << 20;
    let p0 = unsafe { VirtualAlloc(base as *const std::ffi::c_void, len as usize, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
    assert_eq!(p0 as u64, base);
    mem.reserve(base, len, Placement::Host).unwrap();
    mem.commit(base, len).unwrap();
    let (table, out, tex) = (base + 0x1000, base + 0x2000, base + 0x1_0000);
    for y in 0..H {
        for x in 0..W {
            unsafe { *((tex + y * PITCH + x) as *mut u8) = texel(x, y) };
        }
    }
    let id = ImageDesc::tex2d(vk::Format::R8_UNORM, W as u32, H as u32, 1, true);
    let mut t = desc.image(&id, tex).unwrap();
    lgx_vk::desc::set_linear_pitch(&mut t, (PITCH) as u32);
    let o = desc.buffer(out, 64 * 4, BufferKind::Storage);
    unsafe {
        std::ptr::copy_nonoverlapping(t.as_ptr(), table as *mut u8, 32);
        std::ptr::copy_nonoverlapping(o.as_ptr(), (table + 0x30) as *mut u8, 16);
    }
    let mut ud = [0u32; 15];
    ud[0] = table as u32;
    let c = sub.begin().unwrap();
    unsafe { dev.raw.cmd_bind_pipeline(c.cb, pipe.bind_point, pipe.raw) };
    user_data(&dev.raw, c.cb, pipe.layout, pipe.push_stages, &ud);
    unsafe { dev.raw.cmd_dispatch(c.cb, 1, 1, 1) };
    sub.submit_wait(c).unwrap();
    let bad: Vec<_> = (0..64u64)
        .filter_map(|t| {
            let (x, y) = (t * 29 % W, t * 17 % H);
            let got = unsafe { *((out + 4 * t) as *const f32) };
            let want = f32::from(texel(x, y)) / 255.0;
            ((got - want).abs() > 1e-3).then_some((t, x, y, got, want))
        })
        .collect();
    p.destroy(pipe);
    mem.release(base).unwrap();
    unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
    assert!(bad.is_empty(), "texels read wrong (t, x, y, got, want): {:?}", &bad[..bad.len().min(6)]);
}
