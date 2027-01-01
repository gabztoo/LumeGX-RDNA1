//! Capture on key press: a tee on the title's list, allocator and queue calls, written as
//! one file per capture with the title memory its buffer views and root views name, and a replay that calls the same
//! table functions again from the file.
//!
//! Switch `lgx.capture` (`LGX_CAPTURE=<dir>`): at the first present the tee goes in; F9 without the overlay, or a file
//! named `now` appearing in `<dir>` (removed when seen), captures the calls from the next present to the one after
//! and writes `<dir>/lgx-capture-<pid>-<n>.lgxcap`. Without the switch nothing is patched.
//!
//! The tee: each slot of the two list tables, the allocator table and the two queue tables (but `QueryInterface`,
//! `AddRef`, `Release`) is
//! replaced in place by a stub that loads its slot id and jumps to one shared thunk; the thunk keeps the argument
//! registers, asks [`record`] for the original function (recording the call when a capture runs) and jumps to it
//! with the registers as they came. The tables keep their addresses, so the own-object test still holds.
//!
//! File (little endian), version 2 (version 1, without memory records, still reads):
//! - header: `LGXCAP\0\0`, `u32` version, `u32` 0, `u64` the present the capture started at;
//! - records, each `u32` length (the whole record, a multiple of 8), `u8` kind, then by kind:
//!   - 1, a call: `u8` table (0 list, 1 newer list, 2 allocator, 3 queue, 4 newer queue), `u16` slot, `u32` thread,
//!     `u32` copies, `u64` the object, 7 `u64` arguments after it (3 registers, 4 stack words), 4 `u64` low halves of
//!     `xmm0..3`, then per copy `u8` argument index, 3 bytes 0, `u32` length, the bytes the argument pointed to,
//!     zeros to 8;
//!   - 2, a present: 3 bytes 0, `u64` the present's number;
//!   - 3, title memory: 3 bytes 0, `u64` the address, `u32` length, `u32` 0, the bytes, zeros to 8.
//!
//! What is captured (the snapshot policy, for an offline replay of one frame):
//! - every list, allocator and queue call of the frame (`ExecuteCommandLists[X]`, `Signal`, `Wait`, `PresentX` and
//!   the rest), in the order the tee saw them, with the thread;
//! - the bytes a call's pointer arguments point to, for the slots in [`COPIES`] and the queues' list arrays;
//! - title memory, at the call, for the ranges the calls name with a length: vertex and index buffer views (their
//!   whole size) and the root constant, shader resource and unordered access views (a 64 KiB window from the address,
//!   D3D12's largest constant buffer; the view's real extent is not known at the call), each range once per capture,
//!   clipped to committed memory, at most 16 MiB a range and 256 MiB a capture (what is left out is counted in the
//!   log line).
//!
//! What is not: objects (resources, heaps, pipelines, root signatures, fences: a replay maps them, [`replay`]'s
//! `map`), texture contents (host textures), descriptor heap contents, title memory read only through descriptors
//! (tables, bindless reads, the G-slot ring), indirect argument and count buffers (`ExecuteIndirect` names
//! resources), and memory written by the card. A replay runs in the process that captured, or against objects and
//! title memory made the same; [`restore_memory`] puts the snapshots back first. `PresentX` and barrier groups are
//! recorded and left out of a replay.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::obj::list::{ALLOCATOR_SLOTS, SLOTS, newer_slot, tables};
use crate::obj::{Table, This};

/// The switch: the directory captures go to.
pub const CAPTURE_VAR: &str = "LGX_CAPTURE";
pub const MAGIC: [u8; 8] = *b"LGXCAP\0\0";
pub const VERSION: u32 = 2;
const HEADER_LEN: usize = 24;
const KIND_CALL: u8 = 1;
const KIND_PRESENT: u8 = 2;
const KIND_MEMORY: u8 = 3;
const MEMORY_LEN: usize = 24;
/// The snapshot's caps: a range, a capture, and the window taken at a root view's address.
const RANGE_CAP: u64 = 16 << 20;
const CAPTURE_CAP: u64 = 256 << 20;
const ROOT_VIEW_WINDOW: u64 = 64 << 10;
const CALL_LEN: usize = 16 + 8 + 7 * 8 + 4 * 8;
/// F9.
const KEY: i32 = 0x78;
/// Slots the tee leaves alone: `QueryInterface`, `AddRef`, `Release`.
const FIRST_SLOT: usize = 3;
const TABLES: usize = 5;
const MAX_SLOTS: usize = SLOTS;

/// Which table a call came through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    List = 0,
    NewerList = 1,
    Allocator = 2,
    Queue = 3,
    NewerQueue = 4,
}

/// Where a pointer argument's bytes are: the argument index (0 is the first after the object) and its length.
#[derive(Clone, Copy)]
enum Arg {
    /// `len` bytes at argument `ptr`.
    Fixed { ptr: u8, len: u32 },
    /// `count` (argument) elements of `elem` bytes at argument `ptr`.
    Counted { count: u8, ptr: u8, elem: u32 },
    /// `SetRenderTargets`: `count` handles at argument 1, or one when argument 2 says "single range".
    Targets,
}

