//! Title memory placements on the card (skip without a Vulkan device). Each test uses its own title addresses.

mod common;

use ash::vk;
use lgx_vk::mem::{PAGE, Placement, TitleMemory};
use lgx_vk::submit::Submitter;
use lgx_vk::{Device, HostBuffer};
use std::ffi::c_void;
use std::sync::Arc;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

const MB: u64 = 1 << 20;

/// The HLE's side: title pages reserved and committed at the title VA.
fn title_pages(at: u64, len: u64) -> *mut u32 {
    let kind = MEM_RESERVE | MEM_COMMIT;
    let p = unsafe { VirtualAlloc(at as *const c_void, len as usize, kind, PAGE_READWRITE) };
    assert_eq!(p as u64, at, "title VA {at:#x} not free");
    p.cast()
}

fn free_pages(p: *mut u32) {
    unsafe { VirtualFree(p.cast(), 0, MEM_RELEASE) };
}

/// One test at a time: the driver places its own allocations next to GPU ranges just used, so a test's allocations
/// can take the addresses another test is about to reserve (as the title window is claimed before anything else).
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn setup() -> Option<(Arc<Device>, Arc<TitleMemory>, Arc<Submitter>, HostBuffer)> {
    let dev = Device::shared()?;
    let mem = TitleMemory::new(&dev).unwrap();
    let sub = Arc::new(Submitter::new(&dev).unwrap());
    sub.add_prologue(mem.clone());
    let rb = HostBuffer::new(&dev, 4096, vk::BufferUsageFlags::TRANSFER_DST, false).unwrap();
    Some((dev, mem, sub, rb))
}

/// GPU reads the dword at title address `at` (through the card's view) into the read-back buffer.
fn gpu_read(dev: &Device, mem: &TitleMemory, sub: &Submitter, rb: &HostBuffer, at: u64) -> u32 {
    let (b, off, _) = mem.buffer_at(at).unwrap();
    let c = sub.begin().unwrap();
    unsafe { dev.raw.cmd_copy_buffer(c.cb, b, rb.buffer, &[vk::BufferCopy { src_offset: off, dst_offset: 0, size: 4 }]) };
    sub.submit_wait(c).unwrap();
    unsafe { *(rb.ptr as *const u32) }
}

/// [`gpu_read`] anywhere in a claimed window, reserved or not.
fn window_read(dev: &Device, mem: &TitleMemory, sub: &Submitter, rb: &HostBuffer, at: u64) -> u32 {
    let (b, off) = mem.window_at(at).unwrap();
    let c = sub.begin().unwrap();
    unsafe { dev.raw.cmd_copy_buffer(c.cb, b, rb.buffer, &[vk::BufferCopy { src_offset: off, dst_offset: 0, size: 4 }]) };
    sub.submit_wait(c).unwrap();
    unsafe { *(rb.ptr as *const u32) }
}

fn gpu_fill(dev: &Device, mem: &TitleMemory, sub: &Submitter, at: u64, v: u32) {
    let (b, off, _) = mem.buffer_at(at).unwrap();
    let c = sub.begin().unwrap();
    unsafe { dev.raw.cmd_fill_buffer(c.cb, b, off, 64, v) };
    sub.submit_wait(c).unwrap();
}

#[test]
fn host_identity_commit_decommit() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some((dev, mem, sub, rb)) = setup() else { return println!("skipped: no Vulkan device") };
    let base = 0x41_0000_0000u64;
    let ram = title_pages(base, 4 * MB);
    mem.reserve(base, 4 * MB, Placement::Host).unwrap();
    mem.commit(base + MB, 2 * MB).unwrap();
    unsafe { *ram.add((MB as usize + 0x100) / 4) = 0x1234_5678 };
    assert_eq!(gpu_read(&dev, &mem, &sub, &rb, base + MB + 0x100), 0x1234_5678, "card reads the title's RAM in place");
    gpu_fill(&dev, &mem, &sub, base + MB + 0x1000, 0xCAFE_F00D);
    assert_eq!(unsafe { *ram.add((MB as usize + 0x1000) / 4) }, 0xCAFE_F00D, "card writes land in the title's RAM");
    assert!(mem.commit(base + 2 * MB, MB).is_err(), "double commit refused");
    mem.decommit(base + MB, 2 * MB).unwrap();
    mem.commit(base, 4 * MB).unwrap();
    mem.release(base).unwrap();
    free_pages(ram);
}

