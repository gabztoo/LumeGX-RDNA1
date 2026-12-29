//! Upload heaps made before they are wanted (`LARP_UPLOAD_HEAPS_AHEAD=1`; off: as before).
//!
//! Uploads come in bursts of several heaps at a cut, and a heap of 32 MiB takes the system 10 to
//! 40 ms to make, for which the thread that wants the buffer waits. The empty ones of the last burst
//! go after `KEEP_MS`, and cuts lie further apart. So [`FLOOR`] stay empty for good, and one thread
//! makes the next when a take leaves fewer.
//!
//! None while the PC has under [`ROOM`] of commit left or `crate::commitmem` lets go of things: then
//! the floor is none, and the empty ones go as they did. A heap refused here is no refusal of a
//! buffer's: the kind is not given up, no cache is cut for it, and the thread rests for [`REST`].
//! The thread has the priority of any other, as takes wait for the heap it makes (larp raises its own
//! while somebody waits).

use super::*;
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;

/// Empty upload heaps that stand ready: what the larger bursts of the logs took at once.
pub(super) const FLOOR: usize = 3;
/// The commit left under which none is kept or made ahead.
const ROOM: u64 = 4 << 30;
/// After a refusal.
const REST: Duration = Duration::from_secs(60);

/// Whether the PC has [`ROOM`], as of the last second.
static HAS_ROOM: AtomicBool = AtomicBool::new(false);
static WAKE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());
/// Heaps made ahead, their microseconds in the driver's call and in the first touch, refusals; heaps
/// made by a thread that wanted a buffer.
static DONE: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_UPLOAD_HEAPS_AHEAD").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!(
                "upload heaps: {FLOOR} empty ones stand ready while {} GB of commit are left, made by a thread of ours (LARP_UPLOAD_HEAPS_AHEAD)",
                ROOM >> 30
            );
        }
        on
    })
}

/// The empty upload heaps that stay ([`goes`]).
pub(super) fn floor() -> usize {
    if on() && HAS_ROOM.load(Ordering::Relaxed) && !crate::commitmem::tight() { FLOOR } else { 0 }
}

/// A take found no room and makes a heap itself.
pub(super) fn missed() {
    DONE[4].fetch_add(1, Ordering::Relaxed);
}

/// A piece was taken: the thread is woken if too few heaps stand ready now, and started at the first.
pub(super) fn taken(device: &ID3D12Device) {
    let floor = floor();
    if floor == 0 {
        return;
    }
    static RUNS: OnceLock<bool> = OnceLock::new();
    let runs = *RUNS.get_or_init(|| {
        let device = device.clone();
        let spawned = std::thread::Builder::new().name("larp-heaps-ahead".into()).spawn(move || {
            larp_core::stack::commit();
            run(&device);
        });
        if let Err(e) = &spawned {
            tracing::warn!(error = %e, "upload heaps: no thread to make them ahead");
        }
        spawned.is_ok()
    });
    if runs && pools()[Kind::Upload as usize].ready(PC_HEAP.load(Ordering::Relaxed)) < floor {
        *WAKE.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
        WAKE.1.notify_one();
    }
}

fn run(device: &ID3D12Device) {
    loop {
        let mut woken = WAKE.0.lock().unwrap_or_else(|e| e.into_inner());
        while !std::mem::take(&mut *woken) {
            woken = WAKE.1.wait(woken).unwrap_or_else(|e| e.into_inner());
        }
        drop(woken);
        loop {
            let refused = DONE[3].load(Ordering::Relaxed);
            let size = PC_HEAP.load(Ordering::Relaxed);
            if !POOLS.put_ahead(Kind::Upload as usize, size, floor(), |waited_for| make(device, size, waited_for)) {
                if DONE[3].load(Ordering::Relaxed) != refused {
                    std::thread::sleep(REST);
                }
                break;
            }
        }
    }
}

