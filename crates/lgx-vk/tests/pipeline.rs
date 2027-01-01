//! Carriers, frames and pipelines from translated code on the card (skip without a Vulkan device). The translated
//! programs are the probe's hand translations of title programs, assembled with LLVM (lgx-isa stands in later).

mod common;

use ash::vk;
use lgx_vk::HostBuffer;
use lgx_vk::desc::{BufferKind, Descriptors, FormatTable, ImageDesc};
use lgx_vk::frame::{Stage, Translated};
use lgx_vk::mem::{Placement, TitleMemory};
use lgx_vk::pipeline::{Blend, CarrierKey, GraphicsState, Interface, Pipelines, StageSet, edit_binary};
use lgx_vk::submit::{Submitter, image_barrier, user_data};
use lgx_vk::Device;
use std::sync::Arc;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};

fn title_block(at: u64, len: u64) -> *mut u8 {
    let p = unsafe { VirtualAlloc(at as *const std::ffi::c_void, len as usize, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
    assert_eq!(p as u64, at, "title VA {at:#x} not free");
    p.cast()
}

fn cs_key(n: u8) -> CarrierKey {
    CarrierKey { set: StageSet::Compute, iface: Interface { push_dwords: n, ..Default::default() }, state: None }
}

fn ui_key() -> CarrierKey {
    CarrierKey {
        set: StageSet::VsPs,
        iface: Interface { push_dwords: 5, attributes: 1, ..Default::default() },
        state: Some(GraphicsState::simple(vk::Format::R8G8B8A8_UNORM, Blend::OPAQUE)),
    }
}

#[test]
fn carrier_frames() {
    let Some(dev) = Device::shared() else { return };
    let p = Pipelines::new(&dev, None, 0x7F_FFF0_0000);
    let cs = p.carrier(&cs_key(3)).unwrap();
    let f = cs.frame(Stage::Compute).unwrap();
    println!("CS frame: {:?} wave64 {} user {:?} sys {:?} sgprs {} vgprs {}", f.stage, f.wave64, f.user_sgprs, f.sys, f.sgprs, f.vgprs);
    if let Some(d) = &f.template.disasm {
        d.lines().filter(|l| !l.trim().is_empty()).take(30).for_each(|l| println!("    {l}"));
    }
    assert!(f.wave64);
    assert_eq!(f.user_sgprs.len(), 3);
    let ui = p.carrier(&ui_key()).unwrap();
    let (vs, ps) = (ui.frame(Stage::Vertex).unwrap(), ui.frame(Stage::Pixel).unwrap());
    println!("VS: user {:?} sys {:?}\nPS: user {:?} sys {:?}", vs.user_sgprs, vs.sys, ps.user_sgprs, ps.sys);
    assert_eq!(vs.user_sgprs, [9, 10, 11, 12, 13], "as the probe's carrier");
    assert_eq!(ps.user_sgprs, [1, 2, 3, 4, 5]);
    assert_eq!((vs.sys.global_table, vs.sys.base_vertex, ps.sys.prim_mask, ps.sys.persp_center), (Some(8), Some(14), Some(6), Some(0)));
    // how many user data dwords stay in SGPRs
    for n in [12u8, 13, 14, 15, 16, 24, 28, 32] {
        let r = p.carrier(&cs_key(n));
        let g = p.carrier(&CarrierKey { iface: Interface { push_dwords: n, attributes: 1, ..Default::default() }, ..ui_key() });
        println!("push dwords {n}: compute {} graphics {}", r.as_ref().map(|_| "ok".to_string()).unwrap_or_else(|e| e.to_string().chars().take(60).collect()), g.as_ref().map(|_| "ok".to_string()).unwrap_or_else(|e| e.to_string()));
    }
    // the census's 5-target pass (sRGB + 4 RGBA8, alpha blend on the first)
    let mut five = GraphicsState::simple(vk::Format::R8G8B8A8_SRGB, Blend::ALPHA);
    five.targets.extend([(vk::Format::R8G8B8A8_UNORM, Blend::OPAQUE); 4]);
    let c5 = p.carrier(&CarrierKey { state: Some(five), ..ui_key() }).unwrap();
    assert_eq!(c5.frames.len(), 2);
    if dev.caps.mesh_shader {
        let m = p.carrier(&CarrierKey { set: StageSet::MeshPs, iface: Interface { push_dwords: 4, attributes: 1, local_size: [64, 64, 32], wave64: true, ..Default::default() }, ..ui_key() });
        match m {
            Ok(m) => println!("mesh: user {:?} sys {:?}", m.frames[0].user_sgprs, m.frames[0].sys),
            Err(e) => println!("mesh carrier: {e}"),
        }
    }
}

/// Passes without colour targets: a pixel stage that stores keeps every push constant in a register and is run for its
/// stores alone; a depth-only pass with no pixel program has a carrier too.
#[test]
fn carriers_without_colour_targets() {
    let Some(dev) = Device::shared() else { return };
    let p = Pipelines::new(&dev, None, 0x7F_FFF0_0000);
    let state = GraphicsState { targets: Vec::new(), ..GraphicsState::simple(vk::Format::UNDEFINED, Blend::OPAQUE) };
    let key = |ps_stores, ps_early, depth_format| CarrierKey {
        iface: Interface { push_dwords: 28, attributes: 1, ps_stores, ps_early, ..Default::default() },
        state: Some(GraphicsState { depth_format, depth_test: depth_format != vk::Format::UNDEFINED, ..state.clone() }),
        ..ui_key()
    };
    // Late depth is run for hidden pixels too; early depth for the visible ones, though they write no target.
    for (depth, early, bit) in [(vk::Format::UNDEFINED, false, ".exec_on_hier_fail"), (vk::Format::D16_UNORM, false, ".exec_on_hier_fail"), (vk::Format::D16_UNORM, true, ".exec_on_noop")] {
        let c = p.carrier(&key(true, early, depth)).unwrap();
        assert_eq!(c.frame(Stage::Pixel).unwrap().user_sgprs.len(), 28);
        let m = lgx_vk::elf::Elf::parse(&c.elf).unwrap().metadata().unwrap();
        let on = m.at(&["amdpal.pipelines", "0", ".graphics_registers", ".db_shader_control", bit]);
        assert!(matches!(on, Some(lgx_vk::elf::Value::Bool(true))), "{bit}, early {early}: {on:?}");
    }
    let c = p.carrier(&key(false, false, vk::Format::D16_UNORM)).unwrap();
    assert!(c.frame(Stage::Pixel).unwrap().user_sgprs.is_empty());
    assert_eq!(c.frame(Stage::Vertex).unwrap().user_sgprs.len(), 28);
}

#[test]
fn carriers_come_back_from_disk() {
    let Some(dev) = Device::shared() else { return };
    let dir = std::env::temp_dir().join(format!("lgx-vk-carriers-{}", std::process::id()));
    let a = Pipelines::new(&dev, Some(dir.clone()), 0x7F_FFF0_0000);
    let t = std::time::Instant::now();
    let ca = a.carrier(&ui_key()).unwrap();
    let cold = t.elapsed();
    let b = Pipelines::new(&dev, Some(dir.clone()), 0x7F_FFF0_0000);
    let t = std::time::Instant::now();
    let cb = b.carrier(&ui_key()).unwrap();
    let warm = t.elapsed();
    println!("carrier cold {cold:?}, from disk {warm:?}");
    assert_eq!(ca.elf, cb.elf);
    assert_eq!(ca.frames.iter().map(|f| (&f.user_sgprs, &f.sys)).collect::<Vec<_>>(), cb.frames.iter().map(|f| (&f.user_sgprs, &f.sys)).collect::<Vec<_>>());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn binary_edit_round_trips() {
    let Some(dev) = Device::shared() else { return };
    let p = Pipelines::new(&dev, None, 0);
    let c = p.carrier(&ui_key()).unwrap();
    let (vs, ps) = (c.frame(Stage::Vertex).unwrap(), c.frame(Stage::Pixel).unwrap());
    let tv = Translated { code: vs.template.code.clone(), sgprs: 100, vgprs: 200, ..Default::default() };
    let tp = Translated { code: ps.template.code.clone(), sgprs: 10, vgprs: 4, ..Default::default() };
    let data = edit_binary(&c.elf, &[(Stage::Vertex, &tv), (Stage::Pixel, &tp)]).unwrap();
    let e = lgx_vk::elf::Elf::parse(&data).unwrap();
    let m = e.metadata().unwrap();
    let hw = |k: &str, f: &str| m.at(&["amdpal.pipelines", "0", ".hardware_stages", k, f]).unwrap().as_u64().unwrap();
    assert_eq!((hw(".gs", ".vgpr_count"), hw(".gs", ".sgpr_count")), (200, 100), "raised past the msgpack fixint range");
    assert_eq!(hw(".ps", ".vgpr_count"), ps.vgprs as u64, "never lowered");
    assert!(e.code("_amdgpu_gs_main").unwrap().starts_with(&vs.template.code));
    // the carrier's own code through make_pipeline makes a pipeline
    let pl = p.make_pipeline(&c, &[(Stage::Vertex, &tv), (Stage::Pixel, &tp)]).unwrap();
    p.destroy(pl);
}

/// ClearLuminanceFromHDRBinkCS (console 8d76311a) in gfx1201: the console GFX10 V# from title memory, FORMAT
/// remapped through the table (`remap`), stores through it (V `RESULTS-mvt.txt`).
fn clear_luminance(table: u8, fmt: u8, remap: bool) -> String {
    let fix = if remap {
        format!(
            "s_bfe_u32 s12, s11, 0x7000c
            s_lshl_b32 s12, s12, 2
            s_add_co_u32 s14, s{fmt}, s12
            s_mov_b32 s15, 0
            s_load_b32 s13, s[14:15], 0x0
            s_and_b32 s11, s11, 0xfef80fff
            s_wait_kmcnt 0x0
            s_lshl_b32 s13, s13, 12
            s_or_b32 s11, s11, s13"
        )
    } else {
        String::new()
    };
    format!(
        "s_mov_b32 s4, s{table}
        s_mov_b32 s5, 0
        s_load_b128 s[8:11], s[4:5], 0x0
        s_wait_kmcnt 0x0
        {fix}
        v_mov_b32 v0, 0
        v_mov_b32 v1, 0
        v_mov_b32 v2, 0
        v_mov_b32 v3, 0
        v_mov_b32 v4, 1
        buffer_store_format_xyzw v[0:3], off, s[8:11], null
        buffer_store_format_xyzw v[0:3], v4, s[8:11], null idxen
        v_mov_b32 v4, 3
        buffer_store_format_xyzw v[0:3], v4, s[8:11], null idxen
        v_mov_b32 v0, -1
        v_mov_b32 v1, -1
        v_mov_b32 v2, -1
        v_mov_b32 v3, -1
        v_mov_b32 v4, 2
        buffer_store_format_xyzw v[0:3], v4, s[8:11], null idxen
        s_endpgm"
    )
}

#[test]
fn compute_clear_luminance_from_translated_code() {
    let Some(dev) = Device::shared() else { return };
    let mem = TitleMemory::new(&dev).unwrap();
    let sub = Arc::new(Submitter::new(&dev).unwrap());
    let desc = Descriptors::new(&dev);
    let ftable = FormatTable::values(&desc);
    let p = Pipelines::new(&dev, None, 0);
    let carrier = p.carrier(&cs_key(3)).unwrap();
    let f = carrier.frame(Stage::Compute).unwrap();
    let (s_table, s_fmt) = (f.user_sgprs[0], f.user_sgprs[1]);
    let Some(_) = common::assemble("probe", "s_endpgm") else { return println!("no llc: skipped") };

    // title memory below 4 GiB (the program builds 32-bit addresses), the card reading it in place
    let base = 0x7000_0000u64;
    let host = title_block(base, 4 << 20);
    mem.reserve(base, 4 << 20, Placement::Host).unwrap();
    mem.commit(base, 4 << 20).unwrap();
    let remap_at = base + 0x3000;
    for (i, v) in ftable.iter().enumerate() {
        unsafe { *(remap_at as *mut u32).add(i) = *v };
    }
    let (table, out) = (base + 0x1000, base + 0x2000);
    for (label, fmt10, remap, want) in [
        ("32_32_32_32_UINT remapped", 75u32, true, [[0u32; 4], [0; 4], [!0; 4], [0xDEAD_BEEF; 4]]),
        ("8_8_8_8_UNORM remapped", 56, true, [[0, 0xDEAD_BEEF, 0xDEAD_BEEF, 0xDEAD_BEEF], [0, 0xDEAD_BEEF, 0xDEAD_BEEF, 0xDEAD_BEEF], [!0, 0xDEAD_BEEF, 0xDEAD_BEEF, 0xDEAD_BEEF], [0xDEAD_BEEF; 4]]),
    ] {
        let code = common::assemble("cl", &clear_luminance(s_table, s_fmt, remap)).unwrap();
        let t = Translated { code, sgprs: 24, vgprs: 8, ..Default::default() };
        let pipe = p.make_pipeline(&carrier, &[(Stage::Compute, &t)]).unwrap();
        let tw = table as *mut u32;
        unsafe {
            *tw = out as u32;
            *tw.add(1) = (out >> 32) as u32 | (16 << 16);
            *tw.add(2) = 3;
            *tw.add(3) = 0xfac | (fmt10 << 12) | (1 << 24) | (1 << 28);
            for i in 0..20 {
                *(out as *mut u32).add(i) = 0xDEAD_BEEF;
            }
        }
        let c = sub.begin().unwrap();
        unsafe { dev.raw.cmd_bind_pipeline(c.cb, pipe.bind_point, pipe.raw) };
        user_data(&dev.raw, c.cb, pipe.layout, pipe.push_stages, &[table as u32, remap_at as u32, 0]);
        unsafe { dev.raw.cmd_dispatch(c.cb, 1, 1, 1) };
        sub.submit_wait(c).unwrap();
        let got: Vec<[u32; 4]> = (0..4).map(|e| std::array::from_fn(|k| unsafe { *(out as *const u32).add(e * 4 + k) })).collect();
        // 8888 stores write one dword per element at stride 16 with value 0 or ffffffff
        let want: Vec<[u32; 4]> = want.to_vec();
        if fmt10 == 56 {
            assert_eq!(got[0][0], 0, "{label}");
            assert_eq!(got[2][0], 0, "{label}: -1 is a NaN pattern, UNORM 0 (as the probe)");
            assert_eq!(got[3][0], 0xDEAD_BEEF, "{label}: out of bounds dropped");
            assert_eq!(got[0][1], 0xDEAD_BEEF, "{label}: one dword per element");
        } else {
            assert_eq!(got, want, "{label}");
        }
        println!("{label}: {got:x?}");
        p.destroy(pipe);
    }
    let _ = host;
    mem.release(base).unwrap();
}

/// VTexTG (console 19c6c5f9) in the frame of the UI carrier's NGG stage: console user data 8 (table) -> `vtab`,
/// the console's fetch shader inline (vertex buffer V# from the table at `vbuf`, index v3 + base vertex).
fn vtextg(f: &lgx_vk::frame::Frame) -> String {
    let (vtab, vbuf) = (f.user_sgprs[0], f.user_sgprs[1]);
    let bv = f.sys.base_vertex.unwrap();
    let gt = f.sys.global_table.unwrap();
    let ring = f.sys.attr_ring_offset.unwrap();
    let vi = f.sys.vertex_index.unwrap();
    let counts = f.sys.ngg_counts.unwrap();
    let wave = f.sys.ngg_wave_info.unwrap();
    format!(
        "s_mov_b64 exec, -1
    v_mbcnt_lo_u32_b32 v1, -1, 0
    s_lshr_b32 s0, s{wave}, 18
    s_and_b32 s0, s0, 0x3c0
    v_mbcnt_hi_u32_b32 v1, -1, v1
    v_add_nc_u32 v4, s0, v1
    s_bfe_u32 s0, s{counts}, 0x9000c
    v_cmp_gt_u32 vcc, s0, v4
    s_and_saveexec_b64 s[6:7], vcc
    s_cbranch_execz L_body_end
    s_mov_b32 s16, s{vbuf}
    s_mov_b32 s17, 0
    s_load_b128 s[20:23], s[16:17], 0x0
    v_add_nc_u32 v10, v{vi}, s{bv}
    s_mov_b32 s18, s{vtab}
    s_mov_b32 s19, 0
    s_load_b128 s[24:27], s[18:19], 0x20
    s_wait_kmcnt 0x0
    buffer_load_format_xy v[11:12], v10, s[20:23], null idxen
    s_buffer_load_b512 s[32:47], s[24:27], 0x0
    s_wait_loadcnt 0x0
    s_wait_kmcnt 0x0
    v_fma_f32 v6, s33, v12, s35
    v_fma_f32 v7, s37, v12, s39
    v_fma_f32 v16, s41, v12, s43
    v_fma_f32 v17, s45, v12, s47
    v_fmac_f32 v6, s32, v11
    v_fmac_f32 v7, s36, v11
    v_fmac_f32 v16, s40, v11
    v_fmac_f32 v17, s44, v11
    v_mov_b32 v18, 0
    v_mov_b32 v19, 1.0
L_body_end:
    s_or_b64 exec, exec, s[6:7]
    s_bfe_u32 s0, s{counts}, 0x90016
    s_mov_b64 s[2:3], exec
    v_cmpx_gt_u32 s0, v4
    s_cbranch_execz L_prim_end
    export prim, v0, off, off, off done
L_prim_end:
    s_wait_expcnt 0x0
    s_or_b64 exec, exec, s[2:3]
    s_and_saveexec_b64 s[0:1], vcc
    s_cbranch_execz L_end
    s_getpc_b64 s[0:1]
    s_sext_i32_i16 s1, s1
    s_lshl_b32 s4, s{ring}, 9
    s_mov_b32 s{gt1}, s1
    s_and_b32 s4, s4, 0xfffe00
    s_load_b128 s[0:3], s[{gt}:{gt1}], 0xb0
    export pos0, v6, v7, v18, v19 done
    s_wait_kmcnt 0x0
    buffer_store_b128 v[16:19], v4, s[0:3], s4 idxen th:TH_STORE_NT_WB scope:SCOPE_DEV
L_end:
    s_endpgm",
        gt1 = gt + 1
    )
}

/// FTexTG (console 046f9948): table (user data 8) -> `ftab`, sampler heap -> `samp`, sampler index -> `sidx`.
fn ftextg(f: &lgx_vk::frame::Frame) -> String {
    let (ftab, samp, sidx) = (f.user_sgprs[2], f.user_sgprs[3], f.user_sgprs[4]);
    let pm = f.sys.prim_mask.unwrap();
    let ij = f.sys.persp_center.unwrap();
    format!(
        "s_mov_b32 m0, s{pm}
    s_mov_b64 s[14:15], exec
    s_wqm_b64 exec, exec
    ds_param_load v2, attr0.x wait_va_vdst:15 wait_vm_vsrc:1
    ds_param_load v3, attr0.y wait_va_vdst:15 wait_vm_vsrc:1
    s_mov_b32 s16, s{ftab}
    s_mov_b32 s17, 0
    s_load_b256 s[20:27], s[16:17], 0x0
    s_lshl_b32 s18, s{sidx}, 4
    s_add_co_u32 s28, s{samp}, s18
    s_mov_b32 s29, 0
    s_load_b128 s[32:35], s[28:29], 0x0
    v_interp_p10_f32 v4, v2, v{i}, v2 wait_exp:1
    v_interp_p10_f32 v5, v3, v{i}, v3 wait_exp:0
    v_interp_p2_f32 v6, v2, v{j}, v4 wait_exp:7
    v_interp_p2_f32 v7, v3, v{j}, v5 wait_exp:7
    s_and_b64 exec, exec, s[14:15]
    s_wait_kmcnt 0x0
    image_sample v[8:11], [v6, v7], s[20:27], s[32:35] dmask:0xf dim:SQ_RSRC_IMG_2D
    s_wait_samplecnt 0x0
    v_cvt_pk_rtz_f16_f32 v0, v8, v9
    v_cvt_pk_rtz_f16_f32 v1, v10, v11
    export mrt0, v0, v1, off, off done
    s_endpgm",
        i = ij,
        j = ij + 1
    )
}

/// The title's UI pair draws one textured quad from title memory with card-native descriptors written by the
/// crate's writers: every one of 64x64 pixels exact (V `RESULTS-ui.txt` reproduced from the crate).
#[test]
fn ui_draw_from_translated_code() {
    let Some(dev) = Device::shared() else { return };
    let Some(_) = common::assemble("probe2", "s_endpgm") else { return println!("no llc: skipped") };
    const W: u32 = 64;
    let mem = TitleMemory::new(&dev).unwrap();
    let sub = Arc::new(Submitter::new(&dev).unwrap());
    let desc = Descriptors::new(&dev);
    let p = Pipelines::new(&dev, None, 0);
    let carrier = p.carrier(&ui_key()).unwrap();
    let (fv, fp) = (carrier.frame(Stage::Vertex).unwrap(), carrier.frame(Stage::Pixel).unwrap());
    let tv = Translated { code: common::assemble("vs", &vtextg(fv)).unwrap(), sgprs: 64, vgprs: 32, ..Default::default() };
    let tp = Translated { code: common::assemble("ps", &ftextg(fp)).unwrap(), sgprs: 64, vgprs: 32, ..Default::default() };
    let t = std::time::Instant::now();
    let pipe = p.make_pipeline(&carrier, &[(Stage::Vertex, &tv), (Stage::Pixel, &tp)]).unwrap();
    println!("pipeline from translated code in {:?}", t.elapsed());

    // title memory below 4 GiB, card reads it in place
    let base = 0x7100_0000u64;
    let _host = title_block(base, 4 << 20);
    mem.reserve(base, 4 << 20, Placement::Host).unwrap();
    mem.commit(base, 4 << 20).unwrap();
    let w32 = |a: u64, v: u32| unsafe { *(a as *mut u32) = v };
    let wf = |a: u64, v: f32| unsafe { *(a as *mut f32) = v };
    let put = |a: u64, b: &[u8]| unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), a as *mut u8, b.len()) };
    let (vtab, vbtab, ftab, sheap) = (base + 0x1000, base + 0x1100, base + 0x2000, base + 0x2100);
    let (consts, verts, tex) = (base + 0x1800, base + 0x1900, base + 0x1_0000);
    let c = [1.0 / 32.0, 0.0, 0.0, -1.0, 0.0, 1.0 / 32.0, 0.0, -1.0, 1.0 / 32.0, 0.0, 0.0, -0.5, 0.0, 1.0 / 32.0, 0.0, -0.5f32];
    for (i, v) in c.iter().enumerate() {
        wf(consts + 4 * i as u64, *v);
    }
    let quad = [(16.0, 16.0), (48.0, 16.0), (16.0, 48.0), (48.0, 16.0), (48.0, 48.0), (16.0, 48.0f32)];
    for (i, (x, y)) in quad.iter().enumerate() {
        wf(verts + 8 * i as u64, *x);
        wf(verts + 8 * i as u64 + 4, *y);
    }
    let texel = |x: u32, y: u32| (x * 4) | ((y * 4) << 8) | (if (x / 8 + y / 8).is_multiple_of(2) { 200 } else { 50 } << 16) | (255 << 24);
    for y in 0..64 {
        for x in 0..64 {
            w32(tex + (y * 256 + x * 4) as u64, texel(x, y));
        }
    }
    // the view-creation calls' descriptors: card-native, title addresses
    put(vtab + 0x20, &desc.buffer(consts, 64, BufferKind::Storage));
    put(vbtab, &desc.texel(verts, 6 * 8, vk::Format::R32G32_SFLOAT, false));
    put(ftab, &desc.image(&ImageDesc::tex2d(vk::Format::R8G8B8A8_UNORM, 64, 64, 1, true), tex).unwrap());
    let s = desc
        .sampler(&vk::SamplerCreateInfo::default().mag_filter(vk::Filter::NEAREST).min_filter(vk::Filter::NEAREST).address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE).address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE))
        .unwrap();
    let sidx = 3u32;
    put(sheap + 16 * sidx as u64, &s);

    // render target, draw, read back
    let d = &dev.raw;
    let (rt, rmem, rview) = unsafe {
        let rt = d
            .create_image(
                &vk::ImageCreateInfo::default()
                    .image_type(vk::ImageType::TYPE_2D)
                    .format(vk::Format::R8G8B8A8_UNORM)
                    .extent(vk::Extent3D { width: W, height: W, depth: 1 })
                    .mip_levels(1)
                    .array_layers(1)
                    .samples(vk::SampleCountFlags::TYPE_1)
                    .usage(vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC),
                None,
            )
            .unwrap();
        let req = d.get_image_memory_requirements(rt);
        let m = d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(dev.caps.vram_type), None).unwrap();
        d.bind_image_memory(rt, m, 0).unwrap();
        let range = vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 };
        let v = d.create_image_view(&vk::ImageViewCreateInfo::default().image(rt).view_type(vk::ImageViewType::TYPE_2D).format(vk::Format::R8G8B8A8_UNORM).subresource_range(range), None).unwrap();
        (rt, m, v)
    };
    let rb = HostBuffer::new(&dev, (W * W * 4) as u64, vk::BufferUsageFlags::TRANSFER_DST, false).unwrap();
    let cmd = sub.begin().unwrap();
    let cb = cmd.cb;
    image_barrier(d, cb, rt, vk::ImageAspectFlags::COLOR, (vk::ImageLayout::UNDEFINED, vk::PipelineStageFlags2::TOP_OF_PIPE, vk::AccessFlags2::NONE), (vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL, vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT, vk::AccessFlags2::COLOR_ATTACHMENT_WRITE));
    let att = [vk::RenderingAttachmentInfo::default()
        .image_view(rview)
        .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
        .load_op(vk::AttachmentLoadOp::CLEAR)
        .store_op(vk::AttachmentStoreOp::STORE)
        .clear_value(vk::ClearValue { color: vk::ClearColorValue { float32: [10.0 / 255.0, 20.0 / 255.0, 30.0 / 255.0, 40.0 / 255.0] } })];
    let area = vk::Rect2D { offset: vk::Offset2D::default(), extent: vk::Extent2D { width: W, height: W } };
    unsafe {
        d.cmd_begin_rendering(cb, &vk::RenderingInfo::default().render_area(area).layer_count(1).color_attachments(&att));
        d.cmd_bind_pipeline(cb, pipe.bind_point, pipe.raw);
        d.cmd_set_viewport(cb, 0, &[vk::Viewport { x: 0.0, y: 0.0, width: W as f32, height: W as f32, min_depth: 0.0, max_depth: 1.0 }]);
        d.cmd_set_scissor(cb, 0, &[area]);
        d.cmd_set_primitive_topology(cb, vk::PrimitiveTopology::TRIANGLE_LIST);
        user_data(d, cb, pipe.layout, pipe.push_stages, &[vtab as u32, vbtab as u32, ftab as u32, sheap as u32, sidx]);
        d.cmd_draw(cb, 6, 1, 0, 0);
        d.cmd_end_rendering(cb);
    }
    image_barrier(d, cb, rt, vk::ImageAspectFlags::COLOR, (vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL, vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT, vk::AccessFlags2::COLOR_ATTACHMENT_WRITE), (vk::ImageLayout::TRANSFER_SRC_OPTIMAL, vk::PipelineStageFlags2::COPY, vk::AccessFlags2::TRANSFER_READ));
    let region = [vk::BufferImageCopy::default()
        .image_subresource(vk::ImageSubresourceLayers { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, base_array_layer: 0, layer_count: 1 })
        .image_extent(vk::Extent3D { width: W, height: W, depth: 1 })];
    unsafe { d.cmd_copy_image_to_buffer(cb, rt, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, rb.buffer, &region) };
    sub.submit_wait(cmd).unwrap();
    let px = |x: u32, y: u32| unsafe { *(rb.ptr as *const u32).add((y * W + x) as usize) };
    let clear = 10 | (20 << 8) | (30 << 16) | (40 << 24);
    let mut bad = 0;
    for y in 0..W {
        for x in 0..W {
            let inside = (16..48).contains(&x) && (16..48).contains(&y);
            let want = if inside { texel(2 * (x - 16) + 1, 2 * (y - 16) + 1) } else { clear };
            if px(x, y) != want {
                if bad < 6 {
                    println!("pixel ({x},{y}) = {:08x}, want {want:08x}", px(x, y));
                }
                bad += 1;
            }
        }
    }
    println!("pixels matching: {} of {}", W * W - bad, W * W);
    assert_eq!(bad, 0);
    unsafe {
        d.destroy_image_view(rview, None);
        d.destroy_image(rt, None);
        d.free_memory(rmem, None);
    }
    p.destroy(pipe);
    mem.release(base).unwrap();
}