#[test]
fn vram_at_title_address_and_large_reservations() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some((dev, mem, sub, rb)) = setup() else { return println!("skipped: no Vulkan device") };
    let base = 0x42_0000_0000u64;
    // Claimed first, as the host claims the title window: unclaimed, the driver's own allocations (other tests'
    // VRAM) were seen at 0x42_8000_0000 and refused the second piece.
    mem.claim(base, 4 << 30).unwrap();
    mem.reserve(base, 3 << 30, Placement::Vram).unwrap(); // above the 2 GiB max buffer size: two pieces
    mem.commit(base + (2 << 30) - MB, 2 * MB).unwrap(); // across the piece boundary
    gpu_fill(&dev, &mem, &sub, base + (2 << 30) + 0x40, 0x5555_AAAA);
    assert_eq!(gpu_read(&dev, &mem, &sub, &rb, base + (2 << 30) + 0x40), 0x5555_AAAA);
    gpu_fill(&dev, &mem, &sub, base + (2 << 30) - 0x1000, 0x7777_0000);
    assert_eq!(gpu_read(&dev, &mem, &sub, &rb, base + (2 << 30) - 0x1000), 0x7777_0000);
    assert_eq!(mem.resolve(base + 5), Some((base, Some(Placement::Vram))));
    mem.release(base).unwrap();
    assert!(mem.reserve(0x1_0000_0000, 64 * MB, Placement::Vram).is_err(), "the driver's own GPU VA is refused");
    assert_eq!(mem.counters().collisions, 1);
}

#[test]
fn rebar_identity() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some((dev, mem, sub, rb)) = setup() else { return println!("skipped: no Vulkan device") };
    if dev.caps.rebar_type.is_none() {
        return println!("skipped: no ReBAR memory type");
    }
    // Several at once, so that the driver's places do not all fall on a multiple of 2 MiB by themselves.
    let mut held = Vec::new();
    for align in [64 << 10, 2 * MB, 64 << 10, 2 * MB, 32 * MB] {
        let at = mem.alloc_rebar(8 * MB + (64 << 10), align).unwrap();
        println!("8 MiB and a page ReBAR CPU and GPU base {at:#x} for {align:#x}");
        assert!(at.is_multiple_of(align));
        let p = at as *mut u32;
        for (k, offset) in [77 * 4, 8 * MB + 0xFFF0].into_iter().enumerate() {
            let word = 0xBEEF_0077 + k as u32;
            unsafe { *p.add(offset as usize / 4) = word };
            assert_eq!(gpu_read(&dev, &mem, &sub, &rb, at + offset), word, "GPU address = the CPU address");
        }
        gpu_fill(&dev, &mem, &sub, at + 4096, 0x0BAD_F00D);
        assert_eq!(unsafe { std::ptr::read_volatile(p.add(1024)) }, 0x0BAD_F00D);
        held.push(at);
    }
    held.into_iter().for_each(|at| mem.free_rebar(at).unwrap());
}

