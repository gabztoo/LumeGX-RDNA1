//! Descriptors by address on the stock driver (VK_EXT_descriptor_heap): a SPIR-V program reads textures through the
//! card's descriptor words lying in title memory, picked by a number it computes. Skips without a card or the extension.

use std::ffi::c_void;
use std::sync::Arc;

use ash::vk;
use lgx_vk::{Device, HostBuffer};
use lgx_vk::desc::{Descriptors, ImageDesc};
use lgx_vk::ffi;
use lgx_vk::mem::{OWN, Placement, TitleMemory};
use lgx_vk::submit::Submitter;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

/// Reads texel (x, y) of the image in heap slot `table / 32 + picks[lane]`; `picks` lies in title memory, so the slot
/// is known only at run time.
const PROGRAM: &str = r"#version 460
#extension GL_EXT_descriptor_heap : require
#extension GL_EXT_nonuniform_qualifier : require
#extension GL_EXT_buffer_reference : require
#extension GL_EXT_buffer_reference_uvec2 : require
#extension GL_EXT_samplerless_texture_functions : require
layout(local_size_x = 64) in;
layout(buffer_reference, std430, buffer_reference_align = 4) buffer Words { uint w[]; };
layout(push_constant) uniform P { uvec2 picks; uvec2 dst; uint table; } p;
layout(descriptor_heap) uniform texture2D images[];
void main() {
    uint lane = gl_LocalInvocationIndex;
    uint slot = p.table / 32u + Words(p.picks).w[lane];
#ifdef NO_IMAGE
    Words(p.dst).w[lane] = slot;
#else
    vec4 t = texelFetch(images[nonuniformEXT(slot)], ivec2(lane % 8u, lane / 8u), 0);
    Words(p.dst).w[lane] = packUnorm4x8(t);
#endif
}
";

