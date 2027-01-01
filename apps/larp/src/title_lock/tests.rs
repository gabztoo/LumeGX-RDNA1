use super::*;
use std::cell::UnsafeCell;
use std::sync::Barrier;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use windows_sys::Win32::System::Threading::{
    CreateSemaphoreW, GetCurrentProcess, GetCurrentThread, INFINITE, ReleaseSemaphore, SetProcessAffinityMask, SetThreadPriority, THREAD_PRIORITY_HIGHEST, THREAD_PRIORITY_NORMAL, WaitForSingleObject,
};

const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// As the title sets one up.
fn fresh() -> Lock {
    Lock { word: AtomicU64::new(NOBODY), _semaphore: AtomicU64::new(127), times: AtomicU32::new(0), _pad: [0; 2], looks: 1000 }
}

/// The title's look without waiting (title+0x54F50F0), which stays its own.
fn titles_try(lock: &Lock) -> bool {
    // SAFETY: no arguments.
    let me = u64::from(unsafe { GetCurrentThreadId() }) << 32;
    let now = lock.word.load(Ordering::Relaxed);
    if now & !LOW == me {
        lock.times.fetch_add(1, Ordering::Relaxed);
        return true;
    }
    let taken = now == NOBODY && lock.word.compare_exchange(NOBODY, me + 1, Ordering::AcqRel, Ordering::Relaxed).is_ok();
    if taken {
        lock.times.store(1, Ordering::Relaxed);
    }
    taken
}

#[test]
fn the_fields_lie_where_the_title_has_them() {
    assert_eq!(size_of::<Lock>(), 32);
    assert_eq!([std::mem::offset_of!(Lock, word), std::mem::offset_of!(Lock, times), std::mem::offset_of!(Lock, looks)], [0, 0x10, 0x1C]);
}

#[test]
fn taken_several_times_and_given_as_often() {
    let lock = fresh();
    for _ in 0..3 {
        lock.take();
    }
    assert_eq!(lock.times.load(Ordering::Relaxed), 3);
    let other = || std::thread::scope(|s| s.spawn(|| titles_try(&lock) && { lock.give(); true }).join().unwrap());
    for _ in 0..3 {
        assert!(!other());
        lock.give();
    }
    assert_eq!(lock.word.load(Ordering::Relaxed), NOBODY);
    assert!(other());
    assert_eq!(lock.word.load(Ordering::Relaxed), NOBODY);
}

/// Not set up yet: neither function touches it.
#[test]
fn one_not_set_up_is_left_alone() {
    let lock = fresh();
    lock.word.store(0, Ordering::Relaxed);
    let at = &raw const lock as usize;
    take_made(at);
    give_made(at);
    assert_eq!((lock.word.load(Ordering::Relaxed), lock.times.load(Ordering::Relaxed)), (0, 0));
}

/// Given while another sleeps for it, the lock is free at once for whoever runs, and the sleeper
/// has it in the end.
#[test]
fn a_running_thread_is_not_sent_to_the_end_of_the_line() {
    let lock = fresh();
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        lock.take();
        s.spawn(|| {
            lock.take();
            done.store(true, Ordering::Relaxed);
            lock.give();
        });
        while lock.word.load(Ordering::Relaxed) & LOW != AWAITED {
            std::thread::yield_now();
        }
        std::thread::sleep(Duration::from_millis(5));
        // As `give`, up to the wake: what others find then.
        assert_eq!(lock.times.swap(0, Ordering::Relaxed), 1);
        assert_eq!(lock.word.swap(NOBODY, Ordering::Release) & LOW, AWAITED);
        assert!(titles_try(&lock), "free for the one that runs");
        // SAFETY: the address alone is used.
        unsafe { WakeByAddressSingle((&raw const lock.word).cast()) };
        std::thread::sleep(Duration::from_millis(20));
        assert!(!done.load(Ordering::Relaxed), "the woken one waits while it is held");
        assert_eq!(lock.word.load(Ordering::Relaxed) & LOW, AWAITED, "and has said so");
        lock.give();
    });
    assert!(done.load(Ordering::Relaxed));
    assert_eq!(lock.word.load(Ordering::Relaxed), NOBODY);
}