/// A claimed title window: reservations inside it take its pieces (host RAM and VRAM alike, across a piece boundary),
/// release keeps the pieces, and the range can be reserved again.
#[test]
fn claimed_window_reservations() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some((dev, mem, sub, rb)) = setup() else { return println!("skipped: no Vulkan device") };
    let w = 0x60_0000_0000u64;
    mem.claim(w, 6 << 30).unwrap();
    let host = w + (2 << 30) - 2 * MB; // 4 MiB across the first piece boundary
    let ram = title_pages(host, 4 * MB);
    mem.reserve(host, 4 * MB, Placement::Host).unwrap();
    mem.commit(host, 4 * MB).unwrap();
    unsafe {
        *ram.add(0x100 / 4) = 0x1111_2222;
        *ram.add((3 * MB as usize) / 4) = 0x3333_4444;
    }
    assert_eq!(gpu_read(&dev, &mem, &sub, &rb, host + 0x100), 0x1111_2222, "host RAM below the boundary");
    assert_eq!(gpu_read(&dev, &mem, &sub, &rb, host + 3 * MB), 0x3333_4444, "host RAM above the boundary");
    let vram = w + (4 << 30) + 64 * MB;
    mem.reserve(vram, 64 * MB, Placement::Vram).unwrap();
    mem.commit(vram, 64 * MB).unwrap();
    gpu_fill(&dev, &mem, &sub, vram + 0x40, 0x5A5A_A5A5);
    assert_eq!(gpu_read(&dev, &mem, &sub, &rb, vram + 0x40), 0x5A5A_A5A5, "VRAM in a host-capable piece");
    mem.release(vram).unwrap();
    mem.reserve(vram, 64 * MB, Placement::Vram).unwrap();
    mem.commit(vram, MB).unwrap();
    gpu_fill(&dev, &mem, &sub, vram, 0x0BAD_CAFE);
    assert_eq!(gpu_read(&dev, &mem, &sub, &rb, vram), 0x0BAD_CAFE, "reserved again after release");
    mem.release(vram).unwrap();
    mem.release(host).unwrap();
    free_pages(ram);
    assert_eq!(mem.counters().collisions, 0);
}

/// Pages with nothing bound read as zeros and drop writes: old descriptors and stray pointers of the title's programs
/// must not lose the card.
#[test]
fn unbound_pages_read_zero_and_drop_writes() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some((dev, mem, sub, rb)) = setup() else { return println!("skipped: no Vulkan device") };
    let base = 0x47_0000_0000u64;
    let ram = title_pages(base, MB);
    mem.reserve(base, 4 * MB, Placement::Host).unwrap();
    mem.commit(base, MB).unwrap();
    unsafe { *ram = 0x1234_5678 };
    assert_eq!(gpu_read(&dev, &mem, &sub, &rb, base), 0x1234_5678);
    gpu_fill(&dev, &mem, &sub, base + 2 * MB, 0xCAFE_F00D);
    assert_eq!(gpu_read(&dev, &mem, &sub, &rb, base + 2 * MB), 0);
    mem.decommit(base, MB).unwrap();
    assert_eq!(gpu_read(&dev, &mem, &sub, &rb, base), 0, "a page taken away");
    mem.release(base).unwrap();
    free_pages(ram);
}

/// Pages out of the middle of a commit go, and the rest of it stays.
#[test]
fn a_part_of_a_commit_is_taken_away() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some((dev, mem, sub, rb)) = setup() else { return println!("skipped: no Vulkan device") };
    {
        let base = 0x48_0000_0000u64;
        let ram = title_pages(base, MB);
        let write = |page: u64, v: u32| {
            // SAFETY: inside this test's pages.
            unsafe { *ram.add((page * PAGE / 4) as usize) = v };
        };
        let read = |page: u64| gpu_read(&dev, &mem, &sub, &rb, base + page * PAGE);
        (0..16).for_each(|p| write(p, 100 + p as u32));
        mem.reserve(base, MB, Placement::Host).unwrap();
        mem.commit(base, MB).unwrap();
        assert_eq!((read(0), read(15)), (100, 115));
        mem.decommit(base + 4 * PAGE, 8 * PAGE).unwrap();
        assert_eq!([3, 4, 11, 12].map(read), [103, 0, 0, 112]);
        assert_eq!(mem.counters().committed, 8 * PAGE);
        write(12, 7);
        assert_eq!(read(12), 7, "the rest is the title's still");
        assert!(mem.commit(base, 5 * PAGE).is_err() && mem.commit(base + 4 * PAGE, 8 * PAGE).is_ok());
        assert_eq!([4, 12].map(read), [104, 7]);
        mem.release(base).unwrap();
        assert!(mem.buffer_at(base).is_none() && mem.resolve(base).is_none());
        free_pages(ram);
    }
}

