//! The console's own code for a compute program, run by D3D12 on an RX 5700 XT (`LARP_NATIVE_CS=1`, off by default):
//! now the screen probes' radiance filter alone.
//!
//! The card decodes the console's instructions; what differs is its own faults (put right by [`navi10`], which the Vulkan
//! layer uses too) and where the driver puts a program's inputs. D3D12 takes no finished code, so a placeholder pipeline of ours
//! is made (`native_cs/placeholder.hlsl`), and the driver's copy of its code is overwritten in our memory with the
//! console's before the card first runs it. The program reads its descriptors from two tables in the title's order:
//! those are made anew in slots of the view heap at each dispatch (`HostHeap::native_tables`). Wherever anything is not
//! as expected, the dispatch runs our translation.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use lgx_isa::navi10;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4};

/// `indirect_diffuse_lighting:CS_ScreenProbes_RadianceSpatialFilter`.
const PROGRAM: &str = "8cb27ccf2d50c606";
/// The byte offsets of the descriptors it reads in its two tables (root parameters 0 and 1).
pub(crate) const TABLES: [&[u32]; 2] = [
    &[0x2e0, 0x380, 0x460, 0x4c0, 0x820, 0xa00],
    &[0x0, 0x20, 0x40, 0x60, 0x80, 0xa0, 0xc0, 0xe0, 0x100, 0x120, 0x140, 0x160, 0x180, 0x1a0, 0x1c0, 0x200],
];
static PLACEHOLDER: &[u8] = include_bytes!("native_cs/placeholder.dxil");
/// The placeholder's constant, in two halves so that no copy of it stands in this module's code.
const MARK: (u16, u16) = (0x5EED, 0x7A11);

pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_NATIVE_CS").is_ok_and(|v| v.trim() == "1"))
}

pub(crate) struct Native {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    /// The placeholder's buffer: the console's code does not write it.
    spare: ID3D12Resource,
}

static NATIVE: OnceLock<Option<Native>> = OnceLock::new();

/// The console's code for the program with this hash, once it is ready. The first ask starts making it on a thread of
/// its own: the search of our memory takes long.
pub(crate) fn ready(hash: &str, container: impl FnOnce() -> Vec<u8>) -> Option<&'static Native> {
    if !on() || hash != PROGRAM {
        return None;
    }
    static STARTED: AtomicBool = AtomicBool::new(false);
    if !STARTED.swap(true, Relaxed) {
        let container = container();
        let made = std::thread::Builder::new().name("larp-native-cs".to_owned()).spawn(move || {
            let started = std::time::Instant::now();
            let made = make(&container);
            let ms = started.elapsed().as_millis() as u64;
            NATIVE.get_or_init(|| match made {
                Ok(native) => {
                    tracing::info!(program = PROGRAM, ms, "console code: ready, its dispatches run it from here on");
                    Some(native)
                }
                Err(why) => {
                    tracing::warn!(program = PROGRAM, ms, why, "console code: not used, our translation runs");
                    None
                }
            });
        });
        if let Err(e) = made {
            tracing::warn!(error = %e, "console code: no thread to make it");
        }
    }
    NATIVE.get().and_then(Option::as_ref)
}

impl Native {
    /// Puts the placeholder's (now the console's) root signature, pipeline and arguments on the list. `tables`: the
    /// card's addresses of the two tables, which share their high half.
    pub(crate) fn bind(&self, list: &ID3D12GraphicsCommandList, tables: [u64; 2]) {
        let constants = [tables[0] as u32, tables[1] as u32, (tables[0] >> 32) as u32];
        // SAFETY: an open list; the root signature, pipeline and buffer live as long as the run.
        unsafe {
            list.SetComputeRootSignature(&self.root);
            list.SetPipelineState(&self.pso);
            list.SetComputeRoot32BitConstants(0, 3, constants.as_ptr().cast(), 0);
            list.SetComputeRootUnorderedAccessView(1, self.spare.GetGPUVirtualAddress());
        }
    }
}

