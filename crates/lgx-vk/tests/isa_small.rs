//! End to end on the card: the title's own programs from its containers, translated by lgx-isa into real carrier
//! frames, made into pipelines by lgx-vk, run over title memory. Skips without a Vulkan device or the pipeline cache.

use larp_shader::dxbc::{Container, FourCC};
use larp_shader::native::{NativeProgram, native_programs};
use lgx_vk::desc::{BufferKind, Descriptors};
use lgx_vk::frame::Stage;
use lgx_vk::mem::{Placement, TitleMemory};
use lgx_vk::pipeline::{CarrierKey, Interface, Pipelines, StageSet};
use lgx_vk::submit::{Submitter, user_data};
use lgx_vk::Device;
use std::sync::Arc;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};

/// The program whose container's blake3 starts with `id` (16 hex), from the title's containers.
fn program(id: &str) -> Option<NativeProgram> {
    let path = std::path::Path::new(&std::env::var("LOCALAPPDATA").ok()?).join(r"larp\cache\pipelines\created-shaders.bin");
    let bytes = std::fs::read(path).ok()?;
    let mut rest = bytes.strip_prefix(b"VICPSHD1")?;
    while rest.len() >= 4 {
        let n = u32::from_le_bytes(rest[..4].try_into().unwrap()) as usize;
        let c = rest.get(4..4 + n)?;
        rest = &rest[4 + n..];
        if blake3::hash(c).to_hex().starts_with(id) {
            let cont = Container::parse(c).ok()?;
            return native_programs(cont.part(FourCC(*b"DXIL"))?.data).ok()?.into_iter().next();
        }
    }
    None
}

fn title_block(at: u64, len: u64) -> *mut u8 {
    let p = unsafe { VirtualAlloc(at as *const std::ffi::c_void, len as usize, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
    assert_eq!(p as u64, at, "title VA {at:#x} not free");
    p.cast()
}

/// CS_InitBatchCullDispatchArgs (console 4014644f, one thread): stores (0, 1, 1) through the V# its table at user
/// data 4 points to. Also a lane-dependent check: a 16-byte V# of R32_UINT with 64 slots behind the store would only
/// catch a single store, so the store goes to offset 0 and the other 63 slots must stay untouched.
#[test]
fn one_thread_wave64_program_in_a_64_lane_carrier() {
    let Some(dev) = Device::shared() else { return };
    let Some(prog) = program("24317e785c8688e3") else { return println!("no pipeline cache: skipped") };
    let threads = match &prog.io {
        larp_shader::native::StageIo::Cs(io) => io.threads,
        _ => panic!("compute"),
    };
    assert_eq!((prog.wave64, threads), (true, [1, 1, 1]));
    let mem = TitleMemory::new(&dev).unwrap();
    let sub = Arc::new(Submitter::new(&dev).unwrap());
    let desc = Descriptors::new(&dev);
    let p = Pipelines::new(&dev, None, 0);
    let carrier = p
        .carrier(&CarrierKey { set: StageSet::Compute, iface: Interface { push_dwords: 15, local_size: [64, 1, 1], wave64: true, ..Default::default() }, state: None })
        .unwrap();
    let f = carrier.frame(Stage::Compute).unwrap();
    assert!(f.wave64, "the 64x1x1 carrier is wave64");
    let t = lgx_isa::translate(&prog, f).unwrap();
    let pipe = p.make_pipeline(&carrier, &[(Stage::Compute, &t)]).unwrap();

    let base = 0x7600_0000u64;
    let _h = title_block(base, 4 << 20);
    mem.reserve(base, 4 << 20, Placement::Host).unwrap();
    mem.commit(base, 4 << 20).unwrap();
    let (table, out) = (base + 0x1000, base + 0x2000);
    let v = desc.buffer(out, 64 * 4, BufferKind::Storage);
    unsafe {
        std::ptr::copy_nonoverlapping(v.as_ptr(), table as *mut u8, v.len());
        for i in 0..64 {
            *(out as *mut u32).add(i) = 0xDEAD_BEEF;
        }
    }
    let mut ud = [0u32; 15];
    ud[4] = table as u32;
    let c = sub.begin().unwrap();
    unsafe { dev.raw.cmd_bind_pipeline(c.cb, pipe.bind_point, pipe.raw) };
    user_data(&dev.raw, c.cb, pipe.layout, pipe.push_stages, &ud);
    unsafe { dev.raw.cmd_dispatch(c.cb, 1, 1, 1) };
    sub.submit_wait(c).unwrap();
    let got: Vec<u32> = (0..64).map(|i| unsafe { *(out as *const u32).add(i) }).collect();
    println!("{:x?}", &got[..6]);
    assert_eq!(&got[..3], &[0, 1, 1]);
    assert!(got[3..].iter().all(|&w| w == 0xDEAD_BEEF));
    p.destroy(pipe);
    mem.release(base).unwrap();
}