/// Other pages under part of a commit: the card sees them, and none where there are none now, from the next submission;
/// the pages beside them stay. The old memory is handed over once the bind is done, and only then.
#[test]
fn pages_are_replaced_in_place() {
    use windows_sys::Win32::System::Memory::MEM_DECOMMIT;
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some((dev, mem, sub, rb)) = setup() else { return println!("skipped: no Vulkan device") };
    let (base, len) = (0x4A_0000_0000u64, 16 * MB);
    let ram = title_pages(base, len);
    let write = |page: u64, v: u32| unsafe { *ram.add((page * PAGE / 4) as usize) = v };
    let read = |page: u64| gpu_read(&dev, &mem, &sub, &rb, base + page * PAGE);
    (0..256).for_each(|p| write(p, 100 + p as u32));
    mem.reserve(base, len, Placement::Host).unwrap();
    mem.commit(base, len).unwrap();
    assert_eq!([3, 4, 7, 8].map(read), [103, 104, 107, 108]);
    // Pages 4 to 7 are taken from the title; 4 and 5 come back as new ones, with other bytes.
    // SAFETY: this test's own pages.
    unsafe {
        let at = (base + 4 * PAGE) as *mut c_void;
        assert_ne!(VirtualFree(at, 4 * PAGE as usize, MEM_DECOMMIT), 0);
        assert_eq!(VirtualAlloc(at, 2 * PAGE as usize, MEM_COMMIT, PAGE_READWRITE), at);
    }
    write(4, 204);
    write(5, 205);
    let refuse = |at: u64, len: u64, e: lgx_vk::Error| panic!("{at:#x}+{len:#x}: {e}");
    let held = mem.replace(base + 4 * PAGE, 4 * PAGE, &[(base + 4 * PAGE, 2 * PAGE)], refuse).unwrap();
    assert_eq!(held, [(base + 4 * PAGE, 2 * PAGE)]);
    assert_eq!([3, 4, 5, 6, 7, 8].map(read), [103, 204, 205, 0, 0, 108]);
    assert_eq!(mem.counters().committed, 254 * PAGE);
    drop(mem.take_old().expect("bound, as the card has read it, and idle"));
    assert!(mem.take_old().is_none());
    // Every second page of the rest: 248 binds, more than go to the driver in one call.
    let second: Vec<(u64, u64)> = (8..256).step_by(2).map(|p| (base + p * PAGE, PAGE)).collect();
    mem.replace(base + 8 * PAGE, 248 * PAGE, &second, refuse).unwrap();
    assert_eq!([7, 8, 9, 130, 131, 254, 255].map(read), [0, 108, 0, 230, 0, 354, 0]);
    // Refused, and all stays as it was: outside the reservation, and in part of a page.
    assert!(mem.replace(base + 255 * PAGE, 2 * PAGE, &[], refuse).is_err() && mem.replace(base + 5, PAGE, &[], refuse).is_err());
    assert_eq!(read(8), 108);
    mem.decommit(base, len).unwrap();
    assert_eq!([0, 4, 8].map(read), [0; 3]);
    mem.release(base).unwrap();
    free_pages(ram);
}

