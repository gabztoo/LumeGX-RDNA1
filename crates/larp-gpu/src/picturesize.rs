//! How large the picture handed to the window is.
//!
//! The title hands over its own picture, at the resolution chosen, and with it
//! its interface, always at 3840 x 2160: the size of the television the layer
//! reports to it ([`crate::dxgi`]). The window's picture had the size of the
//! larger of the two, so 3840 x 2160 for everybody, and the system scaled it
//! down into a smaller window: 32 MB for each buffer, and the title's picture
//! stretched to twice its size and back.
//!
//! Now the buffers have the window's own size where that is smaller. The title's
//! picture of that size is copied as it is, and the interface is scaled down once,
//! by [`crate::planes`], with a filter that leaves out no line.
//!
//! - The size is the window's client area in the monitor's pixels, whatever the
//!   process says of its DPI. A window that is resized keeps its buffers, which the
//!   system stretches, until its size stood for [`SETTLED`].
//! - A window of another shape than the title's has bars in the picture, as before
//!   ([`viewport`]).
//! - A borderless window may be a row taller than its monitor
//!   (`crate::host`'s `avoid_direct_flip`): that row is black and the picture lies
//!   above it, so that no row of it is scaled.
//! - A window with fewer than [`FEWEST_ROWS`] rows has a picture of that many: the
//!   layer's menu and notices need them.
//!
//! Not where another maker's swap chain presents (XeSS frame generation, and AMD's by
//! `LARP_FSR_FG_PROXY=1`): the window gets its size after its swap chain is made, and
//! what those do with their own pictures when the buffers are made again is not tried.
//!
//! Nor where another program's `dxgi.dll` or `d3d12.dll` runs from our folder
//! (`crate::uploadheaps::proxy`; OptiScaler): it would see the buffers made again at every
//! start. (`LARP_OWN_DLLS=trust`, for tests: not counted.)
//!
//! `LARP_WINDOW_PICTURE=0`: the size of the larger one, as before.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;

type Size = [u32; 2];

/// How long a window's size stands before the buffers are made again for it.
const SETTLED: Duration = Duration::from_millis(500);
const FEWEST_ROWS: u32 = 720;

pub(crate) fn on() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    static ON: OnceLock<bool> = OnceLock::new();
    const WHAT: &str = "the window's picture at the window's size";
    const SWITCH: &str = "LARP_WINDOW_PICTURE";
    *ON.get_or_init(|| {
        crate::uploadheaps::without_untrusted_proxy(crate::perf_flags::env_bool(&ASKED, SWITCH, WHAT), WHAT, SWITCH)
    }) && !crate::xefg::on()
        && !crate::fsrfg::proxy_asked()
}

/// A window: its client area, and the part of it the picture may fill, from its top left corner
/// (the whole but for a row past the monitor), in the monitor's pixels.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Window {
    client: Size,
    seen: Size,
}

/// The picture for a window smaller than the title's planes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Fitted {
    window: Window,
    /// The largest of the title's planes.
    planes: Size,
    buffer: Size,
    /// Where in `buffer` the title's planes lie: left, top, width, height.
    at: [u32; 4],
}

/// `of` (width over height) as large as `within` holds, and whether it fills it: the same shape to
/// a hundredth does.
fn fit(of: Size, within: Size) -> Size {
    let (shape, room) = (
        f64::from(of[0]) / f64::from(of[1]),
        f64::from(within[0]) / f64::from(within[1]),
    );
    if ((room - shape) / shape).abs() < 0.01 {
        within
    } else if room < shape {
        [within[0], (f64::from(within[0]) / shape).round() as u32]
    } else {
        [(f64::from(within[1]) * shape).round() as u32, within[1]]
    }
}

/// The picture for `window` where it is smaller than `planes`, the largest of the title's planes.
/// `stretched`: the title's picture fills the window whatever its shape (`LARP_STRETCH=1`).
fn fitted(planes: Size, window: Window, stretched: bool) -> Option<Fitted> {
    if planes.contains(&0) || window.client.contains(&0) || window.seen.contains(&0) {
        return None;
    }
    let scale = |size: Size| {
        if window.seen[1] >= FEWEST_ROWS {
            return size;
        }
        size.map(|n| {
            (u64::from(n) * u64::from(FEWEST_ROWS)).div_ceil(u64::from(window.seen[1])) as u32
        })
    };
    let (buffer, seen) = (scale(window.client), scale(window.seen));
    let [w, h] = if stretched { seen } else { fit(planes, seen) };
    // (Bars count: a very wide window may take more than the title's planes.)
    let bytes = |s: Size| u64::from(s[0]) * u64::from(s[1]);
    if w >= planes[0] || h >= planes[1] || bytes(buffer) >= bytes(planes) {
        return None;
    }
    Some(Fitted {
        window,
        planes,
        buffer,
        at: [(seen[0] - w) / 2, (seen[1] - h) / 2, w, h],
    })
}

