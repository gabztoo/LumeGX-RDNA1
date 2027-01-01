//! lgx-isa lowers image_gather4_l_o (not on gfx12) into image_get_resinfo + coordinate offsets + image_gather4_l.
//! On the card, at LOD 0, that sequence must gather the same texels as gfx12's own image_gather4_lz_o.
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
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};

/// Thread t: coordinates at texel (t % 8, t / 8) of a 64x64 texture, offsets (t % 8 - 4, (t / 8) % 4 - 2).
/// v[8:11] from image_gather4_lz_o, v[12:15] from lgx-isa's lowering of image_gather4_l_o (the lowered words as
/// lower.rs emits them), both stored per thread.
fn program(ud: u8) -> String {
    format!(
        "s_mov_b32 s20, s{ud}
        s_mov_b32 s21, 0
        s_load_b256 s[8:15], s[20:21], 0x0
        s_load_b128 s[16:19], s[20:21], 0x20
        s_load_b128 s[24:27], s[20:21], 0x30
        v_and_b32 v1, 0x3ff, v0
        v_and_b32 v2, 7, v1
        v_lshrrev_b32 v3, 3, v1
        v_cvt_f32_u32 v2, v2
        v_cvt_f32_u32 v3, v3
        v_add_f32 v2, 0.5, v2
        v_add_f32 v3, 0.5, v3
        v_mul_f32 v2, 0x3c800000, v2
        v_mul_f32 v3, 0x3c800000, v3
        v_and_b32 v4, 7, v1
        v_subrev_nc_u32 v4, 4, v4
        v_bfe_u32 v5, v1, 3, 2
        v_subrev_nc_u32 v5, 2, v5
        v_and_b32 v4, 63, v4
        v_and_b32 v5, 63, v5
        v_lshl_or_b32 v6, v5, 8, v4
        v_mov_b32 v7, 0
        s_wait_kmcnt 0x0
        image_gather4_lz_o v[8:11], [v6, v2, v3], s[8:15], s[16:19] dmask:0x1 dim:SQ_RSRC_IMG_2D
        v_rndne_f32 v34, v7
        v_cvt_u32_f32 v34, v34
        image_get_resinfo v[35:36], v34, s[8:15] dmask:0x3 dim:SQ_RSRC_IMG_2D
        s_wait_loadcnt 0x0
        v_cvt_f32_u32 v35, v35
        v_rcp_f32 v35, v35
        v_bfe_i32 v37, v6, 0, 6
        v_cvt_f32_i32 v37, v37
        s_wait_alu depctr_va_vdst(0)
        v_fma_f32 v37, v37, v35, v2
        v_cvt_f32_u32 v36, v36
        v_rcp_f32 v36, v36
        v_bfe_i32 v38, v6, 8, 6
        v_cvt_f32_i32 v38, v38
        s_wait_alu depctr_va_vdst(0)
        v_fma_f32 v38, v38, v36, v3
        image_gather4_l v[12:15], [v37, v38, v7], s[8:15], s[16:19] dmask:0x1 dim:SQ_RSRC_IMG_2D
        s_wait_samplecnt 0x0
        v_lshlrev_b32 v20, 5, v1
        buffer_store_b128 v[8:11], v20, s[24:27], null offen
        buffer_store_b128 v[12:15], v20, s[24:27], null offen offset:16
        s_endpgm"
    )
}

#[test]
fn gather4_l_o_lowering_matches_lz_o() {
    let Some(dev) = Device::shared() else { return };
    if common::assemble("gather-probe", "s_endpgm").is_none() {
        return println!("no llc: skipped");
    }
    let mem = TitleMemory::new(&dev).unwrap();
    let sub = Arc::new(Submitter::new(&dev).unwrap());
    let desc = Descriptors::new(&dev);
    let p = Pipelines::new(&dev, None, 0);
    let carrier = p.carrier(&CarrierKey { set: StageSet::Compute, iface: Interface { push_dwords: 15, ..Default::default() }, state: None }).unwrap();
    let f = carrier.frame(Stage::Compute).unwrap();
    let code = common::assemble("gather", &program(f.user_sgprs[0])).unwrap();
    let pipe = p.make_pipeline(&carrier, &[(Stage::Compute, &Translated { code, sgprs: 32, vgprs: 40, ..Default::default() })]).unwrap();

    let base = 0x7700_0000u64;
    let p0 = unsafe { VirtualAlloc(base as *const std::ffi::c_void, 4 << 20, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
    assert_eq!(p0 as u64, base);
    mem.reserve(base, 4 << 20, Placement::Host).unwrap();
    mem.commit(base, 4 << 20).unwrap();
    let (table, out, tex) = (base + 0x1000, base + 0x2000, base + 0x1_0000);
    for y in 0..64u64 {
        for x in 0..64u64 {
            unsafe { *((tex + y * 256 + x * 4) as *mut f32) = (y * 64 + x) as f32 };
        }
    }
    let t = desc.image(&ImageDesc::tex2d(vk::Format::R32_SFLOAT, 64, 64, 1, true), tex).unwrap();
    let s = desc
        .sampler(&vk::SamplerCreateInfo::default().mag_filter(vk::Filter::NEAREST).min_filter(vk::Filter::NEAREST).address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE).address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE))
        .unwrap();
    let o = desc.buffer(out, 64 * 32, BufferKind::Storage);
    unsafe {
        std::ptr::copy_nonoverlapping(t.as_ptr(), table as *mut u8, 32);
        std::ptr::copy_nonoverlapping(s.as_ptr(), (table + 0x20) as *mut u8, 16);
        std::ptr::copy_nonoverlapping(o.as_ptr(), (table + 0x30) as *mut u8, 16);
    }
    let mut ud = [0u32; 15];
    ud[0] = table as u32;
    let c = sub.begin().unwrap();
    unsafe { dev.raw.cmd_bind_pipeline(c.cb, pipe.bind_point, pipe.raw) };
    user_data(&dev.raw, c.cb, pipe.layout, pipe.push_stages, &ud);
    unsafe { dev.raw.cmd_dispatch(c.cb, 1, 1, 1) };
    sub.submit_wait(c).unwrap();
    let got: Vec<[f32; 8]> = (0..64).map(|i| std::array::from_fn(|k| unsafe { *((out + 32 * i + 4 * k as u64) as *const f32) })).collect();
    println!("t0 {:?}\nt13 {:?}\nt63 {:?}", got[0], got[13], got[63]);
    let differ = got.iter().filter(|g| g[..4] != g[4..]).count();
    let distinct: std::collections::HashSet<u32> = got.iter().map(|g| g[0].to_bits()).collect();
    p.destroy(pipe);
    mem.release(base).unwrap();
    assert!(distinct.len() > 16, "the gathers vary with the offsets");
    assert_eq!(differ, 0, "threads where the lowering gathers other texels");
}