/// A heap for those to come, its pages touched unless somebody waits for it already.
fn make(device: &ID3D12Device, size: u64, waited_for: &dyn Fn() -> bool) -> Option<ID3D12Heap> {
    let began = Instant::now();
    let heap = match create_heap(device, Kind::Upload, size) {
        Ok(heap) => heap,
        Err(e) => {
            if DONE[3].fetch_add(1, Ordering::Relaxed) == 0 {
                tracing::info!(error = %e, "upload heaps: one asked for ahead was refused; none for a minute (said once)");
            }
            return None;
        }
    };
    let made = began.elapsed();
    count_heap(&heap, Kind::Upload, size, std::panic::Location::caller());
    if !waited_for() {
        touch(device, &heap, size);
    }
    DONE[0].fetch_add(1, Ordering::Relaxed);
    DONE[1].fetch_add(made.as_micros() as u64, Ordering::Relaxed);
    DONE[2].fetch_add((began.elapsed() - made).as_micros() as u64, Ordering::Relaxed);
    Some(heap)
}

/// Writes a byte in every page of `heap`, which nothing uses yet, so that the page faults are not
/// those of the thread that fills the first buffer. Nothing depends on it.
fn touch(device: &ID3D12Device, heap: &ID3D12Heap, size: u64) {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    let mut data = std::ptr::null_mut();
    // SAFETY: a buffer over the whole of a heap that is in no pool yet, mapped, written inside its
    // size, and gone before the heap is handed on; the card never sees it.
    unsafe {
        if device.CreatePlacedResource(heap, 0, &desc, D3D12_RESOURCE_STATE_GENERIC_READ, None, &mut buffer).is_err() {
            return;
        }
        let Some(buffer) = buffer else { return };
        // (Nothing is read.)
        if buffer.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }), Some(&mut data)).is_ok() {
            for at in (0..size as usize).step_by(4096) {
                data.cast::<u8>().add(at).write_volatile(0);
            }
            buffer.Unmap(0, None);
        }
    }
}

/// Once a second: whether there is room, and once a minute what was done, if anything.
pub(super) fn second() {
    if !on() {
        return;
    }
    HAS_ROOM.store(crate::commitmem::left() >= ROOM, Ordering::Relaxed);
    static SAID: Mutex<(u64, [u64; 5])> = Mutex::new((0, [0; 5]));
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    let now = DONE.each_ref().map(|d| d.load(Ordering::Relaxed));
    if now_ms() < said.0 + 60_000 || now == said.1 {
        return;
    }
    *said = (now_ms(), now);
    tracing::info!(
        "upload heaps, so far: {} made ahead in {:.1} ms and {:.1} ms of first touch each, {} refused ahead; {} made by a thread that wanted a buffer; {} stand ready",
        now[0],
        now[1] as f64 / 1e3 / now[0].max(1) as f64,
        now[2] as f64 / 1e3 / now[0].max(1) as f64,
        now[3],
        now[4],
        pools()[Kind::Upload as usize].ready(PC_HEAP.load(Ordering::Relaxed))
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    use windows::Win32::Graphics::Dxgi::*;

    #[test]
    fn a_touched_heap_takes_buffers_like_any_other() {
        let _one = crate::softdevice::one();
        // SAFETY: a software device of this test's own, buffers inside the heap, written mapped.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
            let adapter: IDXGIAdapter = factory.EnumWarpAdapter().expect("the software adapter");
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device");
            let device = device.unwrap();
            let heap = create_heap(&device, Kind::Upload, SMALL_HEAP).expect("a heap");
            touch(&device, &heap, SMALL_HEAP);
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: STEP,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            for at in [0, SMALL_HEAP - STEP] {
                let (mut buffer, mut data): (Option<ID3D12Resource>, _) = (None, std::ptr::null_mut());
                device.CreatePlacedResource(&heap, at, &desc, D3D12_RESOURCE_STATE_GENERIC_READ, None, &mut buffer).expect("a buffer");
                buffer.as_ref().unwrap().Map(0, None, Some(&mut data)).expect("mapped");
                data.cast::<u8>().write_bytes(7, STEP as usize);
            }
            device.GetDeviceRemovedReason().expect("the device lives");
        }
    }
}