/// The lock is given and the wake goes to nobody (as to a sleeper that gets no processor): the others, more
/// than there are processors, look for themselves and all have it in turn.
#[test]
fn sleepers_that_nobody_wakes_find_it_free() {
    let lock = fresh();
    let threads = 2 * std::thread::available_parallelism().map_or(8, |n| n.get());
    let (coming, done) = (AtomicU64::new(0), AtomicU64::new(0));
    std::thread::scope(|s| {
        lock.take();
        for _ in 0..threads {
            s.spawn(|| {
                coming.fetch_add(1, Ordering::Relaxed);
                lock.take();
                done.fetch_add(1, Ordering::Relaxed);
                // Given without a wake as well: each finds it by its own clock.
                assert_eq!(lock.times.swap(0, Ordering::Relaxed), 1);
                assert_eq!(lock.word.swap(NOBODY, Ordering::Release) >> 32, u64::from(unsafe { GetCurrentThreadId() }));
            });
        }
        while coming.load(Ordering::Relaxed) < threads as u64 || lock.word.load(Ordering::Relaxed) & LOW != AWAITED {
            std::thread::yield_now();
        }
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(done.load(Ordering::Relaxed), 0, "nobody has it while it is held");
        assert_eq!(lock.times.swap(0, Ordering::Relaxed), 1);
        assert_eq!(lock.word.swap(NOBODY, Ordering::Release) & LOW, AWAITED);
        let since = Instant::now();
        while done.load(Ordering::Relaxed) < threads as u64 && since.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let had_it = done.load(Ordering::Relaxed);
        // So that a failure ends the test instead of standing still.
        // SAFETY: the address alone is used.
        while done.load(Ordering::Relaxed) < threads as u64 {
            unsafe { WakeByAddressSingle((&raw const lock.word).cast()) };
            std::thread::yield_now();
        }
        assert_eq!(had_it, threads as u64, "sleepers were left behind");
    });
    assert_eq!(lock.word.load(Ordering::Relaxed), NOBODY);
}

/// More threads than processors, every way in, held for uneven times: one at a time, nobody left
/// asleep, and free at the end.
#[test]
fn many_threads_never_share_it_and_none_is_forgotten() {
    struct Shared(UnsafeCell<[u64; 8]>);
    // SAFETY: touched under the lock alone, which is what is tested.
    unsafe impl Sync for Shared {}
    let threads = 3 * std::thread::available_parallelism().map_or(8, |n| n.get());
    const ROUNDS: u64 = 4000;
    let (lock, shared, start) = (fresh(), Shared(UnsafeCell::new([0; 8])), Barrier::new(threads));
    std::thread::scope(|s| {
        for t in 0..threads as u64 {
            let (lock, shared, start) = (&lock, &shared, &start);
            s.spawn(move || {
                let at = lock as *const Lock as usize;
                start.wait();
                for i in 0..ROUNDS {
                    match (t + i) % 5 {
                        0 => while !titles_try(lock) { std::thread::yield_now() },
                        1 => take_made(at),
                        _ => take(at),
                    }
                    let twice = i % 7 == 0;
                    if twice {
                        take(at);
                    }
                    // SAFETY: this thread has the lock.
                    let all = unsafe { &mut *shared.0.get() };
                    assert!(all.iter().all(|&n| n == all[0]), "somebody else was in");
                    for n in all.iter_mut() {
                        *n += 1;
                    }
                    if (t * 31 + i) % 512 == 0 {
                        std::thread::yield_now();
                    }
                    if twice {
                        give(at);
                    }
                    if i % 3 == 0 { give_made(at) } else { give(at) }
                }
            });
        }
    });
    // SAFETY: all threads are done.
    assert_eq!(unsafe { *shared.0.get() }, [threads as u64 * ROUNDS; 8]);
    assert_eq!(lock.word.load(Ordering::Relaxed), NOBODY);
}

/// The places in the executable `LARP_TITLE_EXE` names hold what the table says, and one other
/// place's code keeps all four from being written.
#[test]
fn the_places_are_compared_before_any_is_written() {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_NOACCESS, VirtualAlloc};
    let of = larp_game::hooks::hooks(BUILD).expect("the build").title_lock.as_ref().expect("the build's lock");
    let places = [of.take, of.give, of.take_made, of.give_made];
    // SAFETY: a reserved range with the pages used in it committed; the code put there is ours alone.
    unsafe {
        let base = VirtualAlloc(std::ptr::null(), 0x4E0_0000, MEM_RESERVE, PAGE_NOACCESS) as usize;
        assert_ne!(base, 0);
        for (rva, code) in places {
            assert!(!VirtualAlloc(((base + rva) & !0xFFF) as *const _, 0x2000, MEM_COMMIT, PAGE_EXECUTE_READWRITE).is_null());
            std::ptr::copy_nonoverlapping(code.as_ptr(), (base + rva) as *mut u8, code.len());
        }
        let last = (base + of.give_made.0) as *mut u8;
        *last ^= 1;
        assert!(place(of, base).is_err());
        for (rva, code) in &places[..3] {
            assert_eq!(std::slice::from_raw_parts((base + rva) as *const u8, code.len()), *code);
        }
        *last ^= 1;
        place(of, base).expect("placed");
        let lock = fresh();
        let call = |rva: usize| std::mem::transmute::<usize, extern "system" fn(usize)>(base + rva)(&raw const lock as usize);
        call(of.take.0);
        call(of.take_made.0);
        assert_eq!(lock.times.load(Ordering::Relaxed), 2);
        call(of.give.0);
        call(of.give_made.0);
        assert_eq!(lock.word.load(Ordering::Relaxed), NOBODY);
    }
}