/// The pointer arguments copied, by slot of the older list layout.
const COPIES: &[(usize, &[Arg])] = &[
    (21, &[Arg::Counted { count: 0, ptr: 1, elem: 24 }]), // RSSetViewports
    (22, &[Arg::Counted { count: 0, ptr: 1, elem: 16 }]), // RSSetScissorRects
    (23, &[Arg::Fixed { ptr: 0, len: 16 }]),              // OMSetBlendFactor
    (26, &[Arg::Counted { count: 0, ptr: 1, elem: 32 }]), // ResourceBarrier
    (32, &[Arg::Counted { count: 0, ptr: 1, elem: 8 }]),  // SetDescriptorHeaps
    (39, &[Arg::Counted { count: 1, ptr: 2, elem: 4 }]),  // SetComputeRoot32BitConstants
    (40, &[Arg::Counted { count: 1, ptr: 2, elem: 4 }]),  // SetGraphicsRoot32BitConstants
    (47, &[Arg::Fixed { ptr: 0, len: 16 }]),              // IASetIndexBuffer
    (48, &[Arg::Counted { count: 1, ptr: 2, elem: 16 }]), // IASetVertexBuffers
    (50, &[Arg::Targets, Arg::Fixed { ptr: 3, len: 8 }]), // OMSetRenderTargets
    (51, &[Arg::Counted { count: 4, ptr: 5, elem: 16 }]), // ClearDepthStencilView
    (52, &[Arg::Fixed { ptr: 1, len: 16 }, Arg::Counted { count: 2, ptr: 3, elem: 16 }]), // ClearRenderTargetView
];

/// The queues' pointer arguments copied, by slot of the older queue layout: the list arrays of
/// `ExecuteCommandLists` (0x50) and `ExecuteCommandListsX` (0x108).
const QUEUE_COPIES: &[(usize, &[Arg])] =
    &[(10, &[Arg::Counted { count: 0, ptr: 1, elem: 8 }]), (33, &[Arg::Counted { count: 0, ptr: 1, elem: 8 }])];

/// Slots a replay leaves out: pointer arguments pointing to more pointers (barrier groups), and `PresentX`.
const NOT_REPLAYED: &[(Which, usize)] = &[(Which::NewerList, 146), (Which::Queue, 30), (Which::NewerQueue, 32)];

/// The older-layout slot of `slot` in table `which` (none for the newer layout's own slots).
fn older_slot(which: Which, slot: usize) -> Option<usize> {
    match which {
        Which::NewerQueue if slot == 14 || slot == 15 => None,
        Which::NewerQueue if slot >= 16 => Some(slot - 2),
        Which::NewerList if slot == 59 || slot == 60 || slot == 142 || slot == 146 => None,
        Which::NewerList if slot >= 61 => Some(slot - 2),
        _ => Some(slot),
    }
}

fn copies_of(which: Which, slot: usize) -> &'static [Arg] {
    if which == Which::Allocator {
        return &[];
    }
    let Some(old) = older_slot(which, slot) else { return &[] };
    if matches!(which, Which::Queue | Which::NewerQueue) {
        return QUEUE_COPIES.iter().find(|(s, _)| *s == old).map_or(&[], |(_, c)| c);
    }
    debug_assert!(which != Which::NewerList || newer_slot(old) == slot);
    COPIES.iter().find(|(s, _)| *s == old).map_or(&[], |(_, c)| c)
}

/// The original functions, by table and slot.
static ORIGINAL: [[AtomicUsize; MAX_SLOTS]; TABLES] = [const { [const { AtomicUsize::new(0) }; MAX_SLOTS] }; TABLES];
static INSTALLED: Mutex<Option<Stubs>> = Mutex::new(None);
static CAPTURING: AtomicBool = AtomicBool::new(false);
static BUFFER: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// The stubs' executable page (kept for the process once made: a call may be in a stub while the tee comes out).
struct Stubs {
    at: usize,
}

fn table_slots(which: Which) -> (*mut *const (), usize) {
    let (old, newer, alloc) = tables();
    let (queue, newer_queue) = crate::obj::queue::tables();
    fn p<const N: usize>(t: &'static Table<N>) -> *mut *const () {
        t.0.as_ptr().cast_mut()
    }
    match which {
        Which::List => (p(old), SLOTS),
        Which::NewerList => (p(newer), SLOTS),
        Which::Allocator => (p(alloc), ALLOCATOR_SLOTS),
        Which::Queue => (p(queue), crate::obj::queue::SLOTS),
        Which::NewerQueue => (p(newer_queue), crate::obj::queue::SLOTS),
    }
}

const WHICH: [Which; TABLES] = [Which::List, Which::NewerList, Which::Allocator, Which::Queue, Which::NewerQueue];
const STUB_LEN: usize = 32;