fn spirv(src: &str) -> Vec<u32> {
    let sdk = std::env::var_os("VULKAN_SDK").expect("VULKAN_SDK");
    let dir = std::env::temp_dir().join(format!("lgx-heap-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("c.comp"), src).unwrap();
    let out = std::process::Command::new(std::path::Path::new(&sdk).join("Bin/glslc.exe"))
        .args(["--target-env=vulkan1.3", "-O"])
        .arg(dir.join("c.comp"))
        .arg("-o")
        .arg(dir.join("c.spv"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let b = std::fs::read(dir.join("c.spv")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    b.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect()
}

const SLOTS: [u32; 3] = [0, 3, 7];

fn texel(k: u32, x: u32, y: u32) -> u32 {
    (x * 16) | (y * 16) << 8 | (k * 80 + 10) << 16 | 255 << 24
}

/// Where the bound heap lies. (Bound at the title's own address below 4 GiB the card is lost: the driver keeps heaps in
/// a window of its own.)
enum Heap<'a> {
    /// A buffer of the driver's.
    Own(&'a HostBuffer),
    /// The title's own pages, seen a second time through a buffer in the driver's window.
    Second,
    /// [`TitleMemory::view_as_heap`]: the view the layer uses, from 1 MiB below the title's pages.
    View,
    /// The same with the pages in card memory mapped at the title's addresses.
    Card,
    /// The same with the descriptors' page in RAM for the CPU and card memory of its own for the card.
    Shadow,
}

/// Every free range is held but `[at, at + len)`: a mapping of the driver's goes there.
fn leave_only(at: u64, len: u64) -> Vec<usize> {
    use windows_sys::Win32::System::Memory::{MEM_FREE, MEMORY_BASIC_INFORMATION, PAGE_NOACCESS, VirtualQuery};
    let (mut held, mut p) = (Vec::new(), 0x1_0000u64);
    while p < 0x7fff_ffff_0000 {
        let mut i = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: queries and reserves addresses of this process only.
        unsafe {
            if VirtualQuery(p as _, &mut i, size_of_val(&i)) == 0 {
                break;
            }
            let next = i.BaseAddress as u64 + i.RegionSize as u64;
            for (lo, hi) in [(p, next.min(at)), (p.max(at + len), next)] {
                let (lo, hi) = (lo.next_multiple_of(0x1_0000), hi & !0xffff);
                if i.State == MEM_FREE && hi > lo {
                    held.push(VirtualAlloc(lo as _, (hi - lo) as usize, MEM_RESERVE, PAGE_NOACCESS) as usize);
                }
            }
            p = next;
        }
    }
    held
}

/// The 4 MiB of host memory at `base` as a second buffer that can be a descriptor heap; its address.
fn second_view(dev: &Device, base: u64, len: u64) -> (vk::Buffer, vk::DeviceMemory, u64) {
    let d = &dev.raw;
    let handle = vk::ExternalMemoryHandleTypeFlags::HOST_ALLOCATION_EXT;
    // SAFETY: committed host memory of this test, kept until the buffer goes.
    unsafe {
        let mut ext = vk::ExternalMemoryBufferCreateInfo::default().handle_types(handle);
        let usage = vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS | vk::BufferUsageFlags::from_raw(ffi::USAGE_DESCRIPTOR_HEAP);
        let b = d.create_buffer(&vk::BufferCreateInfo::default().size(len).usage(usage).push_next(&mut ext), None).unwrap();
        let mut hp = vk::MemoryHostPointerPropertiesEXT::default();
        (dev.emh.fp().get_memory_host_pointer_properties_ext)(d.handle(), handle, base as *const c_void, &mut hp).result().unwrap();
        let bits = d.get_buffer_memory_requirements(b).memory_type_bits & hp.memory_type_bits;
        assert_ne!(bits, 0, "no memory type for host pages as a heap");
        let mut import = vk::ImportMemoryHostPointerInfoEXT::default().handle_type(handle).host_pointer(base as *mut c_void);
        let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
        let m = d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(len).memory_type_index(bits.trailing_zeros()).push_next(&mut import).push_next(&mut flags), None).unwrap();
        d.bind_buffer_memory(b, m, 0).unwrap();
        (b, m, dev.buffer_address(b))
    }
}

/// Runs `src` over title memory at `base`, its descriptors 0x5000 into the heap; the 64 words it wrote.
fn run(dev: &Arc<Device>, src: &str, base: u64, heap_in: Heap) -> Vec<u32> {
    let heap = dev.heap.unwrap();
    let mem = TitleMemory::new(dev).unwrap();
    let sub = Arc::new(Submitter::new(dev).unwrap());
    let desc = Descriptors::new(dev);
    let d = &dev.raw;
    // SAFETY: a module, a pipeline without a layout (the heap form) and memory of this test only.
    let (module, pipe) = unsafe {
        let code = spirv(src);
        let module = d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None).unwrap();
        let flags = ffi::Flags2 { s_type: ffi::ST_PIPELINE_CREATE_FLAGS_2, p_next: std::ptr::null(), flags: ffi::CREATE_2_DESCRIPTOR_HEAP };
        let mut ci = vk::ComputePipelineCreateInfo::default().stage(vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::COMPUTE).module(module).name(c"main"));
        ci.p_next = (&raw const flags).cast();
        (module, d.create_compute_pipelines(vk::PipelineCache::null(), &[ci], None).unwrap()[0])
    };
    // (The driver maps small memory of the card where it likes.)
    let len = if let Heap::Card = heap_in { 32u64 << 20 } else { 4 << 20 };
    // SAFETY: a fixed range asked of Windows; checked below.
    if let Heap::Card = heap_in {
        let held = leave_only(base, len);
        let done = mem.map_card(base, len);
        // SAFETY: the reservations just made.
        held.into_iter().filter(|&h| h != 0).for_each(|h| unsafe { drop(VirtualFree(h as _, 0, MEM_RELEASE)) });
        done.unwrap();
        assert_eq!((mem.card_mapped(base + 100), mem.card_mapped(base + len)), (Some(base + len), None));
    } else {
        let p = unsafe { VirtualAlloc(base as *const c_void, len as usize, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
        assert_eq!(p as u64, base, "title address not free");
    }
    let view = matches!(heap_in, Heap::View | Heap::Card | Heap::Shadow);
    if let Heap::Shadow = heap_in {
        mem.shadow(base, 0x1_0000).unwrap();
        assert_eq!(mem.card_mapped(base), None, "RAM for the CPU");
    }
    // (the view and what is committed after it)
    if view {
        mem.view_as_heap(base - OWN, OWN + len).unwrap();
        assert!(dev.caps.rebar_type.is_none() || mem.own_descriptors_on_card(), "the layer's own descriptors are in RAM");
    }
    mem.reserve(base, len, Placement::Host).unwrap();
    mem.commit(base, len).unwrap();
    if view {
        // Two heaps of the title's that share a page.
        mem.show(base + 0x4000, 0x2000).unwrap();
        mem.show(base + 0x6000, 0x1_2000).unwrap();
        mem.hide(base + 0x6000, 0x1_2000).unwrap();
    }
    let mut second = None;
    let (heap_at, heap_len, heap_cpu) = match heap_in {
        Heap::Own(b) => (dev.buffer_address(b.buffer), 1 << 16, b.ptr as u64),
        Heap::Second => {
            let (b, m, at) = second_view(dev, base, len);
            second = Some((b, m));
            (at, len, base)
        }
        Heap::View | Heap::Card | Heap::Shadow => {
            let v = mem.heap().unwrap();
            (v.address, v.len, base)
        }
    };
    let own = if view { OWN } else { 0 };
    let (table, picks, dst) = (0x5000u64, base + 0x10_0000, base + 0x10_1000);
    let mut ours = Vec::new();
    // SAFETY: inside the 4 MiB committed above and the 64 KiB of the driver's buffer; the card is idle.
    unsafe {
        for (k, &slot) in SLOTS.iter().enumerate() {
            let at = base + 0x1_0000 * (k as u64 + 1);
            for (x, y) in (0..64u32).map(|i| (i % 8, i / 8)) {
                *((at + u64::from(y * 256 + x * 4)) as *mut u32) = texel(k as u32, x, y);
            }
            let words = desc.image(&ImageDesc::tex2d(vk::Format::R8G8B8A8_UNORM, 64, 64, 1, true), at).unwrap();
            if own != 0 && k == 0 {
                // One descriptor of ours, among the title's: the program is sent to it by its number.
                mem.heap().unwrap().put(32 * 5, &words);
                for lane in (0..64u32).filter(|l| l % 8 == slot) {
                    ours.push(lane);
                }
                continue;
            }
            std::ptr::copy_nonoverlapping(words.as_ptr(), (heap_cpu + table + 32 * u64::from(slot)) as *mut u8, 32);
        }
        for lane in 0..64u32 {
            *((picks + 4 * u64::from(lane)) as *mut u32) = if ours.contains(&lane) { 5u32.wrapping_sub(((own + table) / 32) as u32) } else { lane % 8 };
            *((dst + 4 * u64::from(lane)) as *mut u32) = 0xDEAD_BEEF;
        }
    }
    if let Heap::Shadow = heap_in {
        let differing = || {
            let mut n = 0;
            mem.compare_shadow(base, |_, _, _| n += 1).unwrap();
            n
        };
        assert!(differing() > 0);
        for slot in SLOTS {
            mem.store(base + table + 32 * u64::from(slot), 32);
        }
        assert_eq!(differing(), 0);
    }
    let push: [u32; 5] = [picks as u32, (picks >> 32) as u32, dst as u32, (dst >> 32) as u32, (own + table) as u32];
    let cmd = sub.begin().unwrap();
    mem.record_due(cmd.cb, false, &mut |_| false);
    // SAFETY: a recording command buffer; the heap range is mapped memory.
    unsafe {
        let bind = ffi::BindHeap { s_type: ffi::ST_BIND_HEAP, p_next: std::ptr::null(), address: heap_at, size: heap_len, reserved_offset: 0, reserved_size: 0 };
        (heap.bind_resources)(cmd.cb, &bind);
        d.cmd_bind_pipeline(cmd.cb, vk::PipelineBindPoint::COMPUTE, pipe);
        let data = ffi::PushData { s_type: ffi::ST_PUSH_DATA, p_next: std::ptr::null(), offset: 0, data: push.as_ptr().cast(), size: 20 };
        (heap.push)(cmd.cb, &data);
        d.cmd_dispatch(cmd.cb, 1, 1, 1);
    }
    sub.submit_wait(cmd).unwrap();
    // SAFETY: as above; the card is done.
    let got = (0..64u64).map(|lane| unsafe { *((dst + 4 * lane) as *const u32) }).collect();
    println!("heap at {heap_at:#x}");
    // SAFETY: the card is done with both.
    unsafe {
        d.destroy_pipeline(pipe, None);
        d.destroy_shader_module(module, None);
        if let Some((b, m)) = second {
            d.destroy_buffer(b, None);
            d.free_memory(m, None);
        }
    }
    if view {
        mem.hide(base + 0x4000, 0x2000).unwrap();
    }
    mem.release(base).unwrap();
    got
}

fn wrong(got: &[u32]) -> usize {
    let want = |lane: u32| SLOTS.iter().position(|&s| s == lane % 8).map(|k| texel(k as u32, lane % 8, lane / 8));
    // An empty slot reads as nothing (its alpha is the card's choice).
    (0..64u32).filter(|&l| !want(l).map_or(got[l as usize] & 0xFF_FFFF == 0, |w| got[l as usize] == w)).count()
}

#[test]
fn spirv_reads_textures_through_descriptors_in_title_memory() {
    let Some(dev) = Device::shared() else { return };
    if dev.heap.is_none() {
        return println!("no VK_EXT_descriptor_heap: skipped");
    }
    let usage = vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS | vk::BufferUsageFlags::from_raw(ffi::USAGE_DESCRIPTOR_HEAP);
    let own = HostBuffer::new(&dev, 1 << 16, usage, true).unwrap();
    // SAFETY: the buffer's 64 KiB.
    unsafe { own.ptr.write_bytes(0, 1 << 16) };
    let plain = run(&dev, &PROGRAM.replacen('\n', "\n#define NO_IMAGE\n", 1), 0x7600_0000, Heap::Own(&own));
    assert!((0..64).all(|l| plain[l as usize] == 0x5000 / 32 + l % 8), "constants and memory: {plain:x?}");
    let driver = run(&dev, PROGRAM, 0x7640_0000, Heap::Own(&own));
    println!("a heap of the driver's: {} wrong of 64, {:x?}", wrong(&driver), &driver[..8]);
    let title = run(&dev, PROGRAM, 0x7680_0000, Heap::Second);
    println!("title memory seen twice: {} wrong of 64, {:x?}", wrong(&title), &title[..8]);
    assert_eq!(wrong(&driver), 0, "a heap of the driver's");
    assert_eq!(wrong(&title), 0, "title memory seen twice");
    let view = run(&dev, PROGRAM, 0x7700_0000, Heap::View);
    println!("the layer's view: {} wrong of 64, {:x?}", wrong(&view), &view[..8]);
    assert_eq!(wrong(&view), 0, "the layer's view");
    for (what, at, heap) in [("card memory at the title's address", 0x7000_0000, Heap::Card), ("a shadow on the card", 0x7300_0000, Heap::Shadow)] {
        let view = run(&dev, PROGRAM, at, heap);
        println!("{what}: {} wrong of 64, {:x?}", wrong(&view), &view[..8]);
        assert_eq!(wrong(&view), 0, "{what}");
    }
}
