//! mimalloc, the process's own allocator (`crate::HEAP`): what it
//! says it has committed ([`figures`]), and its freed pages given back
//! ([`give_back`]).
//!
//! One setting is not mimalloc's own ([`named`]): a page's memory is committed
//! as its blocks are handed out, not whole. Windows counts what is committed
//! against its limit, used or not, and PCs of 16 GB run into it. In the city on
//! an RX 5700 XT 604 MB were held and not in use with it, 1,074 without, at the
//! same frame time. It is a setting of larp, vodka (which credits DarlingLucia
//! and MiniXS) and Larp-Navi; `MIMALLOC_PAGE_COMMIT_ON_DEMAND=0` in the
//! environment takes it back.
//!
//! The delay is as it was. Those projects have freed pages go back after 200 ms
//! in place of a second
//! (`MIMALLOC_PURGE_DELAY=200`): measured apart from the game, that gave
//! memory back half a second sooner, and the slowest hundredth of the frames'
//! work took five times as long, the pages being taken again and again. This
//! version would keep them four times the delay; the layer has it at once
//! ([`ARENA_PURGE_MULT`]), as the version before did. A freed block of 32 MB or
//! more goes back as it is freed, by the thread that frees it.
//!
//! The option numbers and the layout of [`Stats`] are those of mimalloc
//! 3.7.3, which `libmimalloc-sys` 3.7.3 builds (`mimalloc/include`,
//! `mimalloc.h` and `mimalloc-stats.h`): look at them again with another
//! version, which `Cargo.toml` therefore names exactly. (Its `mi_process_info` gives, on Windows, the commit of the whole
//! process and not mimalloc's.)

use std::ffi::{c_int, c_long, c_void};

const PURGE_DELAY: c_int = 15;
const ARENA_PURGE_MULT: c_int = 24;
const PAGE_COMMIT_ON_DEMAND: c_int = 40;

/// `mi_stat_count_t`.
#[repr(C)]
struct Count {
    _total: i64,
    peak: i64,
    current: i64,
}

/// `mi_stats_t`, version 7. mimalloc fills it only where size and version
/// are its own.
#[repr(C)]
struct Stats {
    size: usize,
    version: usize,
    _pages: Count,
    _reserved: Count,
    committed: Count,
    _more: [u64; 551],
}
const _: () = assert!(size_of::<Stats>() == 4496 && std::mem::offset_of!(Stats, committed) == 64);
const STATS_VERSION: usize = 7;
const NAME: &str = "mimalloc 3.7.3";

unsafe extern "C" {
    fn mi_option_set_default(option: c_int, value: c_long);
    #[cfg(test)]
    fn mi_version() -> c_int;
    fn mi_option_get(option: c_int) -> c_long;
    // (`mi_subproc_id_t` is a structure of one pointer, which the x64
    // convention hands over as the pointer.)
    fn mi_collect(force: bool);
    fn mi_subproc_main() -> *mut c_void;
    fn mi_subproc_stats_get_exclusive(process: *mut c_void, stats: *mut Stats) -> bool;
}

/// Commits pages as they are used (module notes) and tells the layer how to
/// ask mimalloc. At the start of `main`: mimalloc reads the setting at each
/// new page.
pub(crate) fn named() {
    // SAFETY: options of this version, plain numbers; one set in the
    // environment stays.
    unsafe {
        mi_option_set_default(PAGE_COMMIT_ON_DEMAND, 1);
        mi_option_set_default(ARENA_PURGE_MULT, 1);
    }
    larp_gpu::ownheap::backed_by(larp_gpu::ownheap::Allocator { figures, give_back });
}

/// Returns freed pages to Windows now. A forced collect covers the pages the
/// calling thread owns and every page that lies free in the arenas, whichever
/// thread freed it; pages other threads keep for their next blocks stay. Safe
/// beside threads that allocate: it claims a free range before it decommits.
fn give_back() {
    // mimalloc does nothing for a thread that never had a block from it.
    drop(std::hint::black_box(Box::new(0u8)));
    // SAFETY: a plain call, for any thread at any time.
    unsafe { mi_collect(true) };
}

