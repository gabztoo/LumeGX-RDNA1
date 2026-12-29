//! Checks the card's f32 to f16 conversions at startup (`larp_shader::emit::half_check`):
//! where they give the console's bits, translated programs use them instead of the long
//! integer sequence. Runs once, before any program is translated or read from the cache.

use windows::Win32::Foundation::{CloseHandle, E_FAIL, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::{Error, Interface, Result};

use larp_shader::emit::half_check::CardHalf;

use crate::host::{root_param_descriptor, root_signature_from_params, transition};

/// What the check found: whether native half math gives the console's bits (subnormal
/// results kept), and how to use the card's conversions (to nearest even, toward zero). Each
/// conversion is tried for every result first, then (to nearest) as the conversion toward
/// zero rounded by its remainder, then for normal halves only (a card that flushes
/// subnormal halves); `Off` where neither gives the console's bits, the card has no
/// native halves or the check could not run.
pub(crate) fn run(device: &ID3D12Device, queue: &ID3D12CommandQueue) -> (bool, CardHalf, CardHalf) {
    if !larp_shader::emit::host_native_half() {
        return (false, CardHalf::Off, CardHalf::Off);
    }
    let mut out = [CardHalf::Off; 2];
    let mut math = false;
    for how in [CardHalf::All, CardHalf::Remainder, CardHalf::Normals] {
        match check(device, queue, how, INFINITE) {
            Ok((nearest, toward_zero, half_math, _)) => {
                math |= half_math;
                // (the remainder form is for rounding to nearest only)
                let toward_zero = toward_zero && how != CardHalf::Remainder;
                for (slot, ok) in out.iter_mut().zip([nearest, toward_zero]) {
                    if ok && *slot == CardHalf::Off {
                        *slot = how;
                    }
                }
            }
            Err(e) => tracing::warn!(error = %e, "half conversion check did not run"),
        }
        if math && out.iter().all(|how| *how != CardHalf::Off) {
            // Nothing a narrower form could better, and each is a wait for the card.
            break;
        }
    }
    (math, out[0], out[1])
}

/// The longest the start waits for [`adder_passes`]: a few milliseconds is usual.
const ADDER_WAIT_MS: u32 = 2000;

/// Whether the shorter rounding to nearest (`CardHalf::Adder`) gives the console's bits on this card
/// too, said in one line. The program is as those of [`run`], one thread an input: no loop, no read of
/// memory, one store within a buffer of its own. A card that does not answer in [`ADDER_WAIT_MS`] is not
/// waited for: the listed programs keep the longer way, and nothing else hangs on the answer.
pub(crate) fn adder_passes(device: &ID3D12Device, queue: &ID3D12CommandQueue) -> bool {
    let passes = adder_checked(device, queue);
    ADDER.store(1 + u8::from(passes), std::sync::atomic::Ordering::Relaxed);
    passes
}

/// What [`adder_passes`] found in this run: 0 for not asked, 1 for no, 2 for yes. The programs' names
/// follow from it, and one start may answer in time and another not (`pipeline::madelist`).
static ADDER: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
pub(crate) fn adder_answer() -> u8 {
    ADDER.load(std::sync::atomic::Ordering::Relaxed)
}

fn adder_checked(device: &ID3D12Device, queue: &ID3D12CommandQueue) -> bool {
    let began = std::time::Instant::now();
    let result = check(device, queue, CardHalf::Adder, ADDER_WAIT_MS);
    let ms = began.elapsed().as_secs_f32() * 1000.0;
    let kept = "the listed programs keep the longer way";
    match result {
        Ok((true, ..)) => {
            tracing::info!("host: halves rounded by the adder have the console's bits, the listed programs take it (LARP_HALF_ADDER, checked in {ms:.1} ms)");
            true
        }
        Ok((.., first)) => {
            tracing::warn!("host: halves rounded by the adder differ on this card, first at input {first:?}: {kept} (LARP_HALF_ADDER, checked in {ms:.1} ms)");
            false
        }
        Err(e) => {
            tracing::warn!("host: rounding of halves by the adder could not be checked, {e}: {kept} (LARP_HALF_ADDER, {ms:.1} ms)");
            false
        }
    }
}

/// Whether each part gives the console's bits (to nearest, toward zero, half math), and the first input
/// at which rounding to nearest does not. `wait_ms`: how long the card is waited for.
type Checked = (bool, bool, bool, Option<usize>);

fn check(device: &ID3D12Device, queue: &ID3D12CommandQueue, how: CardHalf, wait_ms: u32) -> Result<Checked> {
    let (program, expected) = larp_shader::emit::half_check::program(how);
    let size = 16 * expected.len() as u64;
    // SAFETY: every object lives until the fence below has passed; the readback is mapped
    // only after that.
    unsafe {
        let mut uav = root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0);
        uav.Anonymous.Descriptor.RegisterSpace = larp_shader::emit::ROOT_CBV_SPACE;
        let root = root_signature_from_params(device, &[uav])?;
        let pso: ID3D12PipelineState = (device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: program.as_ptr().cast(), BytecodeLength: program.len() },
            ..Default::default()
        }))?;
        let buffer = |kind, state, flags| -> Result<ID3D12Resource> {
            let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
            let mut desc = crate::poolheap::buffer_desc(size);
            desc.Flags = flags;
            let mut out = None;
            device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut out)?;
            out.ok_or_else(Error::empty)
        };
        let output = buffer(
            D3D12_HEAP_TYPE_DEFAULT,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        )?;
        let readback = buffer(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_FLAG_NONE)?;
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
        let list: ID3D12GraphicsCommandList =
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, &pso)?;
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
        list.SetComputeRootSignature(&root);
        list.SetComputeRootUnorderedAccessView(0, output.GetGPUVirtualAddress());
        list.Dispatch(expected.len() as u32, 1, 1);
        list.ResourceBarrier(&[transition(
            &output,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
        list.CopyBufferRegion(&readback, 0, &output, 0, size);
        list.Close()?;
        queue.ExecuteCommandLists(&[Some(list.cast()?)]);
        queue.Signal(&fence, 1)?;
        let event = CreateEventW(None, false, false, None)?;
        let waited = fence.SetEventOnCompletion(1, event).map(|()| WaitForSingleObject(event, wait_ms));
        if !matches!(waited, Ok(w) if w == WAIT_OBJECT_0) {
            // The card may still be at it: what it works with stays for the rest of the run, the event too.
            std::mem::forget((root, pso, output, readback, allocator, list, fence));
            return Err(waited.err().unwrap_or_else(|| Error::new(E_FAIL, "the card did not answer in time")));
        }
        let _ = CloseHandle(event);
        device.GetDeviceRemovedReason()?;
        let mut mapped = std::ptr::null_mut();
        readback.Map(0, Some(&D3D12_RANGE { Begin: 0, End: size as usize }), Some(&mut mapped))?;
        let got: Vec<[u32; 3]> =
            std::slice::from_raw_parts(mapped.cast::<[u32; 4]>(), expected.len()).iter().map(|w| [w[0], w[1], w[2]]).collect();
        readback.Unmap(0, Some(&D3D12_RANGE::default()));
        let mode_ok = |mask: u32| got.iter().zip(&expected).all(|(g, e)| g[0] & mask == e[0] & mask && g[1] & mask == e[1] & mask);
        let (nearest, toward_zero) = (mode_ok(0xFFFF_0000), mode_ok(0xFFFF));
        let half_math = got.iter().zip(&expected).all(|(g, e)| g[2] == e[2]);
        if how != CardHalf::Adder
            && !(nearest && toward_zero && half_math)
            && let Some((i, (g, e))) = got.iter().zip(&expected).enumerate().find(|(_, (g, e))| g != e)
        {
            tracing::info!(?how, input = i, got = ?g, expected = ?e, "half conversion check: first difference");
        }
        let wrong = |(g, e): (&[u32; 3], &[u32; 3])| (g[0] ^ e[0]) & 0xFFFF_0000 != 0 || (g[1] ^ e[1]) & 0xFFFF_0000 != 0;
        Ok((nearest, toward_zero, half_math, got.iter().zip(&expected).position(wrong)))
    }
}

/// The Agility runtime of the release folder for tests that make the layer's
/// own device: exported by the test program, as `apps/larp` does by its own.
#[cfg(test)]
#[allow(non_upper_case_globals)]
mod agility {
    #[repr(transparent)]
    struct Path(*const u8);
    // SAFETY: points at constant text.
    unsafe impl Sync for Path {}

    #[used]
    #[unsafe(no_mangle)]
    static D3D12SDKVersion: u32 = 620;
    #[used]
    #[unsafe(no_mangle)]
    static D3D12SDKPath: Path = Path(c"..\\D3D12\\".as_ptr().cast());
    #[used]
    #[unsafe(link_section = ".drectve")]
    static EXPORTS: [u8; 56] = *b" /EXPORT:D3D12SDKVersion,DATA /EXPORT:D3D12SDKPath,DATA ";
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    use windows::Win32::Graphics::Direct3D12::*;

    /// Runs the check on the first adapter, with the Agility runtime of the release folder
    /// (the programs are SM 6.6), and prints what it found.
    #[test]
    #[ignore = "needs a card and a release build's D3D12 folder"]
    fn the_card_converts_as_the_console() {
        // SAFETY: the queue belongs to the device; both outlive the check.
        unsafe {
            let mut sdk: Option<ID3D12SDKConfiguration1> = None;
            D3D12GetInterface(&CLSID_D3D12SDKConfiguration, &mut sdk).unwrap();
            let dir = concat!(env!("CARGO_MANIFEST_DIR"), "\\..\\..\\target\\release\\D3D12\\\0");
            let factory: ID3D12DeviceFactory =
                sdk.unwrap().CreateDeviceFactory(620, windows::core::PCSTR(dir.as_ptr())).unwrap();
            let mut device: Option<ID3D12Device> = None;
            factory.CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).unwrap();
            let device = device.unwrap();
            let mut options = [0i32; 3];
            let native = device
                .CheckFeatureSupport(D3D12_FEATURE(23), options.as_mut_ptr().cast(), size_of_val(&options) as u32)
                .is_ok()
                && options[2] != 0;
            larp_shader::emit::set_host_native_half(native);
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .unwrap();
            for how in [super::CardHalf::All, super::CardHalf::Remainder, super::CardHalf::Normals, super::CardHalf::Adder] {
                let r = super::check(&device, &queue, how, super::INFINITE).unwrap();
                println!("native halves {native}; {how:?}: nearest, toward zero, half math, first wrong: {r:?}");
            }
            // A card that is not waited for: an answer or none, and it goes on working.
            println!("no wait: {:?}", super::check(&device, &queue, super::CardHalf::Adder, 0));
            assert!(super::check(&device, &queue, super::CardHalf::Adder, super::ADDER_WAIT_MS).is_ok());
        }
    }
}