/// Writes `value` at `slot` of a table, the page made writable for the write.
///
/// # Safety
/// `at` is a slot of one of the layer's tables.
unsafe fn patch(at: *mut *const (), value: *const ()) {
    use windows::Win32::System::Memory::{PAGE_PROTECTION_FLAGS, PAGE_READWRITE, VirtualProtect};
    let mut old = PAGE_PROTECTION_FLAGS(0);
    // SAFETY: the slot is in our image; its page is made writable for one pointer-sized write and set back.
    unsafe {
        if VirtualProtect(at.cast(), 8, PAGE_READWRITE, &mut old).is_err() {
            tracing::error!("lgx capture: a table page could not be made writable");
            return;
        }
        std::ptr::write_volatile(at, value);
        let mut back = PAGE_PROTECTION_FLAGS(0);
        let _ = VirtualProtect(at.cast(), 8, old, &mut back);
    }
}

/// Puts the tee in. True when it is in (now or already).
pub fn install() -> bool {
    use windows::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_PROTECTION_FLAGS, PAGE_READWRITE, VirtualAlloc, VirtualProtect};
    let mut installed = INSTALLED.lock().unwrap_or_else(|e| e.into_inner());
    if installed.is_some() {
        return true;
    }
    static PAGE: OnceLock<usize> = OnceLock::new();
    let len = TABLES * MAX_SLOTS * STUB_LEN;
    let at = *PAGE.get_or_init(|| {
        // SAFETY: a fresh allocation, filled with the stubs, then made executable and read-only.
        unsafe {
            let p = VirtualAlloc(None, len, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE).cast::<u8>();
            if p.is_null() {
                return 0;
            }
            let thunk = thunk as *const () as u64;
            for t in 0..TABLES {
                for s in 0..MAX_SLOTS {
                    let id = (t << 8 | s) as u32;
                    let mut code = [0u8; STUB_LEN];
                    code[0] = 0xb8; // mov eax, id
                    code[1..5].copy_from_slice(&id.to_le_bytes());
                    code[5..7].copy_from_slice(&[0x49, 0xbb]); // mov r11, thunk
                    code[7..15].copy_from_slice(&thunk.to_le_bytes());
                    code[15..18].copy_from_slice(&[0x41, 0xff, 0xe3]); // jmp r11
                    code[18..].fill(0xcc);
                    std::ptr::copy_nonoverlapping(code.as_ptr(), p.add((t * MAX_SLOTS + s) * STUB_LEN), STUB_LEN);
                }
            }
            let mut old = PAGE_PROTECTION_FLAGS(0);
            if VirtualProtect(p.cast(), len, PAGE_EXECUTE_READ, &mut old).is_err() {
                return 0;
            }
            p as usize
        }
    });
    if at == 0 {
        tracing::error!("lgx capture: no page for the stubs");
        return false;
    }
    for (t, &which) in WHICH.iter().enumerate() {
        let (slots, n) = table_slots(which);
        for s in FIRST_SLOT..n {
            // SAFETY: slot `s` of our table `which`.
            unsafe {
                let slot = slots.add(s);
                ORIGINAL[t][s].store(*slot as usize, Ordering::Release);
                patch(slot, (at + (t * MAX_SLOTS + s) * STUB_LEN) as *const ());
            }
        }
    }
    *installed = Some(Stubs { at });
    tracing::info!("lgx capture: the tee is in");
    true
}

/// Takes the tee out: the tables hold their own functions again.
pub fn uninstall() {
    let mut installed = INSTALLED.lock().unwrap_or_else(|e| e.into_inner());
    if installed.take().is_none() {
        return;
    }
    CAPTURING.store(false, Ordering::Release);
    for (t, &which) in WHICH.iter().enumerate() {
        let (slots, n) = table_slots(which);
        for s in FIRST_SLOT..n {
            // SAFETY: slot `s` of our table `which`, given back its original function.
            unsafe { patch(slots.add(s), ORIGINAL[t][s].load(Ordering::Acquire) as *const ()) };
        }
    }
}

/// Whether the tee is in.
pub fn installed() -> bool {
    INSTALLED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| s.at != 0)
}