/// Card memory of the caller's in place of the title's RAM, page by page and back; the RAM can be read all the while,
/// and the title's own changes win.
#[test]
fn pages_are_shown_from_card_memory() {
    use lgx_vk::mem::CardPages;
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some((dev, mem, sub, rb)) = setup() else { return println!("skipped: no Vulkan device") };
    let base = 0x4B_0000_0000u64;
    let ram = title_pages(base, MB);
    // SAFETY: inside this test's pages.
    (0..16).for_each(|p| unsafe { *ram.add(p * PAGE as usize / 4) = 100 + p as u32 });
    mem.reserve(base, 2 * MB, Placement::Host).unwrap();
    mem.commit(base, MB).unwrap();
    let read = |page: u64| gpu_read(&dev, &mem, &sub, &rb, base + page * PAGE);
    let d = &dev.raw;
    // SAFETY: plain objects of this test's, destroyed once the card is done.
    let (memory, buffer) = unsafe {
        let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
        let memory = d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(4 * PAGE).memory_type_index(dev.caps.vram_type).push_next(&mut flags), None).unwrap();
        let buffer = d.create_buffer(&vk::BufferCreateInfo::default().size(4 * PAGE).usage(vk::BufferUsageFlags::TRANSFER_DST), None).unwrap();
        d.bind_buffer_memory(buffer, memory, 0).unwrap();
        let c = sub.begin().unwrap();
        d.cmd_fill_buffer(c.cb, buffer, 0, 4 * PAGE, 7);
        sub.submit_wait(c).unwrap();
        (memory, buffer)
    };
    let show = |page: u64, n: u64| mem.show_card(&[CardPages { at: base + page * PAGE, len: n * PAGE, memory, offset: PAGE }]);
    show(4, 3).unwrap();
    assert_eq!([3, 4, 6, 7].map(|p| mem.on_card(base + p * PAGE + 9)), [false, true, true, false]);
    assert_eq!([3, 4, 5, 6, 7].map(read), [103, 7, 7, 7, 107]);
    // The RAM below, whatever the card sees.
    let (from, offset, left) = mem.title_source(base + 4 * PAGE).unwrap();
    assert_eq!((offset, left), (4 * PAGE, 12 * PAGE));
    let c = sub.begin().unwrap();
    // SAFETY: as in `gpu_read`.
    unsafe { d.cmd_copy_buffer(c.cb, from, rb.buffer, &[vk::BufferCopy { src_offset: offset, dst_offset: 0, size: 4 }]) };
    sub.submit_wait(c).unwrap();
    assert_eq!(unsafe { *(rb.ptr as *const u32) }, 104);
    // Back, for one page. Both asked for at once: the later one holds.
    mem.show_ram(&[(base + 4 * PAGE, PAGE)]).unwrap();
    show(8, 1).unwrap();
    mem.show_ram(&[(base + 8 * PAGE, PAGE)]).unwrap();
    assert_eq!([4, 5, 8].map(read), [104, 7, 108]);
    assert_eq!([4, 5, 8].map(|p| mem.on_card(base + p * PAGE)), [false, true, false]);
    // Other pages of the title's, and none: the card memory is not seen there any more, also where it was only queued.
    show(9, 1).unwrap();
    mem.replace(base + 5 * PAGE, PAGE, &[(base + 5 * PAGE, PAGE)], |_, _, e| panic!("{e}")).unwrap();
    mem.decommit(base + 9 * PAGE, PAGE).unwrap();
    assert_eq!([5, 6, 9].map(read), [105, 7, 0]);
    assert_eq!([5, 6, 9].map(|p| mem.on_card(base + p * PAGE)), [false, true, false]);
    assert!(show(9, 1).is_err() && show(15, 2).is_err() && show(32, 1).is_err(), "nothing of the title's there");
    assert!(mem.title_source(base + 9 * PAGE).is_none() && !mem.on_card(base + 32 * PAGE));
    mem.release(base).unwrap();
    // SAFETY: unbound with the release, and the card is idle.
    unsafe {
        d.destroy_buffer(buffer, None);
        d.free_memory(memory, None);
    }
    free_pages(ram);
}

/// A word read by a scalar load from the address in the push constants, and where it goes.
const SCALAR: &str = r"#version 460
#extension GL_EXT_buffer_reference : require
#extension GL_EXT_buffer_reference_uvec2 : require
layout(local_size_x = 1) in;
layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer From { uint w[]; };
layout(buffer_reference, std430, buffer_reference_align = 4) buffer To { uint w[]; };
layout(push_constant) uniform P { From from; To to; } p;
void main() { p.to.w[0] = p.from.w[0] + 1; }
";

