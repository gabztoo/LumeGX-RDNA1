//! The title's sets of records (`larp_game::hooks::RecordSets`) kept inside their 16 bits.
//!
//! A set keeps the size of its buffer in 16 bits, but its growth (title+0x4DA2E30) works the new
//! size out in 32 and stores what fits. At 64 KB the size becomes 0 or a little more, and since the
//! records lie at the buffer's end, the next ones are written up to 64 KB before the buffer, over
//! whatever the title has there. It crashes later and elsewhere. That needs no set of 64 KB: a
//! buffer of 0xFF00 bytes or more that is one record short grows by 256 and is past it.
//! Sets get that full where records of kind 0x1A gather, which the title's search for duplicates
//! leaves in.
//!
//! [`install`] takes over two calls in the growth, which it makes only when a set has no room:
//! - the new size is held to 16 bits as long as what is needed fits in them ([`grown`]);
//! - a set of 65 records or more that would still pass [`MOST`] after the title's own tidying loses
//!   its oldest records, those of kind 0x1A first, until it holds [`KEPT`] ([`tidied`]). They go the
//!   way the title takes its own out, on the thread that grows the set, whose buffer is replaced
//!   there anyway.
//!
//! What is left: a set of 64 records or fewer that gets nearly 64 KB of another at once. The title
//! does not tidy that one, and it is only told of in the log.
//!
//! `LARP_RECORD_SETS=0`: the title's own growth.
//!
//! GIMZZY found the fault (larp's `LARP_RECORD_SET_GUARD`, clancy, Sauce); the code here is our own.

use std::sync::Once;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use larp_game::hooks::RecordSets;

/// Bytes a set may have used. From 0xFF00 on the title's tidying makes a size of 64 KB itself.
const MOST: usize = 0xFE00;
/// Bytes it is brought down to, so that this is not done again for each record.
const KEPT: usize = 0x8000;
/// The kind of record duplicates of which stay.
const GATHERS: u8 = 0x1A;

/// The title's `size`, `compact` and `kill`, as addresses.
static SIZE: AtomicUsize = AtomicUsize::new(0);
static COMPACT: AtomicUsize = AtomicUsize::new(0);
static KILL: AtomicUsize = AtomicUsize::new(0);
static TIDIED: AtomicU64 = AtomicU64::new(0);

/// What the title reads and writes of a set here.
#[repr(C)]
struct Set {
    _0: u64,
    buffer: *mut u8,
    _10: [u8; 0x14],
    count: u16,
    used: u16,
    size: u16,
}

/// A record: where it is, its bytes and its kind.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Record {
    at: usize,
    bytes: usize,
    kind: u8,
}

/// The records of a buffer's used part, the newest first; `None` where they do not add up to it.
fn records(used: &[u8], count: usize) -> Option<Vec<Record>> {
    let mut at = 0;
    let mut all = Vec::with_capacity(count);
    for _ in 0..count {
        let head = used.get(at..at + 16)?;
        let record = Record { at, bytes: usize::from(head[14]), kind: head[15] };
        if record.bytes < 16 {
            return None;
        }
        all.push(record);
        at += record.bytes;
    }
    (at == used.len()).then_some(all)
}

/// Which records go so that the rest have `room` bytes or fewer: the oldest of kind [`GATHERS`],
/// then the oldest of the others.
fn to_go(all: &[Record], room: usize) -> Vec<usize> {
    let mut left: usize = all.iter().filter(|r| r.kind != 0).map(|r| r.bytes).sum();
    let mut go = Vec::new();
    for gathers in [true, false] {
        for r in all.iter().rev().filter(|r| r.kind != 0 && (r.kind == GATHERS) == gathers) {
            if left <= room {
                return go;
            }
            go.push(r.at);
            left -= r.bytes;
        }
    }
    go
}

