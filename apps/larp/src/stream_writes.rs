//! The title's writes to streamed chunks that lie in card memory (`LGX_STREAM_ON_CARD`, lgx only): the card reads a copy
//! of them, which has to be told.
//!
//! The title writes a range's cache lines back once the card is to read it (`xmem_cache_writeback_range`): for memory
//! the console's card reads past the CPU's cache, that call is what makes a write count. Ranges outside the chunks in
//! card memory cost a compare.
//!
//! Some writers say nothing ([`larp_game::hooks::StreamWrites`]): those of the records of placed objects, and the unpackers
//! of streamed data. They are detoured, and what they wrote is told after them ([`install_silent`]). So are the title's locks,
//! whose end says what was written (`hooks.rs`), and the vertices of cracked glass (`hooks.rs` `streamed_final`).

use std::sync::atomic::{AtomicUsize, Ordering};

static WRITEBACK: AtomicUsize = AtomicUsize::new(0);

/// The title wrote `[address, address + len)` back.
pub fn told(address: usize, len: usize) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ON.get_or_init(larp_hle::lgx::memory::chunks_on_card) {
        larp_hle::lgx::memory::written(address, len);
    }
}

/// The function has no hook: the chunks stay in RAM.
pub fn not_heard() {
    if larp_hle::lgx::memory::chunks_on_card() {
        larp_hle::lgx::memory::keep_chunks_in_ram("its writes are not told");
    }
}

/// In place of `xmem_cache_writeback_range(address, len)`: the range is written. Then the function.
extern "system" fn written_back(address: usize, len: usize) -> u64 {
    larp_hle::lgx::memory::written(address, len);
    // SAFETY: the function as it was, two arguments; set before the first call can reach here.
    let original: extern "system" fn(usize, usize) -> u64 = unsafe { std::mem::transmute(WRITEBACK.load(Ordering::Acquire)) };
    original(address, len)
}

type Three = extern "system" fn(usize, usize, usize, usize) -> u64;

static TRANSFORM: AtomicUsize = AtomicUsize::new(0);
static HEIGHT: AtomicUsize = AtomicUsize::new(0);
static DISTANCE: AtomicUsize = AtomicUsize::new(0);
static PARTS: AtomicUsize = AtomicUsize::new(0);
static ONE: AtomicUsize = AtomicUsize::new(0);

fn original(of: &AtomicUsize) -> Three {
    // SAFETY: the function as it was, of four arguments or fewer; set before the first call can reach its detour.
    unsafe { std::mem::transmute::<usize, Three>(of.load(Ordering::Acquire)) }
}

/// The field of `T` at `at`.
///
/// # Safety
/// `at` lies in a live object of the title's.
unsafe fn get<T: Copy>(at: usize) -> T {
    // SAFETY: by the caller.
    unsafe { (at as *const T).read_unaligned() }
}

/// Where record `index` of the batch of `entity` is; none where it has no batch or no such record.
///
/// # Safety
/// `entity` is a live entity of the title's.
unsafe fn record(entity: usize, index: usize) -> Option<usize> {
    // SAFETY: by the caller; its batch, if it has one, is alive with it.
    unsafe {
        let batch = get::<usize>(entity + 0x110);
        if batch == 0 || index >= usize::from(get::<u16>(batch + 0x98)) {
            return None;
        }
        Some(get::<usize>(batch + 0x90)).filter(|&r| r != 0).map(|r| r + index * 64)
    }
}

extern "system" fn transform_written(entity: usize, index: usize, matrix: usize, d: usize) -> u64 {
    let result = original(&TRANSFORM)(entity, index, matrix, d);
    // SAFETY: the entity the function just wrote a record of.
    if let Some(at) = unsafe { record(entity, index as u32 as usize) } {
        larp_hle::lgx::memory::written(at, 0x30);
    }
    result
}

extern "system" fn height_written(child: usize, index: usize, up: usize, d: usize) -> u64 {
    let result = original(&HEIGHT)(child, index, up, d);
    let index = index as u32 as usize;
    // SAFETY: as the function reads them: the child, its parent, and the list in its own batch.
    let at = unsafe {
        let (parent, batch) = (get::<usize>(child + 0x80), get::<usize>(child + 0x110));
        if parent == 0 || batch == 0 || index >= usize::from(get::<u16>(batch + 0x88)) {
            return result;
        }
        usize::try_from(get::<i16>(get::<usize>(batch + 0x80) + 2 * index)).ok().and_then(|i| record(parent, i))
    };
    if let Some(at) = at {
        larp_hle::lgx::memory::written(at + 0x2C, 4);
    }
    result
}

extern "system" fn distance_written(child: usize, parent: usize, c: usize, d: usize) -> u64 {
    let result = original(&DISTANCE)(child, parent, c, d);
    // SAFETY: the two entities the function read.
    if let Some(at) = unsafe { usize::try_from(get::<i16>(child + 0x92)).ok().and_then(|i| record(parent, i)) } {
        larp_hle::lgx::memory::written(at + 0x3C, 2);
    }
    result
}

