//! Buffer V# semantics on the card that the port relies on: structured (idxen) loads through a card-native storage
//! V# with the stride patched in, and typed vertex V#s. Skips without a Vulkan device or llc.

mod common;

use ash::vk;
use lgx_isa::Translated;
use lgx_vk::Device;
use lgx_vk::desc::{BufferKind, Descriptors, dword};
use lgx_vk::frame::Stage;
use lgx_vk::mem::{Placement, TitleMemory};
use lgx_vk::pipeline::{CarrierKey, Interface, Pipelines, StageSet};
use lgx_vk::submit::{Submitter, user_data};
use std::sync::Arc;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};

fn title_block(at: u64, len: u64) -> *mut u8 {
    let p = unsafe { VirtualAlloc(at as *const std::ffi::c_void, len as usize, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
    assert_eq!(p as u64, at, "title VA {at:#x} not free");
    p.cast()
}

/// 64 threads: thread t loads dwords 0 and 1 of element t through the V# at table+0 (`op`, idxen) and stores them
/// at out[2t], out[2t+1] through the raw V# at table+16.
fn program(table_sgpr: u8, op: &str, second: bool) -> String {
    let second = if second { format!("{op} v4, v1, s[8:11], null idxen offset:4") } else { String::new() };
    format!(
        "s_mov_b32 s20, s{table_sgpr}
        s_mov_b32 s21, 0
        s_load_b256 s[8:15], s[20:21], 0x0
        v_and_b32 v1, 0x3ff, v0
        v_lshlrev_b32 v2, 3, v1
        s_wait_kmcnt 0x0
        {op} v3, v1, s[8:11], null idxen
        {second}
        s_wait_loadcnt 0x0
        buffer_store_b64 v[3:4], v2, s[12:15], null offen
        s_endpgm"
    )
}

struct Rig {
    dev: Arc<Device>,
    mem: Arc<TitleMemory>,
    sub: Arc<Submitter>,
    desc: Descriptors,
    p: Pipelines,
    base: u64,
}

impl Rig {
    fn new(base: u64) -> Option<Rig> {
        let dev = Device::shared()?;
        common::assemble("vsharp-probe", "s_endpgm")?;
        let mem = TitleMemory::new(&dev).unwrap();
        let sub = Arc::new(Submitter::new(&dev).unwrap());
        let desc = Descriptors::new(&dev);
        let p = Pipelines::new(&dev, None, 0);
        title_block(base, 4 << 20);
        mem.reserve(base, 4 << 20, Placement::Host).unwrap();
        mem.commit(base, 4 << 20).unwrap();
        Some(Rig { dev, mem, sub, desc, p, base })
    }

    /// Runs `asm` with the V# `v` at table+0; the 64 (dword0, dword1) pairs it stored.
    fn run(&self, tag: &str, asm_for: impl Fn(u8) -> String, v: [u8; 16]) -> Vec<[u32; 2]> {
        let carrier = self.p.carrier(&CarrierKey { set: StageSet::Compute, iface: Interface { push_dwords: 15, ..Default::default() }, state: None }).unwrap();
        let f = carrier.frame(Stage::Compute).unwrap();
        let code = common::assemble(tag, &asm_for(f.user_sgprs[0])).unwrap();
        let t = Translated { code, sgprs: 32, vgprs: 8, ..Default::default() };
        let pipe = self.p.make_pipeline(&carrier, &[(Stage::Compute, &t)]).unwrap();
        let (table, out) = (self.base + 0x1000, self.base + 0x2000);
        let ov = self.desc.buffer(out, 64 * 8, BufferKind::Storage);
        unsafe {
            std::ptr::copy_nonoverlapping(v.as_ptr(), table as *mut u8, 16);
            std::ptr::copy_nonoverlapping(ov.as_ptr(), (table + 16) as *mut u8, 16);
            for i in 0..128 {
                *(out as *mut u32).add(i) = 0xDEAD_BEEF;
            }
        }
        let mut ud = [0u32; 15];
        ud[0] = table as u32;
        let c = self.sub.begin().unwrap();
        unsafe { self.dev.raw.cmd_bind_pipeline(c.cb, pipe.bind_point, pipe.raw) };
        user_data(&self.dev.raw, c.cb, pipe.layout, pipe.push_stages, &ud);
        unsafe { self.dev.raw.cmd_dispatch(c.cb, 1, 1, 1) };
        self.sub.submit_wait(c).unwrap();
        self.p.destroy(pipe);
        (0..64).map(|i| unsafe { [*(out as *const u32).add(2 * i), *(out as *const u32).add(2 * i + 1)] }).collect()
    }

    /// The data buffer: 64 elements of 8 bytes, element e = (0x1000 + e, 0x2000 + e).
    fn fill(&self) -> u64 {
        let data = self.base + 0x1_0000;
        for e in 0..64u32 {
            unsafe {
                *(data as *mut u32).add(2 * e as usize) = 0x1000 + e;
                *(data as *mut u32).add(2 * e as usize + 1) = 0x2000 + e;
            }
        }
        data
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.mem.release(self.base).unwrap();
    }
}

fn set(v: &mut [u8; 16], word: usize, val: u32) {
    v[word * 4..word * 4 + 4].copy_from_slice(&val.to_le_bytes());
}

/// How many leading threads read their element, and whether all the rest read 0 (both dwords).
fn summary(got: &[[u32; 2]]) -> (usize, bool) {
    let n = (0..64).take_while(|&e| got[e] == [0x1000 + e as u32, 0x2000 + e as u32]).count();
    (n, got[n..].iter().all(|g| *g == [0, 0]))
}

/// Structured loads through the driver's storage V# with stride 8 patched into word 1 bits 16-29: for each
/// OOB_SELECT (word 3 bits 28-29) and NUM_RECORDS as 10 elements or 80 / 76 bytes, which threads read in bounds.
#[test]
fn structured_storage_vsharp() {
    let Some(r) = Rig::new(0x7400_0000) else { return println!("no device or llc: skipped") };
    let data = r.fill();
    let drv = r.desc.buffer(data, 80, BufferKind::Storage);
    println!("driver storage V#: {:08x} {:08x} {:08x} {:08x}", dword(&drv, 0), dword(&drv, 1), dword(&drv, 2), dword(&drv, 3));
    let drvu = r.desc.buffer(data, 80, BufferKind::Uniform);
    println!("driver uniform V#: {:08x} {:08x} {:08x} {:08x}", dword(&drvu, 0), dword(&drvu, 1), dword(&drvu, 2), dword(&drvu, 3));
    let mut table = Vec::new();
    for oob in 0..4u32 {
        for records in [10u32, 80, 76] {
            let mut v = drv;
            set(&mut v, 1, dword(&drv, 1) & !(0x3FFF << 16) | 8 << 16);
            set(&mut v, 2, records);
            set(&mut v, 3, dword(&drv, 3) & !(3 << 28) | oob << 28);
            let got = r.run("vsharp-s", |s| program(s, "buffer_load_b32", true), v);
            let (n, zero) = summary(&got);
            println!("OOB_SELECT {oob} NUM_RECORDS {records:3}: {n:2} elements read, rest zero: {zero}  (t9 {:x?}, t10 {:x?})", got[9], got[10]);
            table.push((oob, records, n, zero));
        }
    }
    // D3D structured semantics (index >= NumElements reads 0) need NUM_RECORDS in elements and OOB_SELECT 0 or 1;
    // the driver's V# (bytes, OOB_SELECT 3) bounds nothing for idxen loads.
    for oob in [0, 1] {
        assert!(table.iter().any(|t| *t == (oob, 10, 10, true)), "OOB_SELECT {oob} with NUM_RECORDS in elements");
    }
    // Raw (ByteAddressBuffer) loads through the driver's V#: byte bounds.
    let got = r.run("vsharp-raw", |s| program(s, "buffer_load_b32", true).replace("v1, s[8:11], null idxen", "v2, s[8:11], null offen"), drv);
    println!("raw offen through the driver V# (80 bytes): {:?}", summary(&got));
    assert_eq!(summary(&got), (10, true), "raw loads, driver V#");
    // The writer for the port.
    let got = r.run("vsharp-w", |s| program(s, "buffer_load_b32", true), r.desc.structured(data, 8, 10, BufferKind::Storage));
    assert_eq!(summary(&got), (10, true), "Descriptors::structured");
    let got = r.run("vsharp-wu", |s| program(s, "buffer_load_b32", true), r.desc.structured(data, 8, 7, BufferKind::Uniform));
    assert_eq!(summary(&got), (7, true), "Descriptors::structured, uniform");
}

/// Typed vertex V#s (the inlined fetch): buffer_load_format_x idxen through the driver's texel V# of 10 R32_UINT
/// elements; NUM_RECORDS counts elements.
#[test]
fn typed_vertex_vsharp() {
    let Some(r) = Rig::new(0x7500_0000) else { return println!("no device or llc: skipped") };
    let data = r.fill();
    // Stride 8 (one vertex = the pair), 10 vertices, format R32_UINT: the x of each vertex.
    let drv = r.desc.texel(data, 80, vk::Format::R32G32_UINT, false);
    println!("driver texel V#: {:08x} {:08x} {:08x} {:08x}", dword(&drv, 0), dword(&drv, 1), dword(&drv, 2), dword(&drv, 3));
    let got = r.run("vsharp-t", |s| program(s, "buffer_load_format_xy", false).replace("v3, v1", "v[3:4], v1"), drv);
    let (n, zero) = summary(&got);
    println!("typed R32G32_UINT, 80 bytes: {n} vertices read, rest zero {zero}  (t9 {:x?}, t10 {:x?})", got[9], got[10]);
    assert!(n == 10 && zero);
    // The same V# with NUM_RECORDS = 5: counts vertices, not bytes.
    let mut v = drv;
    set(&mut v, 2, 5);
    let got = r.run("vsharp-t5", |s| program(s, "buffer_load_format_xy", false).replace("v3, v1", "v[3:4], v1"), v);
    let (n, zero) = summary(&got);
    println!("typed, NUM_RECORDS 5: {n} vertices read, rest zero {zero}");
    assert!(n == 5 && zero);
}

/// Constant views as `Descriptors::structured` (stride 16, NUM_RECORDS in elements): what scalar loads
/// (s_buffer_load at a byte offset) and raw vector loads (offen) read through them, against the driver's byte V#.
/// Thread t of 64 stores (scalar load at 4t, offen load at 4t) of a 128-byte constant view (32 dwords).
#[test]
fn constant_view_scalar_and_raw_loads() {
    let Some(r) = Rig::new(0x7800_0000) else { return println!("no device or llc: skipped") };
    let data = r.base + 0x1_0000;
    for i in 0..64u32 {
        unsafe { *(data as *mut u32).add(i as usize) = 0x100 + i };
    }
    let asm = |s: u8| {
        let mut a = format!(
            "s_mov_b32 s20, s{s}
            s_mov_b32 s21, 0
            s_load_b256 s[8:15], s[20:21], 0x0
            v_and_b32 v1, 0x3ff, v0
            v_lshlrev_b32 v2, 3, v1
            v_lshlrev_b32 v5, 2, v1
            v_mov_b32 v3, 0
            s_wait_kmcnt 0x0
            buffer_load_b32 v4, v5, s[8:11], null offen
            s_mov_b32 s22, 0
            "
        );
        // scalar loads at each dword offset, kept by the lane whose index matches
        for k in 0..64 {
            a += &format!("s_buffer_load_b32 s23, s[8:11], 0x{:x}\n s_wait_kmcnt 0x0\n v_cmp_eq_u32 vcc, {k}, v1\n v_cndmask_b32 v3, v3, s23, vcc\n", 4 * k);
        }
        a += "s_wait_loadcnt 0x0\n buffer_store_b64 v[3:4], v2, s[12:15], null offen\n s_endpgm";
        a
    };
    let lead = |got: &[[u32; 2]], col: usize| (0..64).take_while(|&k| got[k][col] == 0x100 + k as u32).count();
    let rest_zero = |got: &[[u32; 2]], col: usize, n: usize| got[n..].iter().all(|g| g[col] == 0);
    let mut oob1 = r.desc.structured(data, 16, 8, BufferKind::Uniform);
    let w3 = dword(&oob1, 3) | 1 << 28;
    set(&mut oob1, 3, w3);
    for (name, v) in [("driver uniform 128 B", r.desc.buffer(data, 128, BufferKind::Uniform)), ("structured 16 x 8", r.desc.structured(data, 16, 8, BufferKind::Uniform)), ("structured 16 x 8, OOB_SELECT 1", oob1)] {
        let got = r.run("vsharp-cbv", asm, v);
        let (s, o) = (lead(&got, 0), lead(&got, 1));
        println!("{name}: scalar {s} dwords read (rest zero {}), offen {o} dwords read (rest zero {})", rest_zero(&got, 0, s), rest_zero(&got, 1, o));
        if name.ends_with("OOB_SELECT 1") {
            assert!(s == 32 && rest_zero(&got, 0, s) && o >= 32, "constant view with OOB_SELECT 1");
        }
    }
    let got = r.run("vsharp-cbv", asm, r.desc.structured(data, 16, 8, BufferKind::Uniform));
    assert!(lead(&got, 0) == 32 && rest_zero(&got, 0, 32) && lead(&got, 1) >= 32, "Descriptors::structured as a constant view");
}
