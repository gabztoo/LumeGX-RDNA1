//! Diagnostics: who holds the large parts of the commit.
//!
//! With the memory map (`crate::copystat`, every half minute or so) go:
//! - each of the title's own reservations of 8 MB and more: size, committed,
//!   in RAM, so that what it commits and never writes shows by heap;
//! - each other private block of 16 MB and more at a host address: when it
//!   came, which Windows heap it belongs to if it is one's, and who asked for
//!   it, by module and offset. For the last, `NtAllocateVirtualMemory` is
//!   detoured for the length of the run ([`install`]): every allocator ends
//!   there, a Windows heap, the driver and the runtime alike;
//! - the title's physical pages: allocated, committed, mapped.
//!
//! And at three moments of a start the process's figure with the summary of
//! each Windows heap ([`moments`]): the game held at its menu, let go, and its
//! world up. Nothing of this is in a player's build.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};
use std::time::Instant;

/// Allocation, start, bytes, committed, type, protection.
pub(crate) type Region = (usize, usize, usize, bool, u32, u32);

const MB: usize = 1 << 20;
/// The title's addresses lie below this, the host's own choice above.
const HOST: usize = 1 << 40;
/// The least block told of: the title's, and another's.
const TITLE: usize = 8 * MB;
const OTHER: usize = 16 * MB;
/// Frames kept of who asked.
const FRAMES: usize = 24;

/// An ask for memory of [`OTHER`] or more that was granted. `at` is written last.
struct Asked {
    at: AtomicUsize,
    size: AtomicUsize,
    kind: AtomicU32,
    ms: AtomicU64,
    frames: [AtomicPtr<c_void>; FRAMES],
}

/// The last ones, in turn: written in the detour, where nothing may be
/// allocated or waited for.
static ASKED: [Asked; 512] = [const {
    Asked {
        at: AtomicUsize::new(0),
        size: AtomicUsize::new(0),
        kind: AtomicU32::new(0),
        ms: AtomicU64::new(0),
        frames: [const { AtomicPtr::new(std::ptr::null_mut()) }; FRAMES],
    }
}; 512];
static NEXT: AtomicUsize = AtomicUsize::new(0);
/// The system's own entry, as it was.
static ENTRY: AtomicUsize = AtomicUsize::new(0);

type Allocate = unsafe extern "system" fn(*mut c_void, *mut usize, usize, *mut usize, u32, u32) -> i32;

/// Milliseconds since the first ask.
fn now() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

unsafe extern "system" fn allocate(
    process: *mut c_void,
    base: *mut usize,
    zero_bits: usize,
    size: *mut usize,
    kind: u32,
    protect: u32,
) -> i32 {
    // SAFETY: the copy of the system's entry (`install`).
    let entry: Allocate = unsafe { std::mem::transmute(ENTRY.load(Acquire)) };
    // SAFETY: the caller's own arguments.
    let status = unsafe { entry(process, base, zero_bits, size, kind, protect) };
    // SAFETY: granted, so both are written by the system.
    if status >= 0 && process as isize == -1 && unsafe { *size } >= OTHER {
        // SAFETY: as above.
        unsafe { note(*base, *size, kind) };
    }
    status
}

/// Keeps who asked for `size` bytes at `at`.
fn note(at: usize, size: usize, kind: u32) {
    use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
    let slot = &ASKED[NEXT.fetch_add(1, Relaxed) % ASKED.len()];
    slot.at.store(0, Release);
    let mut frames = [std::ptr::null_mut(); FRAMES];
    // SAFETY: room for the frames asked for.
    unsafe { RtlCaptureStackBackTrace(1, FRAMES as u32, frames.as_mut_ptr(), std::ptr::null_mut()) };
    for (to, from) in slot.frames.iter().zip(frames) {
        to.store(from, Relaxed);
    }
    slot.size.store(size, Relaxed);
    slot.kind.store(kind, Relaxed);
    slot.ms.store(now(), Relaxed);
    slot.at.store(at, Release);
}

/// Detours the system's entry for committing and reserving memory, once. First
/// thing of a run: what was asked for before has no owner in the lines.
pub fn install() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        now();
        if let Err(why) = detour() {
            tracing::warn!("big blocks: who asks for them is not known: {why}");
        }
    });
}