/// The size chosen, and the window's size that waits to be taken.
#[derive(Clone, Copy)]
struct Chosen {
    planes: Size,
    window: Option<Window>,
    fitted: Option<Fitted>,
    /// Another size of the window, and since when it has it.
    next: Option<(Window, Instant)>,
}

impl Chosen {
    const NONE: Chosen = Chosen {
        planes: [0; 2],
        window: None,
        fitted: None,
        next: None,
    };

    /// The buffers' size for planes of `planes` in `window` (`None`: minimised, or not known, which
    /// changes nothing).
    fn take(
        &mut self,
        planes: Size,
        window: Option<Window>,
        now: Instant,
        stretched: bool,
    ) -> Size {
        let settled = match window {
            None => None,
            Some(w) if self.window == Some(w) => {
                self.next = None;
                None
            }
            Some(w) if self.window.is_none() => Some(w),
            Some(w) => match self.next {
                Some((next, since)) if next == w => {
                    (now.duration_since(since) >= SETTLED).then_some(w)
                }
                _ => {
                    self.next = Some((w, now));
                    None
                }
            },
        };
        if settled.is_some() || planes != self.planes {
            self.window = settled.or(self.window);
            if settled.is_some() {
                self.next = None;
            }
            self.planes = planes;
            self.fitted = self.window.and_then(|w| fitted(planes, w, stretched));
        }
        self.fitted.map_or(planes, |f| f.buffer)
    }
}

static CHOSEN: Mutex<Chosen> = Mutex::new(Chosen::NONE);

fn chosen() -> std::sync::MutexGuard<'static, Chosen> {
    CHOSEN.lock().unwrap_or_else(|e| e.into_inner())
}

/// The size of the picture for this present, whose largest plane has the size `planes`, in `window`
/// (`None`: there is none yet).
pub(crate) fn of(planes: Size, window: Option<HWND>) -> Size {
    if !on() {
        return planes;
    }
    let window = window
        .and_then(crate::host::window_pixels)
        .map(|[client, monitor]| Window {
            client,
            seen: seen(client, monitor),
        });
    let mut chosen = chosen();
    let before = chosen.fitted;
    let size = chosen.take(planes, window, Instant::now(), crate::planes::stretched());
    if chosen.fitted != before {
        let of = chosen.fitted;
        tracing::info!(
            window = ?chosen.window.map(|w| w.client),
            planes = ?planes,
            picture = ?size,
            title_at = ?of.map(|f| f.at),
            buffer_mb = f64::from(size[0]) * f64::from(size[1]) * 4.0 / f64::from(1 << 20),
            "present: the picture's size for this window (LARP_WINDOW_PICTURE)"
        );
    }
    size
}

/// Of a client area, what its monitor shows: all but the row a borderless window has past it.
fn seen(client: Size, monitor: Size) -> Size {
    if client == [monitor[0], monitor[1] + 1] {
        monitor
    } else {
        client
    }
}

/// Where the title's planes lie in a picture of `buffer` made for the window as it is chosen
/// (left, top, width, height); `None` for a picture of the planes' own size.
fn place(buffer: Size) -> Option<Fitted> {
    chosen().fitted.filter(|f| f.buffer == buffer)
}

/// The part of a picture of `buffer` that the title's planes fill, if it has bars or a black row:
/// `Err` where the size is not the window's (the caller asks by the shapes alone).
pub(crate) fn viewport(buffer: Size) -> Result<Option<[f32; 4]>, ()> {
    let fitted = place(buffer).ok_or(())?;
    let whole = fitted.at == [0, 0, buffer[0], buffer[1]];
    Ok((!whole).then(|| fitted.at.map(|n| n as f32)))
}

/// The size the title's planes are shown at in a picture of `buffer`, if it is the window's.
pub(crate) fn shown_at(buffer: Size) -> Option<Size> {
    place(buffer).map(|f| [f.at[2], f.at[3]])
}

#[cfg(test)]
pub(crate) fn choose_for_test(planes: Size, client: Size) -> Size {
    let mut chosen = chosen();
    *chosen = Chosen::NONE;
    chosen.take(
        planes,
        Some(Window {
            client,
            seen: client,
        }),
        Instant::now(),
        false,
    )
}