/// Starts a capture (the tee must be in): the buffer starts with the header.
pub fn start(present: u64) {
    let mut b = BUFFER.lock().unwrap_or_else(|e| e.into_inner());
    b.clear();
    b.extend_from_slice(&MAGIC);
    b.extend_from_slice(&VERSION.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    b.extend_from_slice(&present.to_le_bytes());
    *SNAPSHOT.lock().unwrap_or_else(|e| e.into_inner()) = Snapshot::default();
    CAPTURING.store(true, Ordering::Release);
}

/// Ends the capture: the file's bytes.
pub fn stop() -> Vec<u8> {
    CAPTURING.store(false, Ordering::Release);
    let s = std::mem::take(&mut *SNAPSHOT.lock().unwrap_or_else(|e| e.into_inner()));
    if s.left_out != 0 {
        tracing::warn!(ranges = s.ranges.len(), bytes = s.bytes, left_out = s.left_out, "lgx capture: title memory past the caps left out");
    }
    std::mem::take(&mut *BUFFER.lock().unwrap_or_else(|e| e.into_inner()))
}

/// The title memory a capture holds so far.
#[derive(Default)]
struct Snapshot {
    ranges: std::collections::HashSet<(u64, u64)>,
    bytes: u64,
    left_out: u64,
}

static SNAPSHOT: std::sync::LazyLock<Mutex<Snapshot>> = std::sync::LazyLock::new(Default::default);

/// The bytes from `at` (at most `want`) that are committed, readable memory.
fn committed_len(at: u64, want: u64) -> u64 {
    use windows::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_GUARD, PAGE_NOACCESS, VirtualQuery};
    let end = at.saturating_add(want);
    let mut p = at;
    while p < end {
        let mut info = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: a query into a local; any address may be asked.
        let got = unsafe { VirtualQuery(Some(p as *const _), &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
        if got == 0 || info.State != MEM_COMMIT || info.Protect.0 == 0 || (info.Protect & (PAGE_NOACCESS | PAGE_GUARD)).0 != 0 {
            break;
        }
        p = info.BaseAddress as u64 + info.RegionSize as u64;
    }
    p.min(end).saturating_sub(at)
}

/// The title memory ranges a list call names with a length (older slots): root views (41-46: index, address),
/// the index buffer view (47) and the vertex buffer views (48), read from the call's copies.
fn named_ranges(old: usize, args: &[u64; 7], copies: &[(u8, &[u8])]) -> Vec<(u64, u64)> {
    let word = |b: &[u8], at: usize| b.get(at..at + 8).map_or(0, |w| u64::from_le_bytes(w.try_into().unwrap()));
    let half = |b: &[u8], at: usize| b.get(at..at + 4).map_or(0, |w| u64::from(u32::from_le_bytes(w.try_into().unwrap())));
    match old {
        41..=46 => vec![(args[1], ROOT_VIEW_WINDOW)],
        47 => copies.iter().map(|(_, b)| (word(b, 0), half(b, 8))).collect(),
        48 => copies.iter().flat_map(|(_, b)| b.chunks_exact(16).map(|v| (word(v, 0), half(v, 8)))).collect(),
        _ => Vec::new(),
    }
    .into_iter()
    .filter(|&(at, len)| at != 0 && len != 0)
    .collect()
}

/// Appends title memory records for `ranges` not held yet (under the caps), to `b`.
fn snapshot(b: &mut Vec<u8>, ranges: &[(u64, u64)]) {
    let mut s = SNAPSHOT.lock().unwrap_or_else(|e| e.into_inner());
    for &(at, want) in ranges {
        if !s.ranges.insert((at, want)) {
            continue;
        }
        let len = committed_len(at, want.min(RANGE_CAP));
        if len == 0 {
            continue;
        }
        if s.bytes + len > CAPTURE_CAP {
            s.left_out += 1;
            continue;
        }
        s.bytes += len;
        // SAFETY: `len` committed, readable bytes at `at` (checked just now; title memory stays mapped while the
        // title records with it).
        let bytes = unsafe { std::slice::from_raw_parts(at as *const u8, len as usize) };
        let total = MEMORY_LEN + (len as usize).next_multiple_of(8);
        b.extend_from_slice(&(total as u32).to_le_bytes());
        b.extend_from_slice(&[KIND_MEMORY, 0, 0, 0]);
        b.extend_from_slice(&at.to_le_bytes());
        b.extend_from_slice(&(len as u32).to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(bytes);
        let padded = b.len().next_multiple_of(8);
        b.resize(padded, 0);
    }
}

/// Whether a capture runs.
pub fn capturing() -> bool {
    CAPTURING.load(Ordering::Acquire)
}

fn mark_present(present: u64) {
    let mut b = BUFFER.lock().unwrap_or_else(|e| e.into_inner());
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&[KIND_PRESENT, 0, 0, 0]);
    b.extend_from_slice(&present.to_le_bytes());
}

/// The shared thunk: the stub left the slot id in `eax`. Keeps `rcx`, `rdx`, `r8`, `r9` and `xmm0..3`, calls
/// [`record`] with the id and its frame, and jumps to the function it gives with the registers as they came.
#[unsafe(naked)]
unsafe extern "system" fn thunk() {
    core::arch::naked_asm!(
        "push rcx",
        "push rdx",
        "push r8",
        "push r9",
        "sub rsp, 0x68",
        "movdqu [rsp + 0x20], xmm0",
        "movdqu [rsp + 0x30], xmm1",
        "movdqu [rsp + 0x40], xmm2",
        "movdqu [rsp + 0x50], xmm3",
        "mov ecx, eax",
        "mov rdx, rsp",
        "call {record}",
        "mov r11, rax",
        "movdqu xmm0, [rsp + 0x20]",
        "movdqu xmm1, [rsp + 0x30]",
        "movdqu xmm2, [rsp + 0x40]",
        "movdqu xmm3, [rsp + 0x50]",
        "add rsp, 0x68",
        "pop r9",
        "pop r8",
        "pop rdx",
        "pop rcx",
        "jmp r11",
        record = sym record,
    );
}

/// The thunk's frame, from its stack pointer after the saves.
#[repr(C)]
struct Frame {
    shadow: [u64; 4],
    xmm: [[u64; 2]; 4],
    _pad: u64,
    r9: u64,
    r8: u64,
    rdx: u64,
    rcx: u64,
    ret: u64,
    home: [u64; 4],
    stack: [u64; 4],
}

/// Called by the thunk: records the call while a capture runs; gives the original function.
extern "system" fn record(id: u32, frame: *const Frame) -> usize {
    let (t, s) = ((id >> 8) as usize, (id & 0xff) as usize);
    let original = ORIGINAL[t][s].load(Ordering::Acquire);
    if CAPTURING.load(Ordering::Relaxed) {
        // SAFETY: the thunk's frame, on its stack for the call; the caller's stack words are there per the ABI
        // (they may be stale when the method takes fewer arguments: they are recorded as they are).
        let f = unsafe { &*frame };
        let args = [f.rdx, f.r8, f.r9, f.stack[0], f.stack[1], f.stack[2], f.stack[3]];
        let xmm = [f.xmm[0][0], f.xmm[1][0], f.xmm[2][0], f.xmm[3][0]];
        write_call(WHICH[t], s, f.rcx, &args, &xmm);
    }
    original
}

fn write_call(which: Which, slot: usize, this: u64, args: &[u64; 7], xmm: &[u64; 4]) {
    let mut copies: Vec<(u8, &[u8])> = Vec::new();
    for c in copies_of(which, slot) {
        let (ptr, len) = match *c {
            Arg::Fixed { ptr, len } => (ptr, len as u64),
            Arg::Counted { count, ptr, elem } => (ptr, (args[count as usize] & 0xffff_ffff) * u64::from(elem)),
            Arg::Targets => (1, if args[2] & 0xff != 0 { 8 } else { (args[0] & 0xffff_ffff) * 8 }),
        };
        let p = args[ptr as usize];
        if p != 0 && len != 0 && len <= 1 << 20 {
            // SAFETY: the title passes `len` readable bytes at the argument for this slot (D3D12's contract).
            copies.push((ptr, unsafe { std::slice::from_raw_parts(p as *const u8, len as usize) }));
        }
    }
    let named = match (which, older_slot(which, slot)) {
        (Which::List | Which::NewerList, Some(old)) => named_ranges(old, args, &copies),
        _ => Vec::new(),
    };
    let total = CALL_LEN + copies.iter().map(|(_, b)| 8 + b.len().next_multiple_of(8)).sum::<usize>();
    // SAFETY: a plain query of this thread's id.
    let thread = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    let mut b = BUFFER.lock().unwrap_or_else(|e| e.into_inner());
    b.reserve(total);
    b.extend_from_slice(&(total as u32).to_le_bytes());
    b.extend_from_slice(&[KIND_CALL, which as u8]);
    b.extend_from_slice(&(slot as u16).to_le_bytes());
    b.extend_from_slice(&thread.to_le_bytes());
    b.extend_from_slice(&(copies.len() as u32).to_le_bytes());
    b.extend_from_slice(&this.to_le_bytes());
    for a in args.iter().chain(xmm) {
        b.extend_from_slice(&a.to_le_bytes());
    }
    for (arg, bytes) in copies {
        b.extend_from_slice(&[arg, 0, 0, 0]);
        b.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        b.extend_from_slice(bytes);
        let padded = b.len().next_multiple_of(8);
        b.resize(padded, 0);
    }
    snapshot(&mut b, &named);
}

/// One record of a capture file.
#[derive(Debug, Clone, PartialEq)]
pub enum Record<'a> {
    Call(Call<'a>),
    Present(u64),
    /// Title memory as it was when a call named it.
    Memory { address: u64, bytes: &'a [u8] },
}

/// A recorded call.
#[derive(Debug, Clone, PartialEq)]
pub struct Call<'a> {
    pub which: Which,
    pub slot: usize,
    pub thread: u32,
    pub this: u64,
    pub args: [u64; 7],
    pub xmm: [u64; 4],
    /// The bytes an argument pointed to, by argument index.
    pub copies: Vec<(u8, &'a [u8])>,
}

/// Capture file failures.
#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("not a capture file")]
    NotCapture,
    #[error("capture format version {0}, expected {VERSION}")]
    Version(u32),
    #[error("record at byte {0} is damaged")]
    Damaged(usize),
}

/// Reads a capture file: the present it started at and its records.
pub fn read(file: &[u8]) -> Result<(u64, Vec<Record<'_>>), CaptureError> {
    if file.len() < HEADER_LEN || file[..8] != MAGIC {
        return Err(CaptureError::NotCapture);
    }
    let u32_at = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap());
    let u64_at = |at: usize| u64::from_le_bytes(file[at..at + 8].try_into().unwrap());
    let version = u32_at(8);
    if !(1..=VERSION).contains(&version) {
        return Err(CaptureError::Version(version));
    }
    let first = u64_at(16);
    let mut out = Vec::new();
    let mut at = HEADER_LEN;
    while at < file.len() {
        let damaged = CaptureError::Damaged(at);
        if file.len() - at < 16 {
            return Err(damaged);
        }
        let len = u32_at(at) as usize;
        if len < 16 || !len.is_multiple_of(8) || len > file.len() - at {
            return Err(damaged);
        }
        let r = &file[at..at + len];
        match r[4] {
            KIND_PRESENT => out.push(Record::Present(u64_at(at + 8))),
            KIND_MEMORY if len >= MEMORY_LEN => {
                let n = u32_at(at + 16) as usize;
                if MEMORY_LEN + n.next_multiple_of(8) != len {
                    return Err(damaged);
                }
                out.push(Record::Memory { address: u64_at(at + 8), bytes: &r[MEMORY_LEN..MEMORY_LEN + n] });
            }
            KIND_CALL if len >= CALL_LEN => {
                let which = match r[5] {
                    0 => Which::List,
                    1 => Which::NewerList,
                    2 => Which::Allocator,
                    3 => Which::Queue,
                    4 => Which::NewerQueue,
                    _ => return Err(damaged),
                };
                let word = |i: usize| u64::from_le_bytes(r[i..i + 8].try_into().unwrap());
                let ncopies = u32::from_le_bytes(r[12..16].try_into().unwrap()) as usize;
                let mut copies = Vec::with_capacity(ncopies);
                let mut c = CALL_LEN;
                for _ in 0..ncopies {
                    if c + 8 > len {
                        return Err(damaged);
                    }
                    let n = u32::from_le_bytes(r[c + 4..c + 8].try_into().unwrap()) as usize;
                    if c + 8 + n > len || r[c] > 6 {
                        return Err(damaged);
                    }
                    copies.push((r[c], &r[c + 8..c + 8 + n]));
                    c += 8 + n.next_multiple_of(8);
                }
                if c != len {
                    return Err(damaged);
                }
                out.push(Record::Call(Call {
                    which,
                    slot: usize::from(u16::from_le_bytes([r[6], r[7]])),
                    thread: u32::from_le_bytes(r[8..12].try_into().unwrap()),
                    this: word(16),
                    args: std::array::from_fn(|i| word(24 + 8 * i)),
                    xmm: std::array::from_fn(|i| word(80 + 8 * i)),
                    copies,
                }));
            }
            _ => return Err(damaged),
        }
        at += len;
    }
    Ok((first, out))
}

/// What a replay did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Replayed {
    pub calls: usize,
    /// Calls whose object the map did not give, or whose pointers point to more pointers.
    pub left_out: usize,
    pub presents: usize,
    /// Title memory records (not written by the replay: [`restore_memory`]).
    pub memory: usize,
}

