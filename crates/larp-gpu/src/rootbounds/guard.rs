//! Buffers that really end where they end, on Windows' software device: its buffers are plain memory of this process, so what lies
//! behind one can be closed to it, and a program that goes there ends the test with the place. A buffer the layer makes for the card
//! while [`on`] lies at the end of its memory, but for less than 16 bytes: it says an address so far on ([`shift`]), and its copies,
//! views and arguments are moved as far. One of the title's ([`part`]) ends at the byte.
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, MEM_RELEASE, PAGE_NOACCESS, PAGE_READWRITE, VirtualAlloc, VirtualFree};

const BLOCK: usize = 65536;
/// How much is closed behind each: all that a program can name in a root view, whose place is one of 32 bits.
const CLOSED: usize = 1 << 32;

static ON: AtomicBool = AtomicBool::new(false);
pub(crate) fn on() -> bool {
    ON.load(Relaxed)
}
/// Every buffer made for the card from here on is guarded, and a fault is told.
pub(crate) fn begin() {
    use windows_sys::Win32::System::Diagnostics::Debug::AddVectoredExceptionHandler;
    if !ON.swap(true, Relaxed) {
        // SAFETY: a handler that reads what it is given.
        unsafe { AddVectoredExceptionHandler(1, Some(seen)) };
    }
}

/// What is guarded: from where, how many bytes are its own, up to where it is closed, and what it is.
static KEPT: Mutex<Vec<(usize, usize, usize, String)>> = Mutex::new(Vec::new());

unsafe extern "system" fn seen(e: *mut windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS) -> i32 {
    // SAFETY: the system's record of the fault.
    let (code, how, at) = unsafe {
        let r = &*(*e).ExceptionRecord;
        (r.ExceptionCode, r.ExceptionInformation[0], r.ExceptionInformation[1])
    };
    if code == 0xC000_0005u32 as i32 {
        // (The guarded memory is this file's alone, and no fault is met while the list is held but by a broken test.)
        let kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((from, len, _, what)) = kept.iter().find(|k| k.0 <= at && at < k.2) {
            eprintln!("GUARD: a program {} at byte {} of {len} of {what}, while {}", if how == 1 { "writes" } else { "reads" }, at - from, running());
            if std::env::var_os("LARP_ORDER_WHERE").is_some() {
                // SAFETY: the record of the fault.
                let ip = unsafe { (*(*e).ExceptionRecord).ExceptionAddress } as usize;
                eprintln!("at {at:#x}, by the instruction at {ip:#x}\n{}", std::backtrace::Backtrace::force_capture());
            }
            std::process::exit(86);
        }
    }
    0
}

/// What was recorded, by turn, and the word in which the device says which of it is done.
static TURNS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static DONE: std::sync::OnceLock<(u64, u64)> = std::sync::OnceLock::new();
/// `what` was recorded to `list` just now.
pub(crate) fn recorded(list: *mut c_void, what: &str) {
    // SAFETY: the open list whose call this is; the word lives on.
    unsafe {
        let Some(l) = ID3D12GraphicsCommandList::from_raw_borrowed(&list) else { return };
        let (Ok(l), Some((_, at))) = (l.cast::<ID3D12GraphicsCommandList2>(), DONE.get()) else { return };
        let mut turns = TURNS.lock().unwrap_or_else(|e| e.into_inner());
        turns.push(what.into());
        let one = D3D12_WRITEBUFFERIMMEDIATE_PARAMETER { Dest: *at, Value: turns.len() as u32 };
        l.WriteBufferImmediate(1, &one, Some(&D3D12_WRITEBUFFERIMMEDIATE_MODE_MARKER_OUT));
    }
}
/// The word [`recorded`] writes to, on `device`.
pub(crate) fn count_turns(device: &ID3D12Device) {
    DONE.get_or_init(|| {
        let (at, buffer, _) = part(device, "count of turns", 4);
        // SAFETY: a live buffer with one word at the end of its memory.
        (at, unsafe { std::mem::ManuallyDrop::new(buffer).GetGPUVirtualAddress() } + (BLOCK as u64 - 4))
    });
}
/// The next few of the recorded that are not done.
pub(crate) fn running() -> String {
    // SAFETY: the word of [`count_turns`].
    let done = DONE.get().map_or(0, |d| unsafe { (d.0 as *const u32).read_volatile() }) as usize;
    let turns = TURNS.lock().unwrap_or_else(|e| e.into_inner());
    format!("one of these ran (turn {done}): {}", turns[done.min(turns.len())..].iter().take(4).cloned().collect::<Vec<_>>().join("; "))
}

