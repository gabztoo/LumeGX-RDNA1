//! Frame generation stays off while Windows has next to no commit left.
//!
//! What generates frames makes its heaps, textures and pipelines at the first
//! frame it is given, and AMD's runtime does not look at all of what it asked
//! for: with the commit gone a descriptor heap is refused, it reads through the
//! null it got, and the game ends in its library. So under [`Limits::least`]
//! bytes of commit left the generator goes off, which gives back what it holds,
//! and it comes on again with [`TAKES`] over that left for [`BACK_AFTER_MS`]:
//! what it takes itself, so that making it again does not end it again. (Twice
//! the least was asked for once, which a PC of 16 GB may never see again in play.) Looked at
//! once a present of the title's while frames are asked for, one call.
//!
//! `LARP_FG_LEAST_COMMIT` (MB, 1024; 0: never off for it). Not under Wine, whose
//! commit figures are not Windows'.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// How long there must be enough again before it comes back.
const BACK_AFTER_MS: u64 = 10_000;

/// As much as a generator takes with our pictures for it: 265 MB at 1080p and 430 at 4K
/// with FSR 2x, 630 with MVFG 4x at 4K, by the ignored test below (NVIDIA's not measured). FSR to 60 frames
/// at 4K comes to about 660 by the sizes of its textures.
const TAKES: u64 = 768 << 20;

const DEFAULT_MB: u64 = crate::commitmem::CRITICAL_UNDER >> 20;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Limits {
    least: u64,
    enough: u64,
}

impl Limits {
    /// By the variable's text; `None`: never off for it.
    fn of(text: Option<&str>) -> Option<Limits> {
        let mb = text.and_then(|t| t.trim().parse().ok()).unwrap_or(DEFAULT_MB);
        (mb != 0).then_some(Limits { least: mb << 20, enough: (mb << 20) + TAKES })
    }
}

#[derive(Default)]
struct Watch {
    short: bool,
    /// Since when there is enough again.
    enough_since: Option<u64>,
}

impl Watch {
    /// Whether it is short with `left` bytes left at `now` ms (0: not known, as it was).
    fn step(&mut self, limits: Limits, left: u64, now: u64) -> bool {
        if left == 0 {
            return self.short;
        }
        if left < limits.least {
            (self.short, self.enough_since) = (true, None);
        } else if self.short && left >= limits.enough {
            let since = *self.enough_since.get_or_insert(now);
            if now.saturating_sub(since) >= BACK_AFTER_MS {
                (self.short, self.enough_since) = (false, None);
            }
        } else {
            self.enough_since = None;
        }
        self.short
    }
}

/// The last answer, for the settings menu.
static SHORT: AtomicBool = AtomicBool::new(false);

/// Whether it is off for want of commit, as last looked at.
pub(crate) fn off() -> bool {
    SHORT.load(Relaxed)
}

fn limits() -> Option<Limits> {
    static LIMITS: OnceLock<Option<Limits>> = OnceLock::new();
    *LIMITS.get_or_init(|| {
        if crate::host::on_wine() {
            return None;
        }
        Limits::of(std::env::var("LARP_FG_LEAST_COMMIT").ok().as_deref())
    })
}

/// Looks, at a present of the title's: whether no frames are to be generated.
/// A change is said.
pub(crate) fn short() -> bool {
    static WATCH: Mutex<Watch> = Mutex::new(Watch { short: false, enough_since: None });
    let Some(limits) = limits() else { return false };
    let left = crate::commitmem::left();
    let mut watch = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    let was = watch.short;
    let short = watch.step(limits, left, crate::host::now_ms());
    if short != was {
        SHORT.store(short, Relaxed);
        if short {
            tracing::warn!(
                "frame generation: off, Windows has {} MB of memory left to give out (RAM and page file; under {} MB); back once \
                 {} MB are left for {} s (LARP_FG_LEAST_COMMIT)",
                left >> 20,
                limits.least >> 20,
                limits.enough >> 20,
                BACK_AFTER_MS / 1000
            );
        } else {
            tracing::info!("frame generation: may run again, {} MB of memory left to give out", left >> 20);
        }
    }
    short
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;

    #[test]
    fn off_under_the_least_and_back_only_after_a_while_with_what_it_takes_over_that() {
        let l = Limits::of(None).unwrap();
        assert_eq!(l, Limits { least: 1024 * MB, enough: 1792 * MB });
        let mut w = Watch::default();
        assert!(!w.step(l, 1024 * MB, 0), "just enough");
        assert!(w.step(l, 1023 * MB, 1));
        // What it gave back when it went off does not bring it on again.
        assert!(w.step(l, 1600 * MB, 20_000));
        assert!(w.step(l, 1792 * MB, 30_000));
        assert!(w.step(l, 0, 35_000), "a failed reading changes nothing");
        assert!(w.step(l, 1791 * MB, 39_000), "the wait starts again");
        assert!(w.step(l, 3000 * MB, 40_000));
        assert!(w.step(l, 3000 * MB, 49_999));
        assert!(!w.step(l, 3000 * MB, 50_000));
        assert!(!w.step(l, 1100 * MB, 50_001));
    }

    #[test]
    fn the_variable_moves_the_limit_or_ends_it() {
        assert_eq!(Limits::of(Some(" 0 ")), None);
        assert_eq!(Limits::of(Some("512")), Some(Limits { least: 512 * MB, enough: 1280 * MB }));
        assert_eq!(Limits::of(Some("x")), Limits::of(None));
    }

    /// What a generator and our pictures for it take, as this process sees it (its private
    /// memory and the card's, which Windows backs by commit too): the ground for [`TAKES`].
    /// With FSR, `LARP_FSR_PATH` names AMD's runtime.
    #[test]
    #[ignore = "needs a card; prints what is taken"]
    fn what_a_generator_takes() {
        use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R10G10B10A2_UNORM;
        let host = crate::host::host().expect("a host");
        println!("{:?}", crate::ffx::prepare());
        let private = || {
            use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
            let mut c = PROCESS_MEMORY_COUNTERS { cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
            // SAFETY: our own process and a sized structure.
            unsafe { K32GetProcessMemoryInfo(windows_sys::Win32::System::Threading::GetCurrentProcess(), &mut c, c.cb) };
            c.PagefileUsage as u64
        };
        let now = || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            let card: u64 = host.video_memory_groups().expect("the card's memory").iter().map(|g| g[1]).sum();
            (private() + card) as i64 >> 20
        };
        let format = DXGI_FORMAT_R10G10B10A2_UNORM;
        for (size, render) in [([1920, 1080], [1920, 1080]), ([3840, 2160], [2560, 1440]), ([3840, 2160], [3840, 2160])] {
            let start = now();
            let mut taken = Vec::new();
            for each in [1, 3] {
                let before = now();
                let pictures = crate::dlssfg::pictures_for_test(size, format, each);
                taken.push(now() - before);
                drop(pictures);
            }
            let before = now();
            let fsr = crate::fsrfg::Context::make(size, format, render, 0, false);
            taken.push(now() - before);
            let told = fsr.as_ref().map(|_| ()).map_err(String::clone);
            drop(fsr);
            let before = now();
            let mvfg = crate::mvfg::Context::make(size, format, render);
            taken.push(now() - before);
            let told = (told, mvfg.as_ref().map(|_| ()).map_err(String::clone));
            drop(mvfg);
            println!("{size:?} from {render:?}: our pictures 2x {} MB, 4x {} MB, FSR {} MB, MVFG {} MB {told:?}; kept {}", taken[0], taken[1], taken[2], taken[3], now() - start);
        }
    }
}
