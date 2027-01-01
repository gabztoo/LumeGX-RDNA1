//! A lock-free pool of owned things: allocator slabs. A pool is
//! a fixed array of pointer slots; `take` swaps a slot to null, `put` fills a null slot with a compare-exchange.
//! Each slot changes hands whole, so there is no ABA. Every thread starts its scan at its own place, so threads
//! rarely meet on a slot. A full pool drops what is put.

use std::cell::Cell;
use std::ffi::c_void;
use std::marker::PhantomData;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};


/// Something a pool can hold as one pointer.
pub trait Pooled: Sized {
    fn into_raw(self) -> *mut c_void;
    /// # Safety
    /// `p` came from [`Pooled::into_raw`] of the same type and is not used again.
    unsafe fn from_raw(p: *mut c_void) -> Self;
}

impl<T> Pooled for Box<T> {
    fn into_raw(self) -> *mut c_void {
        Box::into_raw(self).cast()
    }
    unsafe fn from_raw(p: *mut c_void) -> Self {
        // SAFETY: per the caller, a box `into_raw` gave up.
        unsafe { Box::from_raw(p.cast()) }
    }
}

/// Where this thread starts its scans: threads are numbered as they first use a pool, and spread over the slots.
fn start(slots: usize) -> usize {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    thread_local! {
        static ID: Cell<usize> = const { Cell::new(usize::MAX) };
    }
    let id = ID.with(|id| {
        if id.get() == usize::MAX {
            id.set(NEXT.fetch_add(1, Ordering::Relaxed));
        }
        id.get()
    });
    id.wrapping_mul(37) % slots
}

pub struct Pool<T: Pooled, const N: usize> {
    slots: [AtomicPtr<c_void>; N],
    _held: PhantomData<T>,
}

// SAFETY: the pool hands each `T` to one thread at a time.
unsafe impl<T: Pooled + Send, const N: usize> Send for Pool<T, N> {}
// SAFETY: as above; slots change hands through atomic swaps only.
unsafe impl<T: Pooled + Send, const N: usize> Sync for Pool<T, N> {}

impl<T: Pooled, const N: usize> Default for Pool<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Pooled, const N: usize> Pool<T, N> {
    pub const fn new() -> Self {
        Pool { slots: [const { AtomicPtr::new(null_mut()) }; N], _held: PhantomData }
    }

    /// One thing from the pool, if it holds any.
    #[inline]
    pub fn take(&self) -> Option<T> {
        let s = start(N);
        for i in 0..N {
            let slot = &self.slots[(s + i) % N];
            if slot.load(Ordering::Relaxed).is_null() {
                continue;
            }
            let p = slot.swap(null_mut(), Ordering::Acquire);
            if !p.is_null() {
                // SAFETY: a pointer `put` stored, now ours alone.
                return Some(unsafe { T::from_raw(p) });
            }
        }
        None
    }

    /// Gives `t` back; dropped if the pool is full.
    #[inline]
    pub fn put(&self, t: T) {
        let p = t.into_raw();
        let s = start(N);
        for i in 0..N {
            let slot = &self.slots[(s + i) % N];
            if slot.load(Ordering::Relaxed).is_null()
                && slot.compare_exchange(null_mut(), p, Ordering::Release, Ordering::Relaxed).is_ok()
            {
                return;
            }
        }
        // SAFETY: not stored anywhere: ours to drop.
        drop(unsafe { T::from_raw(p) });
    }

    /// How many things the pool holds now (a snapshot).
    pub fn len(&self) -> usize {
        self.slots.iter().filter(|s| !s.load(Ordering::Relaxed).is_null()).count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl<T: Pooled, const N: usize> Drop for Pool<T, N> {
    fn drop(&mut self) {
        for slot in &self.slots {
            let p = slot.swap(null_mut(), Ordering::Acquire);
            if !p.is_null() {
                // SAFETY: a pointer `put` stored; the pool is going away.
                drop(unsafe { T::from_raw(p) });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};
    use std::time::Instant;

    #[test]
    fn takes_what_was_put_and_drops_when_full() {
        let pool = Pool::<Box<u32>, 4>::new();
        assert!(pool.take().is_none());
        for i in 0..6 {
            pool.put(Box::new(i));
        }
        assert_eq!(pool.len(), 4);
        let mut got: Vec<u32> = std::iter::from_fn(|| pool.take()).map(|b| *b).collect();
        got.sort_unstable();
        assert_eq!(got, [0, 1, 2, 3]);
        assert!(pool.is_empty());
    }

    /// B6: a take and a put per round on 8 threads; reports ns per take (no pass/fail on time: the target, at most
    /// 200 ns a take, is read off the report). Checks that nothing is lost or duplicated.
    #[test]
    fn b6_take_put_under_8_threads() {
        const THREADS: usize = 8;
        const ROUNDS: usize = 200_000;
        let pool = Arc::new(Pool::<Box<u64>, 256>::new());
        for i in 0..64 {
            pool.put(Box::new(i));
        }
        let gate = Arc::new(Barrier::new(THREADS));
        let workers: Vec<_> = (0..THREADS)
            .map(|_| {
                let (pool, gate) = (pool.clone(), gate.clone());
                std::thread::spawn(move || {
                    gate.wait();
                    let t = Instant::now();
                    let mut empty = 0u64;
                    for _ in 0..ROUNDS {
                        match pool.take() {
                            Some(b) => pool.put(b),
                            None => empty += 1,
                        }
                    }
                    (t.elapsed(), empty)
                })
            })
            .collect();
        let results: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
        let slowest = results.iter().map(|r| r.0).max().unwrap();
        let ns = slowest.as_nanos() as f64 / ROUNDS as f64;
        let empty: u64 = results.iter().map(|r| r.1).sum();
        println!("B6: {THREADS} threads, {ns:.1} ns per take+put (slowest thread), {empty} empty takes; target <= 200 ns a take");
        let mut all: Vec<u64> = std::iter::from_fn(|| pool.take()).map(|b| *b).collect();
        all.sort_unstable();
        assert_eq!(all, (0..64).collect::<Vec<_>>());
    }
}
