//! The memory that files are read into, kept by each thread from read to read.
//!
//! A new buffer for every read costs its making, its zeroes over all of it and the first touch of
//! its pages, all for bytes the read then writes over. The threads that read are few and read all
//! the time, so each keeps its last buffer, up to [`MOST`]; a larger read has one of its own that
//! goes with it.
//!
//! What a kept buffer holds behind the bytes just read is an older read's. So none of it can be
//! taken for the file's: only [`Memory::bytes`] gives a buffer out, as [`Bytes`], which end where
//! the read ended, and a read that did not get all it wanted gives none. The memory is always
//! initialized: it was zeroed once.

use std::cell::Cell;

/// The largest buffer a thread keeps. In a drive through the city 997 reads of 1,000 were smaller.
const MOST: usize = 1 << 20;
/// Buffers to keep are whole multiples of this.
const STEP: usize = 64 << 10;

thread_local! {
    static KEPT: Cell<Vec<u8>> = const { Cell::new(Vec::new()) };
}

/// A read's memory. Dropped, it is the thread's to use again.
#[derive(Default)]
pub(super) struct Memory(Vec<u8>);

impl Memory {
    /// There is room for `size` bytes from now on; the first `done` stay as they are.
    pub(super) fn holds(&mut self, size: usize, done: usize) {
        if self.0.len() >= size {
            return;
        }
        if done > 0 {
            self.0.resize(size, 0);
            return;
        }
        let kept = KEPT.try_with(Cell::take).unwrap_or_default();
        self.0 = if kept.len() >= size {
            kept
        } else if size <= MOST {
            // The smaller one goes before the new one is made.
            drop(kept);
            vec![0; size.next_multiple_of(STEP)]
        } else {
            let _ = KEPT.try_with(|k| k.set(kept));
            vec![0; size]
        };
    }

    /// `len` bytes from `from` on, to be written.
    pub(super) fn part(&mut self, from: usize, len: usize) -> &mut [u8] {
        &mut self.0[from..from + len]
    }

    /// Nothing but the first `done` bytes is held on to: the PC is short of memory.
    pub(super) fn only(&mut self, done: usize) {
        self.0.truncate(done);
        self.0.shrink_to_fit();
    }

    /// The first `len` bytes, which were read.
    pub(super) fn bytes(self, len: usize) -> Bytes {
        assert!(len <= self.0.len());
        Bytes { memory: self, len }
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        let mine = std::mem::take(&mut self.0);
        if mine.is_empty() || mine.len() > MOST {
            return;
        }
        // (At a thread's end there is no place for it any more: it goes.)
        let _ = KEPT.try_with(|kept| {
            let other = kept.take();
            kept.set(if mine.len() > other.len() { mine } else { other });
        });
    }
}

/// The bytes of a finished read, and no others.
#[derive(Default)]
pub(super) struct Bytes {
    memory: Memory,
    len: usize,
}

impl std::ops::Deref for Bytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.memory.0[..self.len]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept() -> usize {
        let kept = KEPT.take();
        let len = kept.len();
        KEPT.set(kept);
        len
    }

    fn read(size: usize, with: u8) -> Bytes {
        let mut memory = Memory::default();
        memory.holds(size, 0);
        memory.part(0, size).fill(with);
        memory.bytes(size)
    }

    #[test]
    fn a_read_gives_its_own_bytes_out_of_used_memory_as_out_of_new() {
        let mut at = 12345usize;
        for n in 0..500 {
            at = at.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let size = at / 7 % (if n % 50 == 0 { 3 * MOST } else { 90_000 });
            let bytes = read(size, n as u8);
            assert_eq!(bytes.len(), size);
            assert!(bytes.iter().all(|&b| b == n as u8), "read {n}");
            drop(bytes);
            assert!(kept() <= MOST);
        }
    }

    #[test]
    fn a_thread_keeps_one_buffer_and_none_over_the_limit() {
        drop(read(MOST + 1, 1));
        assert_eq!(kept(), 0);
        let first = read(100, 1);
        let place = first.as_ptr();
        // Two at once: the second has its own.
        let second = read(STEP + 1, 2);
        assert_ne!(place, second.as_ptr());
        assert_eq!(first[..], [1; 100]);
        drop(first);
        assert_eq!(kept(), STEP);
        drop(second);
        assert_eq!(kept(), 2 * STEP);
        // A large read leaves the kept one where it is; a small one takes it.
        drop(read(MOST + 1, 3));
        assert_eq!(kept(), 2 * STEP);
        let third = read(7, 4);
        assert_eq!((kept(), &third[..]), (0, &[4u8; 7][..]));
    }

    #[test]
    fn what_is_in_stays_when_a_read_goes_on() {
        let mut memory = Memory::default();
        memory.holds(3000, 0);
        memory.part(0, 1000).fill(9);
        memory.only(1000);
        assert_eq!(memory.0.len(), 1000);
        memory.holds(3000, 1000);
        memory.part(1000, 2000).fill(8);
        let bytes = memory.bytes(3000);
        assert!(bytes[..1000].iter().all(|&b| b == 9) && bytes[1000..].iter().all(|&b| b == 8));
    }

    /// The time of a buffer for each read against the kept one, for the sizes of a drive.
    #[test]
    #[ignore = "a bench: prints times"]
    fn what_a_kept_buffer_saves() {
        // (1,000 reads: 929 to 64 KB, 49 to 256, 18 to 1,024, 4 of 3 MB.)
        let sizes: Vec<usize> = (0..1000usize)
            .map(|i| match i * 617 % 1000 {
                0..929 => 4_000 + i * 11,
                929..978 => 160 << 10,
                978..996 => 600 << 10,
                _ => 3 << 20,
            })
            .collect();
        let from = vec![5u8; 3 << 20];
        for turn in 0..4 {
            let began = std::time::Instant::now();
            for &size in &sizes {
                let mut new = Vec::new();
                new.resize(size, 0u8);
                new.copy_from_slice(&from[..size]);
                std::hint::black_box(&new);
            }
            let new = began.elapsed();
            let began = std::time::Instant::now();
            for &size in &sizes {
                let mut memory = Memory::default();
                memory.holds(size, 0);
                memory.part(0, size).copy_from_slice(&from[..size]);
                std::hint::black_box(&*memory.bytes(size));
            }
            println!("turn {turn}: 1,000 reads with a new buffer each {new:?}, with the kept one {:?}", began.elapsed());
        }
    }
}