fn detour() -> Result<(), &'static str> {
    use std::arch::x86_64::{__m128i, _mm_loadu_si128, _mm_store_si128};
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualAlloc, VirtualProtect,
    };
    /// The entry's length: it loads the call's number, chooses the
    /// instruction and returns, with no address of its own in it.
    const LEN: usize = 24;
    // SAFETY: names of the system's library and entry.
    let entry = unsafe { GetProcAddress(GetModuleHandleA(c"ntdll.dll".as_ptr().cast()), c"NtAllocateVirtualMemory".as_ptr().cast()) }
        .ok_or("no such entry")? as usize;
    // SAFETY: code of the system's library, longer than this.
    let code: [u8; LEN] = unsafe { (entry as *const [u8; LEN]).read() };
    // mov r10, rcx; mov eax, number; test byte [shared data], 1; jne +3; syscall; ret; int 2Eh; ret
    let known = code[..4] == [0x4C, 0x8B, 0xD1, 0xB8]
        && code[8..11] == [0xF6, 0x04, 0x25]
        && code[15..] == [0x01, 0x75, 0x03, 0x0F, 0x05, 0xC3, 0xCD, 0x2E, 0xC3];
    // (Written with one store of 16 bytes, so that a thread in it sees the old
    // or the new.)
    if !known || !entry.is_multiple_of(16) {
        return Err("the system's entry is not as known (another program's detour?)");
    }
    let mut new: [u8; 16] = code[..16].try_into().map_err(|_| "length")?;
    // mov rax, allocate; jmp rax
    new[..2].copy_from_slice(&[0x48, 0xB8]);
    new[2..10].copy_from_slice(&(allocate as *const () as usize).to_le_bytes());
    new[10..12].copy_from_slice(&[0xFF, 0xE0]);
    // SAFETY: a page of our own for the copy, then the entry's page made
    // writable for the one store and put back.
    unsafe {
        let copy = VirtualAlloc(std::ptr::null(), 4096, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
        if copy.is_null() {
            return Err("no page for its copy");
        }
        copy.cast::<[u8; LEN]>().write(code);
        let mut was = 0;
        if VirtualProtect(copy, 4096, PAGE_EXECUTE_READ, &mut was) == 0
            || VirtualProtect(entry as *const c_void, 16, PAGE_EXECUTE_READWRITE, &mut was) == 0
        {
            return Err("the system lets no code be changed");
        }
        ENTRY.store(copy as usize, Release);
        _mm_store_si128(entry as *mut __m128i, _mm_loadu_si128(new.as_ptr().cast()));
        VirtualProtect(entry as *const c_void, 16, was, &mut was);
        FlushInstructionCache(-1isize as *mut c_void, entry as *const c_void, 16);
    }
    Ok(())
}

/// The regions of the address space that are not free.
pub(crate) fn walk() -> Vec<Region> {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_FREE, MEMORY_BASIC_INFORMATION, VirtualQuery};
    let mut regions = Vec::new();
    let mut at = 0usize;
    loop {
        // SAFETY: plain data filled in by the query.
        let mut m: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a valid out pointer of the right size.
        if unsafe { VirtualQuery(at as *const _, &mut m, size_of_val(&m)) } == 0 {
            break;
        }
        if m.State != MEM_FREE {
            regions.push((
                m.AllocationBase as usize,
                m.BaseAddress as usize,
                m.RegionSize,
                m.State == MEM_COMMIT,
                m.Type,
                m.Protect,
            ));
        }
        let next = (m.BaseAddress as usize).saturating_add(m.RegionSize);
        if next <= at {
            break;
        }
        at = next;
    }
    regions
}

/// A private reservation with what is committed of it.
struct Block {
    base: usize,
    size: usize,
    /// Its committed ranges, and the bytes in them.
    ranges: Vec<(usize, usize)>,
    committed: usize,
    write_combined: bool,
}