/// Writes every title memory record back at its address; the records written.
///
/// # Safety
/// Each record's range is writable title memory of this process, and nothing reads or writes it meanwhile.
pub unsafe fn restore_memory(records: &[Record<'_>]) -> usize {
    let mut n = 0;
    for r in records {
        if let Record::Memory { address, bytes } = r {
            // SAFETY: the caller's contract.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), *address as *mut u8, bytes.len()) };
            n += 1;
        }
    }
    n
}

/// Replays `records` in order: each call goes to the function in slot `slot` of the table of the object `map` gives
/// for its object, with the copied bytes in place of the pointers they came from.
///
/// # Safety
/// The objects `map` gives are live objects of the kind the records name, and the objects and title memory the
/// arguments name are valid as they were at capture.
pub unsafe fn replay(records: &[Record<'_>], map: &dyn Fn(Which, u64) -> Option<This>) -> Replayed {
    let mut done = Replayed::default();
    for r in records {
        let c = match r {
            Record::Present(_) => {
                done.presents += 1;
                continue;
            }
            Record::Memory { .. } => {
                done.memory += 1;
                continue;
            }
            Record::Call(c) => c,
        };
        let Some(this) = map(c.which, c.this).filter(|_| !NOT_REPLAYED.contains(&(c.which, c.slot))) else {
            done.left_out += 1;
            continue;
        };
        let mut a = c.args;
        for (arg, bytes) in &c.copies {
            a[usize::from(*arg)] = bytes.as_ptr() as u64;
        }
        // SAFETY: `this` is a live object (caller); its table has `slot` per the record's table kind.
        let f = unsafe { *(*this.cast::<*const usize>()).add(c.slot) };
        let f32_of = |x: u64| f32::from_bits(x as u32);
        // SAFETY: the slot's function per D3D12's signature of the method; methods taking fewer arguments ignore
        // the rest (Win64: the caller owns the stack words).
        unsafe {
            match (older_slot(c.which, c.slot), c.which) {
                (Some(51), Which::List | Which::NewerList) => {
                    let g: extern "system" fn(This, u64, u32, f32, u8, u32, u64) = std::mem::transmute(f);
                    g(this, a[0], a[1] as u32, f32_of(c.xmm[2]), a[3] as u8, a[4] as u32, a[5]);
                }
                (Some(68), Which::List | Which::NewerList) => {
                    let g: extern "system" fn(This, f32, f32) = std::mem::transmute(f);
                    g(this, f32_of(c.xmm[1]), f32_of(c.xmm[2]));
                }
                _ => {
                    let g: extern "system" fn(This, u64, u64, u64, u64, u64, u64, u64) -> u64 = std::mem::transmute(f);
                    g(this, a[0], a[1], a[2], a[3], a[4], a[5], a[6]);
                }
            }
        }
        done.calls += 1;
    }
    done
}

/// Writes a capture to `dir` as `lgx-capture-<pid>-<n>.lgxcap`.
pub fn write(dir: &Path, bytes: &[u8]) -> std::io::Result<PathBuf> {
    static N: AtomicU64 = AtomicU64::new(0);
    std::fs::create_dir_all(dir)?;
    let path = dir.join(format!("lgx-capture-{}-{}.lgxcap", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    std::fs::write(&path, bytes)?;
    Ok(path)
}

/// The run's capture state under `lgx.capture`.
struct Run {
    dir: PathBuf,
    key_down: bool,
    /// The present the running capture ends at.
    until: Option<u64>,
}

static RUN: Mutex<Option<Option<Run>>> = Mutex::new(None);

/// At each present (`counters::present`): puts the tee in at the first under `lgx.capture`, starts a capture on F9
/// or `<dir>/now`, ends and writes it a present later.
pub fn present(n: u64) {
    let mut run = RUN.lock().unwrap_or_else(|e| e.into_inner());
    let run = run.get_or_insert_with(|| {
        let dir = std::env::var_os(CAPTURE_VAR).filter(|d| !d.is_empty()).map(PathBuf::from)?;
        install().then(|| {
            tracing::info!(dir = %dir.display(), f9 = !crate::obj::present::overlay_enabled(), "lgx capture: a file named now captures a present");
            Run { dir, key_down: false, until: None }
        })
    });
    let Some(run) = run.as_mut() else { return };
    if let Some(until) = run.until {
        mark_present(n);
        if n >= until {
            run.until = None;
            match write(&run.dir, &stop()) {
                Ok(path) => tracing::info!(path = %path.display(), "lgx capture: written"),
                Err(e) => tracing::error!(error = %e, "lgx capture: not written"),
            }
        }
        return;
    }
    // SAFETY: a plain key state query.
    let down = !crate::obj::present::overlay_enabled()
        && unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(KEY) } as u16 & 0x8000 != 0;
    let pressed = down && !run.key_down;
    run.key_down = down;
    let now = run.dir.join("now");
    let asked = now.exists() && std::fs::remove_file(&now).is_ok();
    if pressed || asked {
        start(n);
        mark_present(n);
        run.until = Some(n + 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tests that write the process's buffer, one at a time.
    static TURN: Mutex<()> = Mutex::new(());

    #[test]
    fn a_capture_reads_back_with_its_calls_copies_and_presents() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let mut file = Vec::new();
        file.extend_from_slice(&MAGIC);
        file.extend_from_slice(&VERSION.to_le_bytes());
        file.extend_from_slice(&0u32.to_le_bytes());
        file.extend_from_slice(&7u64.to_le_bytes());
        let words = [1u32, 2, 3];
        {
            let mut b = BUFFER.lock().unwrap();
            std::mem::swap(&mut *b, &mut file);
        }
        mark_present(7);
        write_call(Which::NewerList, 40, 0x1234, &[0, 3, words.as_ptr() as u64, 0, 0, 0, 0], &[0; 4]);
        write_call(Which::Allocator, 8, 0x99, &[0; 7], &[0; 4]);
        let file = std::mem::take(&mut *BUFFER.lock().unwrap());
        let (first, records) = read(&file).unwrap();
        assert_eq!(first, 7);
        assert_eq!(records.len(), 3);
        assert_eq!(records[0], Record::Present(7));
        let Record::Call(c) = &records[1] else { panic!() };
        assert_eq!((c.which, c.slot, c.this, c.args[1]), (Which::NewerList, 40, 0x1234, 3));
        assert_eq!(c.copies, vec![(2u8, &[1u8, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0][..])]);
        let Record::Call(c) = &records[2] else { panic!() };
        assert_eq!((c.which, c.slot, c.copies.len()), (Which::Allocator, 8, 0));
        assert!(matches!(read(&file[..file.len() - 8]), Err(CaptureError::Damaged(_))));
        assert!(matches!(read(b"LGXUSES\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0"), Err(CaptureError::NotCapture)));
    }

    /// Vertex and index buffer views and root views take the title memory they name, once per capture; queue
    /// calls keep their list arrays; the memory comes back with `restore_memory`.
    #[test]
    fn buffer_views_and_queue_calls_capture_their_memory_and_lists() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let vertices: Vec<u8> = (0..96u8).collect();
        let indices = [7u8; 40];
        let constants = vec![0x5au8; 4096];
        start(3);
        let vb = [vertices.as_ptr() as u64, 96 | 12 << 32];
        write_call(Which::List, 48, 0x10, &[0, 1, vb.as_ptr() as u64, 0, 0, 0, 0], &[0; 4]);
        write_call(Which::List, 48, 0x10, &[0, 1, vb.as_ptr() as u64, 0, 0, 0, 0], &[0; 4]);
        let ib = [indices.as_ptr() as u64, 40 | 0x2a << 32];
        write_call(Which::NewerList, 47, 0x10, &[ib.as_ptr() as u64, 0, 0, 0, 0, 0, 0], &[0; 4]);
        write_call(Which::List, 42, 0x10, &[2, constants.as_ptr() as u64, 0, 0, 0, 0, 0], &[0; 4]);
        let lists = [0x111u64, 0x222];
        write_call(Which::NewerQueue, 35, 0x20, &[2, lists.as_ptr() as u64, 0, 0, 0, 0, 0], &[0; 4]);
        write_call(Which::Queue, 14, 0x20, &[0x30, 5, 0, 0, 0, 0, 0], &[0; 4]);
        mark_present(4);
        let file = stop();
        let (first, records) = read(&file).unwrap();
        assert_eq!(first, 3);
        let memory: Vec<_> = records.iter().filter_map(|r| match r {
            Record::Memory { address, bytes } => Some((*address, bytes.len())),
            _ => None,
        }).collect();
        assert_eq!(memory[0], (vertices.as_ptr() as u64, 96), "the vertex buffer once");
        assert_eq!(memory[1], (indices.as_ptr() as u64, 40));
        assert_eq!(memory[2].0, constants.as_ptr() as u64);
        assert!(memory[2].1 >= 4096, "the root view's window, clipped to committed memory");
        assert_eq!(memory.len(), 3);
        let Some(Record::Call(execute)) = records.iter().find(|r| matches!(r, Record::Call(c) if c.which == Which::NewerQueue)) else {
            panic!("no execute")
        };
        assert_eq!(execute.copies, vec![(1u8, &[0x11u8, 1, 0, 0, 0, 0, 0, 0, 0x22, 2, 0, 0, 0, 0, 0, 0][..])], "ExecuteCommandListsX's lists");
        assert!(records.iter().any(|r| matches!(r, Record::Call(c) if c.which == Which::Queue && c.slot == 14 && c.args[1] == 5)));
        // The snapshot comes back over changed memory.
        let mut vertices = vertices;
        vertices.fill(0);
        let Record::Memory { bytes, .. } = &records.iter().find(|r| matches!(r, Record::Memory { .. })).unwrap() else { unreachable!() };
        assert_eq!(bytes[95], 95);
        let only_vb: Vec<_> = records.iter().filter(|r| matches!(r, Record::Memory { address, .. } if *address == vertices.as_ptr() as u64)).cloned().collect();
        // SAFETY: the record names `vertices`, live and ours.
        assert_eq!(unsafe { restore_memory(&only_vb) }, 1);
        assert_eq!(vertices[95], 95);
        // SAFETY: the replay is given no objects: everything is left out, nothing called.
        let done = unsafe { replay(&records, &|_, _| None) };
        assert_eq!((done.calls, done.memory, done.presents), (0, 3, 1));
    }

    #[test]
    fn queue_slots_and_present_are_known() {
        assert_eq!(older_slot(Which::NewerQueue, 35), Some(33));
        assert_eq!(older_slot(Which::NewerQueue, 14), None);
        assert_eq!(copies_of(Which::Queue, 10).len(), 1);
        assert_eq!(copies_of(Which::NewerQueue, 10).len(), 1, "ExecuteCommandLists keeps its slot");
        assert_eq!(copies_of(Which::NewerQueue, 12).len(), 0);
        assert!(NOT_REPLAYED.contains(&(Which::NewerQueue, 32)));
    }

    #[test]
    fn the_newer_layout_moves_slots_from_execute_indirect() {
        assert_eq!(older_slot(Which::NewerList, 61), Some(59));
        assert_eq!(older_slot(Which::NewerList, 40), Some(40));
        assert_eq!(older_slot(Which::NewerList, 146), None);
        assert_eq!(copies_of(Which::NewerList, 129).len(), 0);
        assert_eq!(copies_of(Which::List, 52).len(), 2);
    }
}