#[cfg(test)]
mod card;

#[cfg(test)]
mod tests {
    use super::*;

    const UHD: Size = [3840, 2160];

    fn window(w: u32, h: u32) -> Window {
        Window {
            client: [w, h],
            seen: [w, h],
        }
    }

    fn of(w: u32, h: u32) -> Option<(Size, [u32; 4])> {
        fitted(UHD, window(w, h), false).map(|f| (f.buffer, f.at))
    }

    #[test]
    fn a_smaller_window_has_a_picture_of_its_own_size() {
        for (w, h) in [
            (1280, 720),
            (1366, 768),
            (1600, 900),
            (1920, 1080),
            (2560, 1440),
            (3200, 1800),
        ] {
            assert_eq!(of(w, h), Some(([w, h], [0, 0, w, h])));
        }
    }

    #[test]
    fn a_window_as_large_as_the_planes_keeps_theirs() {
        for (w, h) in [
            (3840, 2160),
            (3840, 2161),
            (5120, 2880),
            (3840, 2400),
            (5120, 2160),
            (4096, 2160),
        ] {
            assert_eq!(of(w, h), None, "{w}x{h}");
        }
        // (The title's planes smaller than the window.)
        assert_eq!(fitted([1920, 1080], window(2560, 1440), false), None);
        assert_eq!(fitted(UHD, window(1920, 0), false), None);
    }

    #[test]
    fn a_window_of_another_shape_has_bars_and_no_scaled_pixel() {
        assert_eq!(of(1920, 1200), Some(([1920, 1200], [0, 60, 1920, 1080])));
        assert_eq!(of(3440, 1440), Some(([3440, 1440], [440, 0, 2560, 1440])));
        assert_eq!(of(5120, 1440), Some(([5120, 1440], [1280, 0, 2560, 1440])));
        assert_eq!(
            fitted(UHD, window(3440, 1440), true).map(|f| f.at),
            Some([0, 0, 3440, 1440])
        );
    }

    #[test]
    fn the_row_past_the_monitor_is_left_black() {
        assert_eq!(seen([1920, 1081], [1920, 1080]), [1920, 1080]);
        assert_eq!(seen([1920, 1080], [2560, 1440]), [1920, 1080]);
        let w = Window {
            client: [1920, 1081],
            seen: [1920, 1080],
        };
        let f = fitted(UHD, w, false).unwrap();
        assert_eq!((f.buffer, f.at), ([1920, 1081], [0, 0, 1920, 1080]));
    }

    #[test]
    fn a_small_window_keeps_the_rows_the_menu_needs() {
        assert_eq!(of(640, 360), Some(([1280, 720], [0, 0, 1280, 720])));
        assert_eq!(of(1024, 500).unwrap().0[1], 720);
    }

    #[test]
    fn a_resized_window_is_followed_once_it_stands() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut c = Chosen::NONE;
        // No window yet, then the first one: at once.
        assert_eq!(c.take(UHD, None, at(0), false), UHD);
        assert_eq!(
            c.take(UHD, Some(window(1280, 720)), at(10), false),
            [1280, 720]
        );
        // Dragged: each size starts the wait anew.
        assert_eq!(
            c.take(UHD, Some(window(1300, 740)), at(100), false),
            [1280, 720]
        );
        assert_eq!(
            c.take(UHD, Some(window(1920, 1080)), at(500), false),
            [1280, 720]
        );
        assert_eq!(
            c.take(UHD, Some(window(1920, 1080)), at(900), false),
            [1280, 720]
        );
        assert_eq!(
            c.take(UHD, Some(window(1920, 1080)), at(1000), false),
            [1920, 1080]
        );
        // Minimised and back; and a size it had for a moment only.
        assert_eq!(c.take(UHD, None, at(2000), false), [1920, 1080]);
        assert_eq!(
            c.take(UHD, Some(window(800, 600)), at(2100), false),
            [1920, 1080]
        );
        assert_eq!(
            c.take(UHD, Some(window(1920, 1080)), at(2200), false),
            [1920, 1080]
        );
        assert_eq!(
            c.take(UHD, Some(window(800, 600)), at(2700), false),
            [1920, 1080]
        );
        // To a monitor as large as the planes, and other planes: at once.
        c.take(UHD, Some(window(3840, 2160)), at(3000), false);
        assert_eq!(c.take(UHD, Some(window(3840, 2160)), at(3500), false), UHD);
        assert_eq!(
            c.take([5120, 2880], Some(window(3840, 2160)), at(3501), false),
            UHD
        );
    }
}