fn blocks(regions: &[Region]) -> Vec<Block> {
    use windows_sys::Win32::System::Memory::{MEM_PRIVATE, PAGE_WRITECOMBINE};
    let mut all: Vec<Block> = Vec::new();
    // (In the order of the addresses, an allocation's regions together.)
    for &(base, at, len, committed, _, protect) in regions.iter().filter(|r| r.4 == MEM_PRIVATE) {
        if all.last().is_none_or(|b| b.base != base) {
            all.push(Block { base, size: 0, ranges: Vec::new(), committed: 0, write_combined: false });
        }
        if let Some(b) = all.last_mut() {
            b.size += len;
            if committed {
                b.ranges.push((at, len));
                b.committed += len;
                b.write_combined |= protect & PAGE_WRITECOMBINE != 0;
            }
        }
    }
    all.retain(|b| b.size >= if b.base < HOST { TITLE } else { OTHER });
    all
}

/// Bytes of `ranges` in RAM: one page in sixteen is asked about.
fn in_ram(ranges: &[(usize, usize)]) -> usize {
    use windows_sys::Win32::System::ProcessStatus::K32QueryWorkingSetEx;
    const STEP: usize = 64 << 10;
    let mut asked: Vec<[usize; 2]> = Vec::with_capacity(4096);
    let mut there = 0;
    let mut ask = |asked: &mut Vec<[usize; 2]>| {
        // SAFETY: our own process; entries of two words each.
        if !asked.is_empty()
            && unsafe { K32QueryWorkingSetEx(-1isize as *mut c_void, asked.as_mut_ptr().cast(), (asked.len() * 16) as u32) } != 0
        {
            there += asked.iter().filter(|a| a[1] & 1 != 0).count() * STEP;
        }
        asked.clear();
    };
    for &(at, len) in ranges {
        for page in (at..at + len).step_by(STEP) {
            asked.push([page, 0]);
            if asked.len() == 4096 {
                ask(&mut asked);
            }
        }
    }
    ask(&mut asked);
    there
}

/// `N` words of the process at `at`, if they can be read.
fn words<const N: usize>(at: usize) -> Option<[usize; N]> {
    let mut to = [0usize; N];
    // SAFETY: a read that fails where there is nothing to read.
    let ok = unsafe {
        windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory(
            -1isize as *mut c_void,
            at as *const c_void,
            to.as_mut_ptr().cast(),
            N * 8,
            std::ptr::null_mut(),
        )
    } != 0;
    ok.then_some(to)
}

fn heaps() -> Vec<usize> {
    let mut all = vec![std::ptr::null_mut(); 256];
    // SAFETY: room for that many handles.
    let n = unsafe { windows_sys::Win32::System::Memory::GetProcessHeaps(all.len() as u32, all.as_mut_ptr()) } as usize;
    all[..n.min(256)].iter().map(|&h| h as usize).collect()
}

/// The number of the Windows heap (of `heaps`) `b` is a large block of: such a
/// block begins with its links in the heap's list of them and its two sizes.
/// Read without the heap's lock, so a list that changes meanwhile gives none.
fn heap_of(b: &Block, heaps: &[usize]) -> Option<usize> {
    let &(at, len) = b.ranges.first()?;
    let [next, _, _, _, committed, reserved] = words::<6>(at)?;
    if committed != len || reserved < committed || reserved > b.size {
        return None;
    }
    let mut link = next;
    for _ in 0..4096 {
        // The list's head lies in the heap's own structure.
        if let Some(i) = heaps.iter().position(|&h| (h..h + 0x1000).contains(&link)) {
            return Some(i);
        }
        [link] = words::<1>(link)?;
    }
    None
}

/// `address` as its module's name and the offset in it.
fn place(address: usize) -> String {
    use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
    let module = crate::writers::module_of(address);
    if module == 0 {
        return format!("{address:#x}");
    }
    let mut name = [0u16; 512];
    // SAFETY: a module's handle and room for the name.
    let n = unsafe { GetModuleFileNameW(module as *mut c_void, name.as_mut_ptr(), name.len() as u32) } as usize;
    let name = String::from_utf16_lossy(&name[..n]);
    format!("{}+{:#x}", name.rsplit(['\\', '/']).next().unwrap_or(""), address - module)
}