/// The title's way, as read: whoever comes while somebody waits goes to the end of the line, and a
/// thread woken by its semaphore has the lock from the moment it was given.
struct HandedOn {
    word: AtomicU64,
    semaphore: usize,
}

impl HandedOn {
    fn new() -> HandedOn {
        // SAFETY: no name, no attributes.
        let semaphore = unsafe { CreateSemaphoreW(std::ptr::null(), 0, i32::MAX, std::ptr::null()) } as usize;
        HandedOn { word: AtomicU64::new(0), semaphore }
    }
    fn take(&self) {
        for _ in 0..1000 {
            if self.word.compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed).is_ok() {
                return;
            }
            std::hint::spin_loop();
        }
        if self.word.fetch_add(1, Ordering::AcqRel) > 0 {
            // SAFETY: the semaphore made above.
            unsafe { WaitForSingleObject(self.semaphore as _, INFINITE) };
        }
    }
    fn give(&self) {
        if self.word.fetch_sub(1, Ordering::AcqRel) > 1 {
            // SAFETY: as above.
            unsafe { ReleaseSemaphore(self.semaphore as _, 1, std::ptr::null_mut()) };
        }
    }
}

/// Not a test of right or wrong: a heap's lock on 12 processors, all of them busy, in the title's
/// way and in ours. `cargo test -p larp title_lock::tests::bench -- --ignored --nocapture`.
#[test]
#[ignore = "a bench: busy on 12 processors for some seconds, and it binds the process to them"]
fn bench_of_both_ways() {
    // SAFETY: this process and this thread.
    unsafe { SetProcessAffinityMask(GetCurrentProcess(), 0xFFF) };
    let number = |name: &str, or: u64| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(or);
    let (hold, between) = (number("HOLD_NS", 1000), number("BETWEEN_NS", 30_000));
    let run = |name: &str, take: &(dyn Fn() + Sync), give: &(dyn Fn() + Sync)| {
        let (stop, rounds, longest) = (AtomicBool::new(false), AtomicU64::new(0), AtomicU64::new(0));
        let (waited, long) = (AtomicU64::new(0), AtomicU64::new(0));
        let spin = |ns: u64| {
            let since = Instant::now();
            while (since.elapsed().as_nanos() as u64) < ns {
                std::hint::spin_loop();
            }
        };
        std::thread::scope(|s| {
            // Six that record, ahead of all others and at work three quarters of the time; six beside them.
            for i in 0..12 {
                let stop = &stop;
                s.spawn(move || {
                    // SAFETY: this thread.
                    unsafe { SetThreadPriority(GetCurrentThread(), if i < 6 { THREAD_PRIORITY_HIGHEST } else { THREAD_PRIORITY_NORMAL }) };
                    while !stop.load(Ordering::Relaxed) {
                        spin(3_000_000);
                        if i < 6 {
                            std::thread::sleep(Duration::from_millis(1));
                        }
                    }
                });
            }
            for t in 0..13u64 {
                let (stop, rounds, longest, waited, long) = (&stop, &rounds, &longest, &waited, &long);
                s.spawn(move || {
                    let mut i = t;
                    while !stop.load(Ordering::Relaxed) {
                        i = i.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                        spin(between / 2 + (i >> 32) % between);
                        let since = Instant::now();
                        take();
                        let us = since.elapsed().as_micros() as u64;
                        longest.fetch_max(us, Ordering::Relaxed);
                        waited.fetch_add(us, Ordering::Relaxed);
                        long.fetch_add(u64::from(us > 1000), Ordering::Relaxed);
                        spin(hold);
                        give();
                        rounds.fetch_add(1, Ordering::Relaxed);
                    }
                });
            }
            std::thread::sleep(Duration::from_secs(4));
            stop.store(true, Ordering::Relaxed);
        });
        let [rounds, waited, long, longest] = [&rounds, &waited, &long, &longest].map(|n| n.load(Ordering::Relaxed));
        println!("{name}: {rounds} rounds, {} ms waited, {long} waits over 1 ms, the longest {longest} us", waited / 1000);
    };
    let (title, ours) = (HandedOn::new(), fresh());
    for _ in 0..3 {
        run("handed on", &|| title.take(), &|| title.give());
        run("free at once", &|| ours.take(), &|| ours.give());
    }
}