/// In place of the title's `size(size now, bytes needed)`: held to 16 bits where the need fits.
extern "system" fn grown(now: u32, needed: u32) -> u32 {
    // SAFETY: the title's function, whose address was stored before the call was aimed here.
    let size = unsafe { std::mem::transmute::<usize, extern "system" fn(u32, u32) -> u32>(SIZE.load(Ordering::Relaxed)) }(now, needed);
    if needed <= 0xFFFF {
        return size.min(0xFFF0).max(needed);
    }
    static SAID: Once = Once::new();
    SAID.call_once(|| tracing::warn!("the title's record sets: one needs {needed} bytes at once and has room for 65535: memory before its buffer is written over"));
    size
}

/// In place of the title's `compact(set)` in the growth, where `more` bytes are to come.
extern "system" fn tidied(set: *mut Set, more: u32) {
    // SAFETY: the title's functions, whose addresses were stored before the call was aimed here,
    // and the set this thread is growing: the title replaces its buffer here too.
    unsafe {
        let compact = std::mem::transmute::<usize, extern "system" fn(*mut Set)>(COMPACT.load(Ordering::Relaxed));
        let kill = std::mem::transmute::<usize, extern "system" fn(*mut u8)>(KILL.load(Ordering::Relaxed));
        let more = more as usize;
        // (Over that the title's tidying could make the size 0 itself.)
        if usize::from((*set).used) <= MOST {
            compact(set);
        }
        let (count, used, size) = ((*set).count, usize::from((*set).used), usize::from((*set).size));
        if used + more <= MOST {
            return;
        }
        let n = TIDIED.fetch_add(1, Ordering::Relaxed) + 1;
        let say = n.is_power_of_two();
        if used > size || (*set).buffer.is_null() {
            if say {
                tracing::warn!("the title's record sets: one with {used} bytes used of {size} is left as it is ({n} times)");
            }
            return;
        }
        let first = (*set).buffer.add(size - used);
        let Some(all) = records(std::slice::from_raw_parts(first, used), usize::from(count)) else {
            if say {
                tracing::warn!("the title's record sets: one of {count} records in {used} bytes does not add up and is left as it is ({n} times)");
            }
            return;
        };
        let room = if more < KEPT { KEPT - more } else { MOST.saturating_sub(more) };
        let go = to_go(&all, room);
        for &at in &go {
            kill(first.add(at));
        }
        compact(set);
        if say {
            tracing::info!(
                "the title's record sets: one of {count} records in {used} bytes was about to pass 64 KB: its {} oldest go, {} bytes are left ({n} times)",
                go.len(),
                (*set).used
            );
        }
    }
}

/// Aims the growth's two calls at the functions above, if it is a build we have them for. Call
/// before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    let Some(sets) = larp_game::hooks::hooks(blake3_hex).and_then(|h| h.record_sets.as_ref()) else { return };
    if std::env::var("LARP_RECORD_SETS").is_ok_and(|v| matches!(v.trim(), "0" | "off")) {
        tracing::info!("hook: the title's record sets grow its own way (LARP_RECORD_SETS=0)");
        return;
    }
    // SAFETY: the table is for this exact image (its hash), mapped at `base`; no title code runs yet.
    match unsafe { place(sets, base) } {
        Ok(()) => tracing::debug!("hook: the title's record sets stay inside their 16 bits"),
        Err(e) => tracing::warn!("hook: the title's record sets not patched: {e}"),
    }
}