/// Who asked last for memory inside `b`: when, and its frames, nearest first.
fn asker(b: &Block) -> Option<(u64, String)> {
    let slot = ASKED
        .iter()
        .filter(|a| (b.base..b.base + b.size).contains(&a.at.load(Acquire)))
        .max_by_key(|a| a.ms.load(Relaxed))?;
    let frames: Vec<String> =
        slot.frames.iter().map(|f| f.load(Relaxed) as usize).take_while(|&f| f != 0).map(place).collect();
    Some((slot.ms.load(Relaxed), frames.join(" < ")))
}

/// The lines beside the memory map of `regions`.
fn lines(regions: &[Region]) -> Vec<String> {
    /// By the block's start and size: when it was first in a map.
    static SEEN: Mutex<Option<HashMap<(usize, usize), u64>>> = Mutex::new(None);
    let (title, mut others): (Vec<Block>, Vec<Block>) = blocks(regions).into_iter().partition(|b| b.base < HOST);
    let mut out = Vec::new();
    let each: Vec<String> = title
        .iter()
        .map(|b| format!("{:#x} of {}: {} and {}", b.base, b.size / MB, b.committed / MB, in_ram(&b.ranges) / MB))
        .collect();
    out.push(format!("the title's own reservations of 8 MB and more, MB (committed and in RAM): {}", each.join("; ")));
    // The allocator's own reservations are a gigabyte each; the card's buffers
    // are write-combined.
    let all = others.len();
    others.retain(|b| b.committed >= OTHER && !b.write_combined && b.size < 1 << 30);
    others.sort_by_key(|b| std::cmp::Reverse(b.committed));
    let heaps = heaps();
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let seen = seen.get_or_insert_with(HashMap::new);
    seen.retain(|k, _| others.iter().any(|b| (b.base, b.size) == *k));
    out.push(format!(
        "other private blocks of 16 MB and more: {} of {} MB in all ({} more are the allocator's, write-combined or mostly \
         reserved)",
        others.len(),
        others.iter().map(|b| b.committed).sum::<usize>() / MB,
        all - others.len()
    ));
    for b in others.iter().take(24) {
        let first = *seen.entry((b.base, b.size)).or_insert_with(now);
        let asked = asker(b);
        out.push(format!(
            "  {:#x}: {:.1} MB, committed {:.1}, in RAM {:.1}; {}; {}",
            b.base,
            b.size as f64 / MB as f64,
            b.committed as f64 / MB as f64,
            in_ram(&b.ranges) as f64 / MB as f64,
            heap_of(b, &heaps).map_or("of no Windows heap known".into(), |i| format!("a large block of Windows heap {i} at {:#x}", heaps[i])),
            match asked {
                Some((ms, who)) => format!("asked for at {:.1} s by {who}", ms as f64 / 1e3),
                None => format!("not seen asked for, first here at {:.1} s", first as f64 / 1e3),
            }
        ));
    }
    if let Some(figures) = PAGES.get() {
        let [sections, bytes, committed, mapped] = figures();
        out.push(format!(
            "the title's physical pages: {sections} allocations of {} MB, committed {}, mapped {} (without the pool of its \
             targets, which has no memory)",
            bytes >> 20,
            committed >> 20,
            mapped >> 20
        ));
    }
    out
}

/// Where the figures of the title's physical pages come from (`larp-hle`):
/// allocations, and bytes allocated, committed and mapped.
static PAGES: std::sync::OnceLock<fn() -> [u64; 4]> = std::sync::OnceLock::new();

pub fn pages_from(figures: fn() -> [u64; 4]) {
    let _ = PAGES.set(figures);
}

/// Logs the lines beside the memory map of `regions`.
pub(crate) fn log(regions: &[Region]) {
    for line in lines(regions) {
        tracing::debug!("memory map, {line}");
    }
}