/// Runs an unpacker, then tells what lies between where `stream` wrote to before and after.
fn unpacked(of: &AtomicUsize, a: usize, stream: usize, c: usize, d: usize) -> u64 {
    // SAFETY: the title's stream, alive for the call.
    let to = || unsafe { get::<usize>(stream + 0x18) };
    let from = to();
    let result = original(of)(a, stream, c, d);
    if let Some(len) = to().checked_sub(from) {
        larp_hle::lgx::memory::written(from, len);
    }
    result
}

extern "system" fn parts_unpacked(chunks: usize, stream: usize, c: usize, d: usize) -> u64 {
    unpacked(&PARTS, chunks, stream, c, d)
}

extern "system" fn one_unpacked(kind: usize, stream: usize, c: usize, d: usize) -> u64 {
    unpacked(&ONE, kind, stream, c, d)
}

/// Places the detours of the writers that say nothing. One that is not placed leaves the chunks in RAM. Before the title runs,
/// after `hooks::capacities`, which hooks the end of a lock where the heap is laid out by us.
pub fn install_silent(blake3_hex: &str, base: usize) {
    if !larp_hle::lgx::memory::chunks_on_card() {
        return;
    }
    let hooks = larp_game::hooks::hooks(blake3_hex);
    let Some(w) = hooks.and_then(|h| h.stream_writes) else {
        larp_hle::lgx::memory::keep_chunks_in_ram("no table for this title version");
        return;
    };
    let detours = [
        ("batch_transform", w.batch_transform, transform_written as *const () as usize, &TRANSFORM),
        ("batch_height", w.batch_height, height_written as *const () as usize, &HEIGHT),
        ("batch_distance", w.batch_distance, distance_written as *const () as usize, &DISTANCE),
        ("unpack_parts", w.unpack_parts, parts_unpacked as *const () as usize, &PARTS),
        ("unpack_one", w.unpack_one, one_unpacked as *const () as usize, &ONE),
    ];
    let mut placed = crate::hooks::unlocks_heard(blake3_hex, base);
    for (name, f, hook, original) in detours {
        // SAFETY: the table is for this exact image (its hash), mapped at `base`, and no title code runs yet.
        if let Err(e) = unsafe { larp_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            tracing::warn!("hook: {name} at title+{:#x} not placed: {e} (chunks in card memory)", f.rva);
            placed = false;
        }
    }
    if placed {
        tracing::info!("hook: the writes to streamed memory that the title does not announce are told to the card");
    } else {
        larp_hle::lgx::memory::keep_chunks_in_ram("its writes are not told");
    }
}

/// Places the detour with the switch on, where the heap events' own hook on the same function does not serve
/// (`crate::heap_events`). Before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    if !larp_hle::lgx::memory::chunks_on_card() {
        return;
    }
    let Some(events) = larp_game::hooks::hooks(blake3_hex).and_then(|h| h.heap_events) else {
        larp_hle::lgx::memory::keep_chunks_in_ram("no table for this title version");
        return;
    };
    let f = &events.writeback;
    // SAFETY: the table is for this exact image (its hash), mapped at `base`, and no title code runs yet.
    match unsafe { larp_loader::detour(base + f.rva, f.entry, f.rip_relative, written_back as *const () as usize, &WRITEBACK) } {
        Ok(()) => tracing::debug!("hook: xmem_cache_writeback_range at title+{:#x} (chunks in card memory)", f.rva),
        Err(e) => {
            tracing::warn!("hook: xmem_cache_writeback_range at title+{:#x} not placed: {e} (chunks in card memory)", f.rva);
            larp_hle::lgx::memory::keep_chunks_in_ram("its writes are not told");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_is_found_as_the_title_finds_it() {
        let records = [0u64; 64];
        let (mut entity, mut batch) = ([0u64; 64], [0u64; 64]);
        let at = entity.as_ptr() as usize;
        // SAFETY: an entity and a batch of this test.
        assert_eq!(unsafe { record(at, 0) }, None, "no batch");
        entity[0x110 / 8] = batch.as_ptr() as u64;
        batch[0x90 / 8] = records.as_ptr() as u64;
        batch[0x98 / 8] = 0xFFFF_0000 | 3;
        std::hint::black_box((&mut entity, &mut batch));
        // SAFETY: as above.
        let found = [0, 2, 3].map(|i| unsafe { record(at, i) });
        assert_eq!(found, [Some(records.as_ptr() as usize), Some(records.as_ptr() as usize + 128), None]);
    }

    #[test]
    fn an_unpacker_says_how_far_it_came() {
        extern "system" fn unpack(a: usize, stream: usize, _: usize, _: usize) -> u64 {
            // SAFETY: the stream of this test.
            unsafe { *((stream + 0x18) as *mut usize) += a };
            1
        }
        static OF: AtomicUsize = AtomicUsize::new(0);
        OF.store(unpack as *const () as usize, Ordering::Release);
        let mut stream = [0usize, 0, 0, 0x1000];
        assert_eq!(unpacked(&OF, 0x40, stream.as_mut_ptr() as usize, 0, 0), 1);
        assert_eq!(std::hint::black_box(&stream)[3], 0x1040, "the title's own work is done once");
    }
}