/// The console's words for this card from the program's own bytes, with the lead-in that moves the driver's inputs to
/// where the program looks for them: the two tables (s2, s3 and the shared high half s4) to s4, s5 and s105, the group
/// (s9) to s6.
fn console_words(code: &[u8], vgprs: u16) -> Result<Vec<u32>, String> {
    let made = navi10::translate(code, false, vgprs, None).map_err(|e| format!("{e:?}"))?;
    if made.live != 0b111 << 4 {
        return Err(format!("reads scalar registers {:#x}, not s4 to s6 alone", made.live));
    }
    let mut body = made.words;
    // `s_mov_b32 s5/s77, 0` (the high half of a table's address on the console) becomes `..., s105`.
    for (was, now) in [(0xBE85_0380u32, 0xBE85_0369u32), (0xBECD_0380, 0xBECD_0369)] {
        let at: Vec<usize> = body.iter().enumerate().filter(|&(_, &w)| w == was).map(|(i, _)| i).collect();
        let [at] = at[..] else { return Err(format!("{} places of {was:#x}", at.len())) };
        body[at] = now;
    }
    let mov = |to: u32, from: u32| 0xBE80_0300 | to << 16 | from;
    Ok([mov(105, 4), mov(4, 2), mov(5, 3), mov(6, 9)].into_iter().chain(body).collect())
}

fn make(container: &[u8]) -> Result<Native, String> {
    let host = crate::host::host().ok_or("no host device")?;
    let device = &host.device;
    let card = card(device).map_err(|e| e.to_string())?;
    if card != (0x1002, 0x731f) {
        return Err(format!("the card is {:04x}:{:04x}, not an RX 5700 XT", card.0, card.1));
    }
    let programs = crate::shader_cache::native_programs(container)?;
    let [program] = &programs[..] else { return Err("not one program".to_owned()) };
    let words = console_words(&program.code, program.vgprs)?;
    if program.vgprs > 100 {
        return Err(format!("{} vector registers, past the placeholder's", program.vgprs));
    }
    let code: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    // SAFETY: our own root signature and code, in the placeholder's container.
    let root: ID3D12RootSignature =
        unsafe { device.CreateRootSignature(0, PLACEHOLDER) }.map_err(|e| format!("root signature: {e}"))?;
    let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        // SAFETY: borrowed for the call: no reference is taken or given back.
        pRootSignature: unsafe { std::mem::transmute_copy(&root) },
        CS: D3D12_SHADER_BYTECODE { pShaderBytecode: PLACEHOLDER.as_ptr().cast(), BytecodeLength: PLACEHOLDER.len() },
        ..Default::default()
    };
    // SAFETY: the description's code and signature live through the call.
    let pso: ID3D12PipelineState =
        unsafe { device.CreateComputePipelineState(&desc) }.map_err(|e| format!("placeholder pipeline: {e}"))?;
    let spare = spare(device).map_err(|e| format!("a buffer: {e}"))?;
    let written = patch(&code);
    if written == 0 {
        return Err("the placeholder's code was not found in memory".to_owned());
    }
    tracing::info!(copies = written, words = words.len(), "console code: written over the placeholder's");
    Ok(Native { root, pso, spare })
}

fn card(device: &ID3D12Device) -> windows::core::Result<(u32, u32)> {
    // SAFETY: plain queries.
    unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
        let adapter: IDXGIAdapter1 = factory.EnumAdapterByLuid(device.GetAdapterLuid())?;
        let desc = adapter.GetDesc1()?;
        Ok((desc.VendorId, desc.DeviceId))
    }
}

fn spare(device: &ID3D12Device) -> windows::core::Result<ID3D12Resource> {
    let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: 1 << 16,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a plain creation.
    unsafe { device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut made)? };
    Ok(made.expect("a resource"))
}

#[repr(C)]
struct Region {
    base: usize,
    allocation: usize,
    allocation_protect: u32,
    partition: u16,
    size: usize,
    state: u32,
    protect: u32,
    kind: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> isize;
    fn VirtualQuery(at: usize, out: *mut Region, len: usize) -> usize;
    fn ReadProcessMemory(process: isize, at: usize, out: *mut u8, len: usize, got: *mut usize) -> i32;
    fn WriteProcessMemory(process: isize, at: usize, from: *const u8, len: usize, done: *mut usize) -> i32;
    fn VirtualProtect(at: usize, len: usize, protect: u32, was: *mut u32) -> i32;
}