/// `bytes` of memory with nothing behind them, and a heap over it; what is behind stays closed.
fn memory(device: &ID3D12Device, bytes: usize) -> windows::core::Result<(usize, ID3D12Heap)> {
    let there = bytes.next_multiple_of(BLOCK);
    // SAFETY: fresh memory of this process, never given back; the heap is over all that is there.
    unsafe {
        // (A heap takes a whole allocation, so the block behind is one of its own; another thread's memory can come between.)
        for _ in 0..100 {
            let all = VirtualAlloc(std::ptr::null(), there + CLOSED, MEM_RESERVE, PAGE_NOACCESS) as usize;
            VirtualFree(all as *mut c_void, 0, MEM_RELEASE);
            let behind = VirtualAlloc((all + there) as *const c_void, CLOSED, MEM_RESERVE, PAGE_NOACCESS);
            let own = VirtualAlloc(all as *const c_void, there, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) as usize;
            if all != 0 && own == all && !behind.is_null() {
                let heap: ID3D12Heap = device.cast::<ID3D12Device3>()?.OpenExistingHeapFromAddress(own as *const c_void)?;
                return Ok((own, heap));
            }
            for some in [behind, own as *mut c_void] {
                if !some.is_null() {
                    VirtualFree(some, 0, MEM_RELEASE);
                }
            }
        }
        panic!("no memory of {bytes} bytes");
    }
}
fn placed(device: &ID3D12Device, heap: &ID3D12Heap, bytes: u64) -> windows::core::Result<ID3D12Resource> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS | D3D12_RESOURCE_FLAG_ALLOW_CROSS_ADAPTER,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a plain creation in a live heap.
    unsafe { device.CreatePlacedResource(heap, 0, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut made)? };
    made.ok_or_else(windows::core::Error::empty)
}

/// How far into its memory each of our own buffers begins, by its object.
static SHIFTS: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());
pub(crate) fn shift(resource: *mut c_void) -> u64 {
    if !on() || resource.is_null() {
        return 0;
    }
    SHIFTS.lock().unwrap_or_else(|e| e.into_inner()).iter().rev().find(|s| s.0 == resource as usize).map_or(0, |s| s.1)
}

/// A buffer of `bytes` with nothing behind them.
fn ending(device: &ID3D12Device, bytes: u64, step: u64, what: String) -> windows::core::Result<(ID3D12Resource, u64, u64)> {
    let (at, heap) = memory(device, bytes as usize)?;
    let whole = bytes.next_multiple_of(BLOCK as u64);
    let from = (whole - bytes) / step * step;
    // (With its first bytes, which lie before it.)
    let made = placed(device, &heap, whole)?;
    KEPT.lock().unwrap_or_else(|e| e.into_inner()).push((at + from as usize, bytes as usize, at + whole as usize + CLOSED, what));
    Ok((made, from, at as u64 + from))
}
/// One of the layer's own.
pub(crate) fn buffer(device: &ID3D12Device, bytes: u64) -> windows::core::Result<ID3D12Resource> {
    let (made, from, _) = ending(device, bytes, 16, format!("our own buffer of {bytes} bytes"))?;
    SHIFTS.lock().unwrap_or_else(|e| e.into_inner()).push((made.as_raw() as usize, from));
    // (Never released, as its memory: another object at its address would have its shift.)
    std::mem::forget(made.clone());
    Ok(made)
}
/// One of the title's, of `bytes` in whole words, known as its copy on the card: where it lies for the title and the processor, the
/// buffer, and where in it.
pub(crate) fn part(device: &ID3D12Device, what: &str, bytes: u64) -> (u64, ID3D12Resource, u64) {
    assert_eq!(bytes % 4, 0);
    let (made, from, at) = ending(device, bytes, 4, format!("the title's {what} ({bytes} bytes)")).expect("memory for the title's buffers");
    crate::shadow::Shadow::known_for_test(&made, from, at, bytes);
    (at, made, from)
}
/// The words of a part, for the processor.
pub(crate) fn words<'a>(at: u64, count: usize) -> &'a mut [u32] {
    // SAFETY: a part with so many words, which nothing else reads or writes while the caller does.
    unsafe { std::slice::from_raw_parts_mut(at as *mut u32, count) }
}
