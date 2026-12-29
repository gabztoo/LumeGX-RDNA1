//! Whether a present may reach the screen in the middle of its refresh.
//!
//! A present that says so (`DXGI_PRESENT_ALLOW_TEARING`) goes to the screen when it is
//! made: less delay, and a screen of variable refresh (G-SYNC, FreeSync) follows it. On
//! a fixed refresh it can leave tear lines.
//!
//! As it was, and is without the option: only a monitor of 4K or more has it, as the
//! title's interface has 3840 x 2160 pixels, and on the others a borderless window is made
//! a row taller, for the system to compose it: swap chains larger than the monitor left
//! 240 Hz screens without a signal. That was decided once, by the planes of the first
//! present. The interface may not be among them yet: then a smaller monitor had it, though
//! nobody asked. Now the interface counts from the first present on ([`INTERFACE`]).
//!
//! Every present asks whether the buffers it shows fit the monitor the window is on.
//!
//! With `LARP_TEARING=1` ("Allow tearing" in the menu, from the next start) the buffers
//! themselves decide. They have the window's size ([`crate::picturesize`]), so the
//! borderless window is exact, and a present says so while they fit: a resize or another
//! monitor can change it. Not where the buffers keep the planes' size (another maker's swap chain, or
//! `LARP_WINDOW_PICTURE=0`), nor with `LARP_NO_TEARING`: there all is as it was.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed};

type Size = [u32; 2];

/// The title's interface, as every picture has it sooner or later.
const INTERFACE: Size = [3840, 2160];

/// What does not change while the game runs.
#[derive(Clone, Copy, Debug)]
struct Given {
    /// The system can (`DXGI_FEATURE_PRESENT_ALLOW_TEARING`).
    system: bool,
    /// `LARP_NO_TEARING`.
    forbidden: bool,
    /// `LARP_TEARING`.
    asked: bool,
    /// The buffers follow the window's size.
    fitted: bool,
}

/// How a swap chain is made and shown.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Chain {
    /// It has the flag, for its life: a resize cannot give or take it.
    flag: bool,
    /// The buffers alone decide at a present; else the interface has to fit too.
    by_buffers: bool,
    /// A borderless window is a row taller than its monitor.
    composed: bool,
}

fn larger(size: Size, monitor: Option<Size>) -> bool {
    monitor.is_some_and(|m| size[0] > m[0] || size[1] > m[1])
}

fn with_interface(size: Size) -> Size {
    [size[0].max(INTERFACE[0]), size[1].max(INTERFACE[1])]
}

impl Given {
    /// For the title's planes of `planes`, on `monitor` (`None`: not known).
    fn chain(self, planes: Size, monitor: Option<Size>) -> Chain {
        let can = self.system && !self.forbidden;
        if can && self.asked && self.fitted {
            return Chain {
                flag: true,
                by_buffers: true,
                composed: false,
            };
        }
        let large = larger(with_interface(planes), monitor);
        Chain {
            flag: can && !large,
            by_buffers: false,
            composed: large,
        }
    }
}

impl Chain {
    /// Whether a present of buffers of `buffer` on `monitor` may tear.
    fn present(self, buffer: Size, monitor: Option<Size>) -> bool {
        // (A monitor not known now: the window is minimised or goes.)
        let needs = if self.by_buffers { buffer } else { with_interface(buffer) };
        self.flag && monitor.is_some() && !larger(needs, monitor)
    }
}

/// The swap chain has the flag.
static FLAG: AtomicBool = AtomicBool::new(false);
static BY_BUFFERS: AtomicBool = AtomicBool::new(false);
static COMPOSED: AtomicBool = AtomicBool::new(false);
/// The presents say it.
static PRESENTS: AtomicBool = AtomicBool::new(false);

/// `LARP_TEARING` is set.
pub(crate) fn asked() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| {
        crate::fgcar::opt_in("LARP_TEARING", std::env::var_os("LARP_TEARING").as_deref())
    })
}

/// A swap chain is about to be made for the title's planes of `planes`, on `monitor`.
pub(crate) fn making(system: bool, planes: Size, monitor: Option<Size>) {
    let forbidden = std::env::var("LARP_NO_TEARING")
        .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true"));
    let given = Given {
        system,
        forbidden,
        asked: asked(),
        fitted: crate::picturesize::on(),
    };
    let chain = given.chain(planes, monitor);
    FLAG.store(chain.flag, Relaxed);
    BY_BUFFERS.store(chain.by_buffers, Relaxed);
    COMPOSED.store(chain.composed, Relaxed);
    PRESENTS.store(chain.present(planes, monitor), Relaxed);
    if given.asked {
        tracing::info!(
            ?given,
            ?chain,
            ?planes,
            ?monitor,
            "tearing: allowed where the picture fits the monitor (LARP_TEARING)"
        );
    }
}