/// Reads our own memory without faulting: what another thread frees meanwhile is simply not read.
fn read(at: usize, into: &mut [u8]) -> usize {
    let mut got = 0;
    // SAFETY: the call checks the range itself; `into` is ours.
    unsafe { ReadProcessMemory(GetCurrentProcess(), at, into.as_mut_ptr(), into.len(), &mut got) };
    got
}

fn write(at: usize, bytes: &[u8]) -> bool {
    // SAFETY: the range is the driver's copy of our own placeholder's code, checked by the caller.
    unsafe {
        let mut done = 0;
        if WriteProcessMemory(GetCurrentProcess(), at, bytes.as_ptr(), bytes.len(), &mut done) != 0 && done == bytes.len() {
            return true;
        }
        let mut old = 0;
        if VirtualProtect(at, bytes.len(), 0x40, &mut old) == 0 {
            return false;
        }
        let ok = WriteProcessMemory(GetCurrentProcess(), at, bytes.as_ptr(), bytes.len(), &mut done) != 0 && done == bytes.len();
        VirtualProtect(at, bytes.len(), old, &mut old);
        ok
    }
}

/// Overwrites every copy of the placeholder's code in our private memory with `native`. A copy is found by the
/// placeholder's constant after a `mov`; it is taken only if the code around it starts as AMD's compute code does, holds
/// the three instructions that show the driver put our root constants where the lead-in expects them, and is long
/// enough. Gives the copies written.
fn patch(native: &[u8]) -> usize {
    let mark = (u32::from(std::hint::black_box(MARK.0)) << 16 | u32::from(std::hint::black_box(MARK.1))).to_le_bytes();
    // s_lshl1_add_u32 s0,s3,s3 | s_lshl2_add_u32 s1,s4,s4 | s_mul_i32 s3,s9,19
    let layout: [u32; 3] = [0x9700_0303, 0x9781_0404, 0x9303_9309];
    const PIECE: usize = 1 << 20;
    let mut piece = vec![0u8; PIECE + 8];
    let mine = piece.as_ptr() as usize;
    let (mut at, mut hits) = (0x10000usize, Vec::new());
    loop {
        // SAFETY: plain data the call fills.
        let mut r: Region = unsafe { std::mem::zeroed() };
        // SAFETY: a query of an address.
        if unsafe { VirtualQuery(at, &mut r, size_of::<Region>()) } == 0 {
            break;
        }
        at = r.base + r.size;
        // Committed private memory with access and no guard page; not the buffer we read into.
        if r.state != 0x1000 || r.kind != 0x20000 || r.protect & 0x101 != 0 || (r.base <= mine && mine < r.base + r.size) {
            continue;
        }
        let mut off = 0;
        while off < r.size {
            let len = (r.size - off).min(PIECE + 8);
            let got = read(r.base + off, &mut piece[..len]);
            let mut i = 4;
            while i + 4 <= got {
                if piece[i..i + 4] == mark {
                    let before = u32::from_le_bytes(piece[i - 4..i].try_into().expect("4 bytes"));
                    let moves = before & 0xFE01_FFFF == 0x7E00_02FF || before & 0xFF80_FFFF == 0xBE80_03FF;
                    let here = r.base + off + i;
                    if moves && !hits.contains(&here) {
                        hits.push(here);
                    }
                }
                i += 1;
            }
            off += PIECE;
        }
    }
    let mut written = 0;
    for here in hits {
        const BEFORE: usize = 0x800;
        let from = here.saturating_sub(BEFORE);
        let mut around = vec![0u8; BEFORE + 0x8000];
        let got = read(from, &mut around);
        let words: Vec<u32> = around[..got].chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().expect("4 bytes"))).collect();
        let mark_at = (here - from) / 4;
        // The last s_inst_prefetch before the constant, two words into the code; the first s_endpgm after it.
        let Some(start) = (2..mark_at.min(words.len())).rev().find(|&i| words[i] == 0xBFA0_0003).map(|i| i - 2) else {
            continue;
        };
        let Some(end) = (mark_at..words.len()).find(|&i| words[i] == 0xBF81_0000) else { continue };
        let code = &words[start..=end];
        if layout.iter().all(|w| code.contains(w)) && code.len() * 4 >= native.len() && write(from + start * 4, native) {
            written += 1;
        }
    }
    written
}