/// Reads each of `places`, which hold zeros, by a scalar load.
fn scalar_loads(dev: &std::sync::Arc<Device>, sub: &Submitter, code: &[u32], places: &[u64]) {
    let d = &dev.raw;
    let out = HostBuffer::new(dev, 4096, vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS, false).unwrap();
    // SAFETY: plain objects of this test, destroyed once the card is done; every address read is bound (seen above).
    unsafe {
        let module = d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(code), None).unwrap();
        let range = [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::COMPUTE).size(16)];
        let layout = d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().push_constant_ranges(&range), None).unwrap();
        let stage = vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::COMPUTE).module(module).name(c"main");
        let pipe = d.create_compute_pipelines(vk::PipelineCache::null(), &[vk::ComputePipelineCreateInfo::default().stage(stage).layout(layout)], None).unwrap()[0];
        for &p in places {
            *(out.ptr as *mut u32) = 0;
            let c = sub.begin().unwrap();
            d.cmd_bind_pipeline(c.cb, vk::PipelineBindPoint::COMPUTE, pipe);
            let words: Vec<u8> = [p, out.addr].iter().flat_map(|a| a.to_le_bytes()).collect();
            d.cmd_push_constants(c.cb, layout, vk::ShaderStageFlags::COMPUTE, 0, &words);
            d.cmd_dispatch(c.cb, 1, 1, 1);
            sub.submit_wait(c).unwrap();
            assert_eq!(*(out.ptr as *const u32), 1, "{p:#x}");
        }
        d.destroy_pipeline(pipe, None);
        d.destroy_pipeline_layout(layout, None);
        d.destroy_shader_module(module, None);
    }
}

/// Empty pages of a claimed window show zeros of ours, so a scalar load from them is as safe as a vector load; pages
/// of the title's take their place and give it back.
#[test]
fn empty_pages_of_a_window_show_zeros() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some((dev, mem, sub, rb)) = setup() else { return println!("skipped: no Vulkan device") };
    let Some(code) = common::spirv(SCALAR) else { return println!("no glslc: skipped") };
    let t = std::time::Instant::now();
    mem.fill_empty().unwrap();
    let w = 0x68_0000_0000u64;
    mem.claim(w, 6 << 30).unwrap();
    println!("6 GiB filled in {:?}", t.elapsed());
    let at = w + (2 << 30) - 2 * MB; // across the first piece boundary
    let ram = title_pages(at, 4 * MB);
    mem.reserve(w, 6 << 30, Placement::Host).unwrap();
    // The proof that memory is bound comes first, by copies, which are safe either way: a mark in the zeros is seen
    // through the window, in every block.
    let zeros = mem.zeros_buffer().unwrap();
    let mark = |v: u32| {
        let c = sub.begin().unwrap();
        unsafe { dev.raw.cmd_fill_buffer(c.cb, zeros, 0x1000, 64, v) };
        sub.submit_wait(c).unwrap();
    };
    let places = [w + 0x1000, at - 62 * MB + 0x1000, w + (2 << 30) + 0x1000, w + (6 << 30) - 64 * MB + 0x1000];
    mark(0x5EED_5EED);
    for p in places {
        assert_eq!(gpu_read(&dev, &mem, &sub, &rb, p), 0x5EED_5EED, "{p:#x}: nothing bound");
    }
    mem.commit(at, 4 * MB).unwrap();
    unsafe { *ram.add(((2 * MB + 0x1000) / 4) as usize) = 7 };
    assert_eq!(gpu_read(&dev, &mem, &sub, &rb, w + (2 << 30) + 0x1000), 7, "the title's page in its place");
    mem.decommit(at, 4 * MB).unwrap();
    assert_eq!(gpu_read(&dev, &mem, &sub, &rb, w + (2 << 30) + 0x1000), 0x5EED_5EED, "and given back");
    mark(0);

    scalar_loads(&dev, &sub, &code, &places);
    // (a loss shows only once another submission has run)
    assert_eq!(gpu_read(&dev, &mem, &sub, &rb, places[0]), 0);
    mem.release(w).unwrap();
    free_pages(ram);
}