/// What mimalloc has committed: a copy of its counters, no walk and no lock.
fn figures() -> Option<larp_gpu::ownheap::Figures> {
    // SAFETY: plain numbers, for which zero is a value.
    let mut stats: Stats = unsafe { std::mem::zeroed() };
    (stats.size, stats.version) = (size_of::<Stats>(), STATS_VERSION);
    // SAFETY: a structure of the size it says.
    if !unsafe { mi_subproc_stats_get_exclusive(mi_subproc_main(), &mut stats) } {
        return None;
    }
    // SAFETY: options of this version.
    let [purge, times, on_demand] = [PURGE_DELAY, ARENA_PURGE_MULT, PAGE_COMMIT_ON_DEMAND].map(|o| unsafe { mi_option_get(o) });
    Some(larp_gpu::ownheap::Figures {
        committed: stats.committed.current.max(0) as u64,
        most: stats.committed.peak.max(0) as u64,
        purge_ms: i64::from(purge) * i64::from(times),
        on_demand: on_demand != 0,
        name: NAME,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHILD: &str = "LARP_TEST_OWNHEAP_CHILD";

    /// Run by the test below in a process of its own.
    #[test]
    fn child() {
        if let Ok(want) = std::env::var(CHILD) {
            named();
            let f = figures().expect("mimalloc knows the structure by its size and version");
            // SAFETY: a plain call.
            let v = unsafe { mi_version() };
            assert_eq!(f.name, format!("mimalloc {}.{}.{}", v / 10_000, v / 100 % 100, v % 100));
            assert_eq!(format!("{} {}", f.purge_ms, f.on_demand), want);
        }
    }

    #[test]
    fn the_settings_are_in_force_and_the_environment_wins() {
        let child = |set: &[(&str, &str)], want: &str| {
            let mut run = std::process::Command::new(std::env::current_exe().unwrap());
            run.args(["--exact", "ownheap::tests::child", "--nocapture"]);
            run.env_remove("MIMALLOC_PURGE_DELAY").env_remove("MIMALLOC_PAGE_COMMIT_ON_DEMAND");
            run.env(CHILD, want).envs(set.iter().copied());
            let out = run.output().unwrap();
            let said = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && said.contains("1 passed"), "{set:?}: {said}");
        };
        child(&[], "1000 true");
        child(&[("MIMALLOC_PURGE_DELAY", "200")], "200 true");
        child(&[("MIMALLOC_PURGE_DELAY", "50"), ("MIMALLOC_PAGE_COMMIT_ON_DEMAND", "0")], "50 false");
        child(&[("MIMALLOC_ARENA_PURGE_MULT", "4")], "4000 true");
    }

    #[test]
    fn what_is_committed_and_in_use_follows_a_large_block() {
        const SIZE: usize = 256 << 20;
        let (before, tally) = (figures().unwrap(), larp_gpu::tally());
        let block = std::hint::black_box(vec![1u8; SIZE]);
        let (with, counted) = (figures().unwrap(), larp_gpu::tally());
        // (Other tests free meanwhile, hence the half.)
        assert!(with.committed >= before.committed + SIZE as u64 / 2, "{before:?} {with:?}");
        assert!(with.most >= with.committed);
        assert!(counted.live >= tally.live + SIZE as u64 / 2, "{tally:?} {counted:?}");
        drop(block);
    }

    /// Run by the test below in a process of its own, where nothing else
    /// allocates.
    #[test]
    fn child_gives_back() {
        const SIZE: usize = 256 << 20;
        if std::env::var_os(CHILD).is_none() {
            return;
        }
        let before = figures().unwrap().committed;
        // (Blocks of 4 MB: one of 32 or more goes back as it is freed.)
        drop(std::hint::black_box((0..SIZE >> 22).map(|_| vec![1u8; 4 << 20]).collect::<Vec<_>>()));
        let held = figures().unwrap().committed;
        assert!(held >= before + SIZE as u64, "freed, and still held: {before} {held}");
        // On another thread than freed it.
        std::thread::spawn(give_back).join().unwrap();
        let after = figures().unwrap().committed;
        assert!(after < before + (8 << 20), "{before} {held} {after}");
    }

    #[test]
    fn pages_another_thread_freed_go_back_at_once() {
        let mut run = std::process::Command::new(std::env::current_exe().unwrap());
        run.args(["--exact", "ownheap::tests::child_gives_back", "--nocapture"]).env(CHILD, "").env("MIMALLOC_PURGE_DELAY", "60000");
        let out = run.output().unwrap();
        assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }
}