/// The next presents show buffers of `buffer` in `window`.
pub(crate) fn showing(buffer: Size, window: windows::Win32::Foundation::HWND) {
    if !FLAG.load(Relaxed) {
        return;
    }
    let monitor = crate::host::window_pixels(window).map(|[_, monitor]| monitor);
    let chain = Chain {
        flag: FLAG.load(Relaxed),
        by_buffers: BY_BUFFERS.load(Relaxed),
        composed: false,
    };
    let now = chain.present(buffer, monitor);
    PRESENTS.store(now, Relaxed);
    // (0: nothing said yet.)
    static SAID: AtomicU8 = AtomicU8::new(0);
    if SAID.swap(1 + u8::from(now), Relaxed) != 1 + u8::from(now) {
        tracing::info!(
            tearing = now,
            ?buffer,
            ?monitor,
            "tearing: the presents from here on"
        );
    }
}

/// The swap chain could only be made without the flag ([`crate::firstchain`]).
pub(crate) fn refused() {
    FLAG.store(false, Relaxed);
    PRESENTS.store(false, Relaxed);
}

/// The swap chain has the flag, which every resize must name again.
pub(crate) fn flag() -> bool {
    FLAG.load(Relaxed)
}

/// A present made now may tear.
pub(crate) fn presents() -> bool {
    PRESENTS.load(Relaxed)
}

/// A borderless window must not match its monitor.
pub(crate) fn composed() -> bool {
    COMPOSED.load(Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const UHD: Size = [3840, 2160];
    const QHD: Size = [2560, 1440];
    const FHD: Size = [1920, 1080];
    const PLAIN: Given = Given {
        system: true,
        forbidden: false,
        asked: false,
        fitted: true,
    };
    const ASKED: Given = Given {
        asked: true,
        ..PLAIN
    };

    /// What was decided before there was an option, with the interface among the first
    /// present's planes: the flag of the chain, and the window a row taller.
    fn before(system: bool, forbidden: bool, planes: Size, monitor: Option<Size>) -> (bool, bool) {
        let oversized = monitor.is_some_and(|m| planes[0] > m[0] || planes[1] > m[1]);
        (!forbidden && !oversized && system, oversized)
    }

    #[test]
    fn without_the_option_all_is_as_it_was() {
        let monitors = [
            None,
            Some(FHD),
            Some(QHD),
            Some([3440, 1440]),
            Some(UHD),
            Some([5120, 2880]),
            Some([2160, 3840]),
        ];
        for bits in 0..16 {
            let given = Given {
                system: bits & 1 != 0,
                forbidden: bits & 2 != 0,
                asked: bits & 4 != 0,
                fitted: bits & 8 != 0,
            };
            if given.asked && given.fitted && given.system && !given.forbidden {
                continue;
            }
            for made_on in monitors {
                for planes in [UHD, FHD, [5120, 2880]] {
                    let chain = given.chain(planes, made_on);
                    let with = if planes == FHD { UHD } else { planes };
                    let (flag, composed) = before(given.system, given.forbidden, with, made_on);
                    assert_eq!((chain.flag, chain.composed), (flag, composed), "{given:?}");
                    // A present: never on a monitor the interface does not fit, whatever
                    // size its buffers have; on another as it was.
                    for buffer in [FHD, QHD, UHD] {
                        for monitor in [FHD, QHD, [3440, 1440], [2160, 3840]] {
                            assert!(!chain.present(buffer, Some(monitor)), "{given:?}");
                        }
                        assert_eq!(chain.present(buffer, Some(UHD)), flag, "{given:?}");
                    }
                    assert!(!chain.present([5120, 2880], Some(UHD)), "larger than its monitor");
                }
            }
        }
    }

    /// A first present without the interface, on a 1920 x 1080 monitor: tearing was on
    /// from there, with nobody asking, and stayed on as the buffers grew to 3840 x 2160.
    #[test]
    fn off_is_off_when_the_interface_comes_later() {
        for fitted in [false, true] {
            let chain = Given { fitted, ..PLAIN }.chain(FHD, Some(FHD));
            assert_eq!((chain.flag, chain.composed), (false, true));
            assert!(!chain.present(FHD, Some(FHD)) && !chain.present(UHD, Some(FHD)));
        }
    }

    #[test]
    fn with_it_the_buffers_and_the_windows_monitor_decide() {
        for made_on in [None, Some(FHD), Some(QHD), Some(UHD)] {
            let chain = ASKED.chain(UHD, made_on);
            assert!(chain.flag && !chain.composed);
            let may = |buffer, monitor| chain.present(buffer, Some(monitor));
            // Borderless and exact, a window on it, an ultrawide one.
            assert!(
                may(FHD, FHD)
                    && may([1280, 720], FHD)
                    && may([3440, 1440], [3440, 1440])
                    && may(UHD, UHD)
            );
            // Moved to a smaller monitor, until the buffers follow; a window larger than its
            // monitor; one a row past it.
            assert!(!may(UHD, QHD) && may(QHD, QHD) && !may(QHD, FHD) && !may([1920, 1081], FHD));
            // A small window's picture has more rows than it, and a small monitor may have fewer.
            assert!(!may([1280, 720], [1024, 600]));
            assert!(!chain.present(FHD, None), "minimised");
        }
    }
}
