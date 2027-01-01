//! The title's memory-gate store under lgx (`larp_game::hooks::GateStore`).
//!
//! The title makes an 8-byte word in `D3D12XboxCreateDevice` (0x142478440: `word = alloc(8, 8); *word = counter`, its
//! address kept at 0x1475E75D0), puts card waits on it in its lists (0x14031A6F0 → `ctx_wait_frame_counter`
//! 0x142484AD0: `wait(word, 7 = GREATER_EQUAL, counter)`), and releases them from the CPU once a frame (0x14044B6B0:
//! `*word = counter`, through the arena system's callback 0x142678250). Nothing on the card writes the word, so a
//! gate on it is served only when lgx's hold line reads it again (`lgx_gpu::sub`): at another queue's writes, a CPU
//! fence signal, a completion point, or the completion thread's 100 ms tick. A queue held there waits up to a tick
//! for a store that already happened.
//!
//! The store is replaced whole: the same store, then the held gates checked at once.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// Where the title keeps the word's address and the counter, as addresses.
#[derive(Debug, Clone, Copy)]
pub struct GateWord {
    pub word: usize,
    pub counter: usize,
}

static WORD: OnceLock<GateWord> = OnceLock::new();
static STORES: AtomicU64 = AtomicU64::new(0);

/// The replacement is in place over these globals.
pub fn install(word: GateWord) {
    let _ = WORD.set(word);
}

/// The title's store (`*word = counter` if the word exists; returns the word's address, as the title's `rax`), then
/// `feed` with the word and the value stored.
///
/// # Safety
/// `word_at` and `counter_at` are readable u64s; a non-zero value at `word_at` is the address of a writable, aligned
/// u64.
unsafe fn store_with(word_at: usize, counter_at: usize, feed: impl FnOnce(u64, u64)) -> u64 {
    // SAFETY: by contract.
    let word = unsafe { std::ptr::read_volatile(word_at as *const u64) };
    if word == 0 {
        return 0;
    }
    // SAFETY: by contract.
    let value = unsafe { std::ptr::read_volatile(counter_at as *const u64) };
    // SAFETY: by contract; the card side reads the word atomically.
    unsafe { (*(word as *const AtomicU64)).store(value, Ordering::Release) };
    feed(word, value);
    word
}

/// The title's gate store, then lgx's held gates checked (`lgx_gpu::sub::recheck_all`).
pub fn store() -> u64 {
    let Some(w) = WORD.get() else { return 0 };
    // SAFETY: the title's globals in the mapped image; the word is the title's own 8-byte block.
    unsafe {
        store_with(w.word, w.counter, |word, value| {
            if STORES.fetch_add(1, Ordering::Relaxed) == 0 {
                tracing::info!(word = format_args!("{word:#x}"), value, "lgx: first title gate store, held gates checked after each");
            }
            lgx_gpu::sub::recheck_all();
        })
    }
}

#[cfg(test)]
mod tests {
    use super::store_with;

    #[test]
    fn the_store_writes_the_counter_and_feeds_the_layer() {
        let target = std::sync::atomic::AtomicU64::new(3);
        let counter = 42u64;
        let mut word = target.as_ptr() as u64;
        let mut fed = None;
        // SAFETY: locals.
        let r = unsafe { store_with((&raw const word) as usize, (&raw const counter) as usize, |w, v| fed = Some((w, v))) };
        assert_eq!(target.load(std::sync::atomic::Ordering::Acquire), 42);
        assert_eq!(r, word);
        assert_eq!(fed, Some((word, 42)));
        word = 0;
        fed = None;
        // SAFETY: locals.
        let r = unsafe { store_with((&raw const word) as usize, (&raw const counter) as usize, |w, v| fed = Some((w, v))) };
        assert_eq!((r, fed), (0, None), "no word yet: nothing stored, nothing fed");
    }
}