/// Each Windows heap's summary: allocated and committed, MB, the largest first.
fn heap_line() -> String {
    use windows_sys::Win32::System::Memory::{HEAP_SUMMARY, HeapSummary};
    let mut all: Vec<(usize, usize, usize)> = Vec::new();
    for (i, h) in heaps().into_iter().enumerate() {
        let mut s = HEAP_SUMMARY { cb: size_of::<HEAP_SUMMARY>() as u32, ..Default::default() };
        // SAFETY: a heap of this process and a sized structure.
        if unsafe { HeapSummary(h as *mut c_void, 0, &mut s) } != 0 {
            all.push((i, s.cbAllocated, s.cbCommitted));
        }
    }
    all.sort_by_key(|h| std::cmp::Reverse(h.2));
    let sum = |f: fn(&(usize, usize, usize)) -> usize| all.iter().map(f).sum::<usize>() / MB;
    let each: Vec<String> = all.iter().take(6).map(|(i, a, c)| format!("heap {i} {} and {}", a / MB, c / MB)).collect();
    format!("{} Windows heaps, MB allocated and committed: {} and {} ({})", all.len(), sum(|h| h.1), sum(|h| h.2), each.join(", "))
}

/// Logs the process's figure and the Windows heaps' at three moments of a
/// start, each once, from a thread that ends with the last.
pub fn moments() {
    let watch = || {
        let mut held = false;
        let mut last = [false; 3];
        while !last[2] {
            std::thread::sleep(std::time::Duration::from_millis(250));
            let holding = crate::pipeline::holding_input();
            held |= holding;
            let now = [holding, held && !holding, !holding && crate::pipeline::world_up()];
            for (i, name) in ["the game is held at its menu", "the hold is over", "the world is up"].iter().enumerate() {
                if now[i] && !last[i] {
                    last[i] = true;
                    let (working, private) = crate::copystat::process_memory();
                    let started = Instant::now();
                    let heaps = heap_line();
                    tracing::info!(
                        "memory as {name}: the process has committed {} MB, {} in RAM; {heaps} (read in {} ms)",
                        private >> 20,
                        working >> 20,
                        started.elapsed().as_millis()
                    );
                }
            }
        }
    };
    if let Err(error) = std::thread::Builder::new().name("larp-moments".into()).spawn(watch) {
        tracing::warn!(%error, "no thread for the memory at the start's moments");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{
        GetProcessHeap, HeapAlloc, HeapFree, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
    };

    #[test]
    fn a_large_block_is_named_by_its_heap_and_by_who_asked() {
        install();
        assert_ne!(ENTRY.load(Relaxed), 0, "the detour is in place");
        // SAFETY: blocks of this test's, given back below.
        let (heap, plain) = unsafe {
            (
                HeapAlloc(GetProcessHeap(), 0, 37 * MB) as usize,
                VirtualAlloc(std::ptr::null(), 41 * MB, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) as usize,
            )
        };
        assert!(heap != 0 && plain != 0);
        // SAFETY: the block just made.
        unsafe { std::ptr::write_bytes(plain as *mut u8, 1, 20 * MB) };
        let regions = walk();
        let all = blocks(&regions);
        let of = |at: usize| all.iter().find(|b| (b.base..b.base + b.size).contains(&at)).expect("in the map");
        let ours = std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy().into_owned();
        let b = of(heap);
        // SAFETY: the process's heap.
        let process = heaps().iter().position(|&h| h == unsafe { GetProcessHeap() } as usize);
        assert_eq!(heap_of(b, &heaps()), process);
        assert!(asker(b).expect("asked for").1.contains(&ours), "{:?}", asker(b));
        let b = of(plain);
        assert_eq!((b.size, b.committed, heap_of(b, &heaps())), (41 * MB, 41 * MB, None));
        assert!((19 * MB..=21 * MB).contains(&in_ram(&b.ranges)), "{}", in_ram(&b.ranges));
        assert!(asker(b).expect("asked for").1.contains(&ours));
        let text = lines(&regions).join("\n");
        assert!(text.contains(&format!("{plain:#x}: 41.0 MB")) && text.contains("a large block of Windows heap"), "{text}");
        assert!(heap_line().contains("Windows heaps"));
        // SAFETY: made above.
        unsafe {
            HeapFree(GetProcessHeap(), 0, heap as *const c_void);
            VirtualFree(plain as *mut c_void, 0, MEM_RELEASE);
        }
    }
}
