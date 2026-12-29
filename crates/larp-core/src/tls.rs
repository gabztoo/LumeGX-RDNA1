//! Whether the calling thread has our thread-locals.
//!
//! Windows gives a thread their memory once it has begun, and takes it back before the thread is gone; a
//! thread can also be made without (`THREAD_CREATE_FLAGS_SKIP_THREAD_ATTACH`, some drivers' and debuggers'
//! threads). An exception on such a thread still comes to our handlers, and the first thread-local one of
//! them touches is a fault of its own, which comes to the same handler again, until the stack is gone.

/// Whether a `thread_local!` can be touched here. Asked first by code that runs in whatever thread faults;
/// what then touches one belongs in a function of its own that is not inlined ([`with`]), as the compiler
/// may take the address ahead of the test.
#[cfg(all(windows, target_arch = "x86_64"))]
#[inline]
pub fn here() -> bool {
    unsafe extern "C" {
        /// The image's place in a thread's array, by the C runtime.
        static _tls_index: u32;
    }
    let array: *const usize;
    // SAFETY: a plain load from the thread's block; the array, where there is one, has our image's place.
    unsafe {
        std::arch::asm!("mov {}, gs:[0x58]", out(reg) array, options(nostack, readonly, preserves_flags));
        !array.is_null() && array.add(_tls_index as usize).read() != 0
    }
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
#[inline]
pub fn here() -> bool {
    true
}

/// `f`, which may touch thread-locals, if this thread has them.
#[inline]
pub fn with<R>(f: impl FnOnce() -> R) -> Option<R> {
    #[inline(never)]
    fn apart<R>(f: impl FnOnce() -> R) -> R {
        f()
    }
    here().then(|| apart(f))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_thread_of_ours_has_them() {
        assert!(super::here());
        assert_eq!(super::with(|| 3), Some(3));
    }

    /// As on a thread that ends: its array taken away, for a moment.
    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn a_thread_without_the_array_has_none() {
        thread_local!(static N: std::cell::Cell<u32> = const { std::cell::Cell::new(5) });
        let (mut has, mut got) = (true, Some(1));
        // SAFETY: the array is put back before anything else runs on this thread.
        unsafe {
            let array: usize;
            std::arch::asm!("mov {}, gs:[0x58]", out(reg) array);
            std::arch::asm!("mov gs:[0x58], {}", in(reg) 0usize);
            has &= super::here();
            got = got.and(super::with(|| N.get()));
            std::arch::asm!("mov gs:[0x58], {}", in(reg) array);
        }
        assert!(!has && got.is_none());
        assert_eq!(super::with(|| N.get()), Some(5));
    }
}