/// The first 4 GiB shown a second time: the title's pages where it has them, zeros elsewhere, through every change.
#[test]
fn the_first_4_gib_are_shown_twice() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some((dev, mem, sub, rb)) = setup() else { return println!("skipped: no Vulkan device") };
    let Some(code) = common::spirv(SCALAR) else { return println!("no glslc: skipped") };
    const G: u64 = 0x8000_0000;
    const HIGH: u64 = 0x3F << 32;
    mem.fill_empty().unwrap();
    mem.claim(G, G).unwrap();
    mem.show_low(&(G..2 * G), 0x3F).unwrap();
    mem.back_empty(G, G).unwrap();
    // (Read through the copy's own addresses, by buffers that name them.)
    let read = |at: u64| window_read(&dev, &mem, &sub, &rb, at);
    let at = 0xA000_0000u64;
    let ram = title_pages(at, 2 * MB);
    unsafe { *ram.add(0x400) = 7 };
    let zeros = mem.zeros_buffer().unwrap();
    let mark = |v: u32| {
        let c = sub.begin().unwrap();
        unsafe { dev.raw.cmd_fill_buffer(c.cb, zeros, 0, vk::WHOLE_SIZE, v) };
        sub.submit_wait(c).unwrap();
    };
    // The proof that memory is bound comes first, by copies, which are safe either way.
    let empty = [HIGH - 0x1000, HIGH, HIGH + 0x4E3_B000, HIGH + G - 0x1000, HIGH + G, HIGH + at + 0x1000, HIGH + 2 * G - 0x1000];
    mark(0x5EED_5EED);
    for p in empty {
        assert_eq!(read(p), 0x5EED_5EED, "{p:#x}: nothing bound");
    }
    mem.reserve(at, 2 * MB, Placement::Host).unwrap();
    mem.commit(at, 2 * MB).unwrap();
    assert_eq!((read(at + 0x1000), read(HIGH + at + 0x1000)), (7, 7), "the title's page in both places");
    mem.decommit(at, 2 * MB).unwrap();
    assert_eq!((read(at + 0x1000), read(HIGH + at + 0x1000)), (0x5EED_5EED, 0x5EED_5EED), "given back in both");
    mark(0);
    scalar_loads(&dev, &sub, &code, &empty);
    assert_eq!(read(HIGH), 0);
    mem.release(at).unwrap();
    free_pages(ram);
}

/// The gaps of a claimed window, where nobody reserved anything, show zeros of ours too.
#[test]
fn gaps_of_a_window_show_zeros() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some((dev, mem, sub, rb)) = setup() else { return println!("skipped: no Vulkan device") };
    let Some(code) = common::spirv(SCALAR) else { return println!("no glslc: skipped") };
    mem.fill_empty().unwrap();
    let w = 0x68_0000_0000u64;
    mem.claim(w, 4 << 30).unwrap();
    mem.back_below(w, w + (1 << 30)).unwrap();
    let places = [w + 0x1000, w + (1 << 30) - 0x1000];
    // The proof that memory is bound comes first, by copies, which are safe either way.
    let zeros = mem.zeros_buffer().unwrap();
    for (v, seen) in [(0x5EED_5EED, 0x5EED_5EED), (0, 0)] {
        let c = sub.begin().unwrap();
        unsafe { dev.raw.cmd_fill_buffer(c.cb, zeros, 0, vk::WHOLE_SIZE, v) };
        sub.submit_wait(c).unwrap();
        for &p in &places {
            assert_eq!(window_read(&dev, &mem, &sub, &rb, p), seen, "{p:#x}: nothing bound");
        }
    }
    scalar_loads(&dev, &sub, &code, &places);
    assert_eq!(window_read(&dev, &mem, &sub, &rb, places[0]), 0);
}
