//! While the player looks through a scope MVFG makes no pictures ([`crate::dlssfg`]): a scope's cross and
//! lens are not in the title's depth and motion, so they came out doubled and wobbling. The title says
//! itself that it is one; only build 1.0.2.1 is read. `LARP_MVFG_SCOPE=1` makes pictures there too.

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

const BUILD_1_0_2_1: &str = "b99f876b74d4a77f";
/// The title wants its special first-person view, a scope's or the phone's; the next byte: the phone's (`0x14089b840`).
const SPECIAL_VIEW: usize = 0x0ab8_3d32;
/// The camera directors shown and of play, as in `larp_hle::vehicle`. (Past play the bytes above stay as they were.)
const SHOWN_DIRECTOR: usize = 0x098c_14e8;
const GAMEPLAY_DIRECTOR: usize = 0x099f_ece8;
/// Frames still held after a scope, while the view goes back.
const AFTER: u32 = 8;

/// The title's image; 0: not read.
static BASE: AtomicUsize = AtomicUsize::new(0);

/// # Safety
/// `base` is the mapped title image, whose hash is `blake3_hex`; it stays mapped.
pub unsafe fn install(blake3_hex: &str, base: usize) {
    if !blake3_hex.to_ascii_lowercase().starts_with(BUILD_1_0_2_1) {
        tracing::info!("MVFG frame generation: scopes are not told in this build of the game, pictures are made there too");
    } else if !std::env::var("LARP_MVFG_SCOPE").is_ok_and(|v| v.trim() == "1") {
        BASE.store(base, Relaxed);
    }
}

/// Whether the title's word for a scope is read, and no pictures are made in one.
pub(crate) fn told() -> bool {
    BASE.load(Relaxed) != 0
}

/// The two bytes, and whether a scope is looked through.
///
/// # Safety
/// `base` is the mapped image of build 1.0.2.1.
unsafe fn scope(base: usize) -> ([u8; 2], bool) {
    // SAFETY: the image's own data; nothing is followed.
    unsafe {
        let bytes = ((base + SPECIAL_VIEW) as *const [u8; 2]).read_volatile();
        let [shown, play] = [SHOWN_DIRECTOR, GAMEPLAY_DIRECTOR].map(|at| ((base + at) as *const u64).read_volatile());
        (bytes, bytes[0] != 0 && bytes[1] == 0 && shown == play && play != 0)
    }
}

#[derive(Default)]
pub(crate) struct Hold {
    left: u32,
    lines: u32,
}

impl Hold {
    /// Whether this frame gets no pictures; `fov`: its vertical angle (radians), for the log.
    pub(crate) fn frame(&mut self, fov: f32) -> bool {
        let base = BASE.load(Relaxed);
        if base == 0 {
            return false;
        }
        // SAFETY: set by `install` alone.
        let (bytes, scope) = unsafe { scope(base) };
        let was = self.left != 0;
        let held = self.turn(scope);
        if held != was && self.lines < 20 {
            self.lines += 1;
            tracing::info!("MVFG frame generation: scope {} (signs {bytes:?}, {:.1} degrees up)", if held { "on, no pictures made" } else { "off" }, fov.to_degrees());
        }
        held
    }

    fn turn(&mut self, scope: bool) -> bool {
        self.left = if scope { AFTER + 1 } else { self.left.saturating_sub(1) };
        self.left != 0
    }
}

/// [`Hold::frame`] for the Vulkan layer, called once for each of the title's frames.
pub fn held(fov: f32) -> bool {
    static HOLD: std::sync::Mutex<Hold> = std::sync::Mutex::new(Hold { left: 0, lines: 0 });
    HOLD.lock().unwrap_or_else(|e| e.into_inner()).frame(fov)
}

#[test]
fn a_scope_is_held_and_eight_frames_after_and_nothing_else_is() {
    let mut image = vec![0u8; SPECIAL_VIEW + 2];
    let mut signs = |view: [u8; 2], shown: u8, play: u8| {
        image[SPECIAL_VIEW..].copy_from_slice(&view);
        (image[SHOWN_DIRECTOR], image[GAMEPLAY_DIRECTOR]) = (shown, play);
        // SAFETY: as long as the image up to there.
        unsafe { scope(image.as_ptr() as usize) }.1
    };
    let mut hold = Hold::default();
    assert!(hold.turn(signs([1, 0], 8, 8)));
    // Not aimed, the phone, a cutscene's director, none yet.
    let others = [([0, 0], 8, 8), ([1, 1], 8, 8), ([1, 0], 16, 8), ([1, 0], 0, 0)];
    let after: Vec<_> = (0..12).map(|n| others[n % 4]).map(|(v, s, p)| hold.turn(signs(v, s, p))).collect();
    assert_eq!(after, [[true; 8].as_slice(), &[false; 4]].concat());
}
