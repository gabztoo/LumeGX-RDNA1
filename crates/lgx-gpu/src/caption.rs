//! The run's numbers in the title's own window caption, from a thread of ours twice a second: " | LumeGX <fps> fps
//! <ms> ms/frame <draws> draws/frame" after the window's own text, "no frame for <s> s" while the title presents
//! nothing, and while host pipelines are being made " | Compiling pipelines <n>% (<now> now, <queued> queued)",
//! with ", input waits for them" while the title's input is held for them.
//! The tick is its own, not the present's, so the caption still moves while frames stop (a stall, a long load),
//! and the counters' TSV gets a row then too ([`crate::counters::stall_row`]). Setting a caption waits for the
//! window's thread (the title's, which may not pump for a while), so presenting never sets it.

use crate::counters::{Counter, Snapshot};
use crate::pso::table::Progress;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::UI::WindowsAndMessaging::{InternalGetWindowText, SetWindowTextW};

/// Time between two captions.
const TICK: Duration = Duration::from_millis(500);
/// No present for this long writes a counters row ([`crate::counters::stall_row`]).
const STALL: Duration = Duration::from_secs(2);

/// Presents since the last caption.
#[derive(Default)]
struct Window {
    frames: u64,
    ms: f64,
    draws: u64,
    skipped: u64,
}

static WINDOW: Mutex<Window> = Mutex::new(Window { frames: 0, ms: 0.0, draws: 0, skipped: 0 });
/// When the last present was.
static LAST: Mutex<Option<Instant>> = Mutex::new(None);
static HWND: AtomicUsize = AtomicUsize::new(0);

/// One present's snapshot, for the title's window `hwnd`.
pub(crate) fn present(hwnd: usize, s: &Snapshot) {
    HWND.store(hwnd, Ordering::Release);
    let mut w = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
    w.frames += 1;
    w.ms += s.ms;
    w.draws += s.get(Counter::Draws);
    w.skipped += s.get(Counter::DrawsSkipped);
    drop(w);
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    start();
}

/// Starts the caption thread, once (at the layer's setup, so a stall before the first frame is seen too).
pub(crate) fn start() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new().name("lgx-caption".into()).spawn(|| {
            let mut own: Option<Vec<u16>> = None;
            let begun = Instant::now();
            loop {
                std::thread::sleep(TICK);
                let w = std::mem::take(&mut *WINDOW.lock().unwrap_or_else(|e| e.into_inner()));
                let since = LAST.lock().unwrap_or_else(|e| e.into_inner()).map_or(begun.elapsed(), |t| t.elapsed());
                if since >= STALL {
                    crate::counters::stall_row(STALL);
                }
                let hwnd = HWND.load(Ordering::Acquire);
                if hwnd == 0 {
                    continue;
                }
                let own = own.get_or_insert_with(|| window_text(hwnd));
                let text = text(&w, since, crate::pso::table::progress(), crate::pso::table::held());
                let wide: Vec<u16> = own.iter().copied().chain(text.encode_utf16()).chain([0]).collect();
                // SAFETY: a window handle and a NUL-terminated text.
                unsafe { SetWindowTextW(hwnd as _, wide.as_ptr()) };
            }
        });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "lgx: caption thread not started");
        }
    });
}

/// The window's own text, read once without a message.
fn window_text(hwnd: usize) -> Vec<u16> {
    let mut buffer = vec![0u16; 512];
    // SAFETY: a window handle and a buffer of that length.
    let n = unsafe { InternalGetWindowText(hwnd as _, buffer.as_mut_ptr(), buffer.len() as i32) };
    buffer.truncate(n.max(0) as usize);
    buffer
}

/// The caption after the window's own text.
fn text(w: &Window, since_present: Duration, p: Progress, held: bool) -> String {
    let mut text = String::from(" | LumeGX ");
    if w.frames > 0 && w.ms > 0.0 {
        let frames = w.frames as f64;
        text.push_str(&format!("{:.0} fps {:.1} ms/frame {:.0} draws/frame", frames * 1000.0 / w.ms, w.ms / frames, w.draws as f64 / frames));
        if w.skipped > 0 {
            text.push_str(&format!(" ({:.0} skipped)", w.skipped as f64 / frames));
        }
    } else {
        text.push_str(&format!("no frame for {:.0} s", since_present.as_secs_f64()));
    }
    if p.pending() > 0 {
        let percent = p.made * 100 / p.queued.max(1);
        text.push_str(&format!(" | Compiling pipelines {percent}% ({} now, {} queued)", p.running, p.pending()));
        if held {
            text.push_str(", input waits for them");
        }
    } else if p.made > 0 {
        text.push_str(&format!(" | {} pipelines", p.made));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_caption_shows_frames_or_the_stall_and_the_pipelines_being_made() {
        let w = Window { frames: 30, ms: 500.0, draws: 300, skipped: 0 };
        let idle = Progress { queued: 40, made: 40, running: 0 };
        assert_eq!(text(&w, Duration::ZERO, idle, false), " | LumeGX 60 fps 16.7 ms/frame 10 draws/frame | 40 pipelines");
        let busy = Progress { queued: 200, made: 50, running: 6 };
        assert_eq!(
            text(&Window::default(), Duration::from_secs(12), busy, true),
            " | LumeGX no frame for 12 s | Compiling pipelines 25% (6 now, 150 queued), input waits for them"
        );
        assert_eq!(text(&Window::default(), Duration::from_secs(3), Progress::default(), false), " | LumeGX no frame for 3 s");
    }
}