/// # Safety
/// `base` is where the title's image is mapped, and nothing of it runs.
unsafe fn place(sets: &RecordSets, base: usize) -> Result<(), String> {
    for (rva, code) in [sets.grow, sets.compact, sets.size, sets.kill] {
        // SAFETY: mapped code, by contract.
        if unsafe { std::slice::from_raw_parts((base + rva) as *const u8, code.len()) } != code {
            return Err(format!("other code at title+{rva:#x}"));
        }
    }
    SIZE.store(base + sets.size.0, Ordering::Relaxed);
    COMPACT.store(base + sets.compact.0, Ordering::Relaxed);
    KILL.store(base + sets.kill.0, Ordering::Relaxed);
    let (grow, code) = sets.grow;
    for (rva, hook) in [(sets.size_call, grown as *const () as usize), (sets.compact_call, tidied as *const () as usize)] {
        let old: &[u8; 5] = code[rva - grow..][..5].try_into().expect("five bytes");
        // SAFETY: a call in the function compared above; ours takes what it is called with, and
        // nothing runs in it yet.
        unsafe { larp_loader::call_site(base + rva, old, hook) }.map_err(|e| format!("title+{rva:#x}: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_NOACCESS, VirtualAlloc};

    const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

    #[test]
    fn records_that_do_not_add_up_are_told() {
        let mut used = vec![0u8; 0x50];
        (used[14], used[15], used[0x30 + 14], used[0x30 + 15]) = (0x30, GATHERS, 0x20, 3);
        assert_eq!(records(&used, 2), Some(vec![Record { at: 0, bytes: 0x30, kind: GATHERS }, Record { at: 0x30, bytes: 0x20, kind: 3 }]));
        assert_eq!(records(&used, 1), None);
        assert_eq!(records(&used, 3), None);
        used[14] = 8;
        assert_eq!(records(&used, 2), None);
    }

    #[test]
    fn the_oldest_that_gather_go_first() {
        // Newest first: 5 and 2 gather, 4 and 1 do not, 3 was taken out before.
        let all: Vec<Record> = [GATHERS, 3, 0, GATHERS, 7].iter().enumerate().map(|(i, &kind)| Record { at: i * 32, bytes: 32, kind }).collect();
        assert!(to_go(&all, 128).is_empty());
        assert_eq!(to_go(&all, 96), [96]);
        assert_eq!(to_go(&all, 64), [96, 0]);
        assert_eq!(to_go(&all, 40), [96, 0, 128]);
        assert_eq!(to_go(&all, 0), [96, 0, 128, 32]);
    }

    // What the title's growth calls, written here: its allocator, its copy, its growth of sizes and
    // its compaction. Each buffer has `BEFORE` bytes of ours before it, for what is written there.
    const BEFORE: usize = 0x1_0000;
    extern "system" fn alloc(bytes: usize) -> *mut u8 {
        let all = Vec::leak(vec![0xEEu8; BEFORE + bytes + 16]);
        // SAFETY: inside what was made.
        unsafe { all.as_mut_ptr().add(BEFORE) }
    }
    extern "system" fn free(_: *mut u8) {}
    extern "system" fn copy(to: *mut u8, from: *const u8, bytes: usize) -> *mut u8 {
        // SAFETY: as the growth calls it; the buffers never overlap.
        unsafe { std::ptr::copy_nonoverlapping(from, to, bytes) };
        to
    }
    extern "system" fn doubled(now: u32) -> u32 {
        if now == 0 { 256 } else if now > 0x3FF { now + 256 } else { 2 * now }
    }
    extern "system" fn classed(size: u32) -> u32 {
        size
    }
    extern "system" fn compacted(set: *mut Set) {
        // SAFETY: a set of the test's.
        unsafe {
            let used = usize::from((*set).used);
            let first = (*set).buffer.add(usize::from((*set).size) - used);
            let old = std::slice::from_raw_parts(first, used).to_vec();
            let live: Vec<Record> = records(&old, usize::from((*set).count)).expect("whole").into_iter().filter(|r| r.kind != 0).collect();
            let bytes: usize = live.iter().map(|r| r.bytes).sum();
            if bytes == used {
                return;
            }
            let size = (bytes & !0xFF) + 256;
            let buffer = alloc(size);
            let mut to = size - bytes;
            for r in &live {
                std::ptr::copy_nonoverlapping(old.as_ptr().add(r.at), buffer.add(to), r.bytes);
                to += r.bytes;
            }
            ((*set).buffer, (*set).size, (*set).used, (*set).count) = (buffer, size as u16, bytes as u16, live.len() as u16);
        }
    }

    /// The title's own growth and `kill` in an image of nothing else, filled one record at a time
    /// as the title does: past 64 KB the title's writes before the buffer, and with our two calls
    /// it never does, however many come.
    #[test]
    fn the_titles_growth_wraps_and_ours_does_not() {
        let sets = larp_game::hooks::hooks(BUILD).expect("the build").record_sets.as_ref().expect("the build's sets");
        // SAFETY: a reserved range with the pages used in it committed; the growth calls only what
        // is put there.
        unsafe {
            let base = VirtualAlloc(std::ptr::null(), 0x600_0000, MEM_RESERVE, PAGE_NOACCESS) as usize;
            assert_ne!(base, 0);
            let put = |rva: usize, code: &[u8]| {
                assert!(!VirtualAlloc((base + rva) as *const _, code.len(), MEM_COMMIT, PAGE_EXECUTE_READWRITE).is_null());
                std::ptr::copy_nonoverlapping(code.as_ptr(), (base + rva) as *mut u8, code.len());
            };
            let jump = |rva: usize, to: usize| {
                // mov rax, to; jmp rax.
                let mut code = [0x48, 0xB8, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xE0];
                code[2..10].copy_from_slice(&to.to_le_bytes());
                put(rva, &code);
            };
            for (rva, code) in [sets.grow, sets.size, sets.kill, sets.compact] {
                put(rva, code);
            }
            jump(0x13_79F0, alloc as *const () as usize);
            jump(0x1_8CE0, free as *const () as usize);
            jump(0x5F4_0560, copy as *const () as usize);
            jump(0x4DA_2FC0, doubled as *const () as usize);
            jump(0x4DA_2FE0, classed as *const () as usize);
            let grow = std::mem::transmute::<usize, extern "system" fn(*mut Set, u32)>(base + sets.grow.0);
            // Puts `n` records of kind 0x1A; gives the first put that left the buffer.
            let fill = |set: &mut Set, n: u32| -> Option<u32> {
                (0..n).find(|&i| {
                    grow(set, 0x30);
                    set.count += 1;
                    if set.used > set.size || set.size == 0 {
                        return true;
                    }
                    let record = set.buffer.add(usize::from(set.size) - usize::from(set.used));
                    std::ptr::write_bytes(record, 0, 0x30);
                    record.cast::<u32>().write_unaligned(i);
                    (record.add(14).write(0x30), record.add(15).write(GATHERS));
                    false
                })
            };
            let empty = || Set { _0: 0, buffer: std::ptr::null_mut(), _10: [0; 0x14], count: 0, used: 0, size: 0 };

            // Another build: one byte differs, and nothing is written.
            let odd = (base + sets.kill.0 + 30) as *mut u8;
            let was = odd.read();
            odd.write(was ^ 1);
            assert!(place(sets, base).is_err());
            assert_eq!(std::slice::from_raw_parts((base + sets.grow.0) as *const u8, sets.grow.1.len()), sets.grow.1);
            odd.write(was);

            // The title's, with a compaction that finds nothing to take out.
            let compact_was = std::slice::from_raw_parts((base + sets.compact.0) as *const u8, 16).to_vec();
            jump(sets.compact.0, compacted as *const () as usize);
            let at = fill(&mut empty(), 2000).expect("the title's size wraps");
            assert!((1340..=1365).contains(&at), "at record {at}");

            // Ours: placed over the title's bytes, then the same compaction behind it.
            put(sets.compact.0, &compact_was);
            place(sets, base).expect("placed");
            jump(sets.compact.0, compacted as *const () as usize);
            let mut set = empty();
            assert_eq!(fill(&mut set, 5000), None);
            let used = usize::from(set.used);
            assert!(used <= MOST && used <= usize::from(set.size));
            let first = set.buffer.add(usize::from(set.size) - used);
            let all = records(std::slice::from_raw_parts(first, used), usize::from(set.count)).expect("whole");
            // The newest are there, in their order.
            for (i, r) in all.iter().enumerate() {
                assert_eq!(first.add(r.at).cast::<u32>().read_unaligned(), 4999 - i as u32);
            }
            assert!(all.len() * 0x30 + 0x30 >= KEPT - 0x30);

            // A whole other set at once: the old records make way for it.
            grow(&mut set, 0xC000);
            assert!(usize::from(set.used) <= MOST && set.used >= 0xC000 && set.used <= set.size);
            // Nearly full with few records: the size is held to 16 bits.
            assert_eq!(grown(0xFF80, 0xFF90), 0xFFF0);
            assert_eq!(grown(0xFF80, 0xFFFF), 0xFFFF);
            assert_eq!(grown(0x4000, 0x4010), 0x4100);
        }
    }
}
