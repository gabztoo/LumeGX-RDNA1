//! The width of the view in play (the settings' `field_of_view`), build
//! 1.0.2.1 only: the third-person camera, on foot and in a vehicle.
//!
//! Each tick the title copies the frame of the camera it shows (its matrix,
//! then at +0x50 the vertical field of view in degrees, near and far) from
//! `0x14a02cf40` to its stack and makes the main viewport from the copy.
//! The projection, what is in view, the shadows' distances, the motion and
//! what the upscaler and frame generation are told all come from that
//! viewport. The one call that makes it is redirected ([`making`]): the copy
//! has the wider view while the viewport is made, and the title's own value
//! again when the call returns ([`made`]). The title can write the copy back
//! over the camera's frame afterwards (`0x145db2bd0`, when the far distance
//! changes): with the value put back, no change of ours gets there and none
//! is made twice. That this call is the place to do it was found by larp
//! (`cd23ba3f5`, GPL-3.0-or-later); the code here is our own.
//!
//! Left as the title has them: cutscenes and every other camera that is not
//! the gameplay one (`crate::vehicle::gameplay_camera`), first person, and
//! aiming and scopes ([`AIMING`]). What the title computes from the camera's
//! frame itself, the distances of detail among it, stays that of its own view.
//!
//! The call is redirected before the title runs, as the layer's other hooks
//! are. At the title's own width the routine returns at once and nothing of the title's is
//! read or changed. `LARP_FIELD_OF_VIEW=off` leaves the redirection out, as
//! does another build of the title; the option has no row then ([`left_out`]).

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use larp_game::settings::OWN_VIEW;
use larp_loader::callhook::{self, Regs};

/// The first 16 hex digits of build 1.0.2.1's BLAKE3 hash.
const BUILD_1_0_2_1: &str = "b99f876b74d4a77f";
/// `0x144a24896: call 0x140874e80` (`rcx` the viewport, `rdx` the frame's copy).
const VIEWPORT_CALL_SITE: usize = 0x04a2_4896;
const VIEWPORT_FROM_FRAME: usize = 0x0087_4e80;
/// The vertical field of view in a camera's frame, degrees (`f32`).
const FRAME_FOV: u64 = 0x50;

/// The title's normal view on foot, vertical degrees: 78.7 across at 16:9,
/// which the option's step [`OWN_VIEW`] stands for.
const NORMAL: f32 = 49.55;
/// From here down the title aims or looks through a scope (33 and less):
/// its view is left alone. Between here and [`FULL`] the change grows from
/// nothing to all of it, so that raising a weapon stays one smooth movement.
const AIMING: f32 = 36.0;
const FULL: f32 = 44.0;
/// The title's own limits of a camera's field of view, degrees.
const TITLES: std::ops::RangeInclusive<f32> = 1.0..=130.0;

/// The width of the view as a part of the title's, `f32` bits.
static CHOSEN: AtomicU32 = AtomicU32::new(1.0f32.to_bits());
/// Whether the view last seen in play was one to change: held while a menu
/// or the map is up.
static HELD: AtomicBool = AtomicBool::new(false);
/// The image, once the call is redirected.
static BASE: AtomicUsize = AtomicUsize::new(0);
/// The call was not redirected: the option can do nothing.
static LEFT_OUT: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// The calls under way on this thread: where each returns to, the place
    /// of the value changed and the title's own.
    static UNDER_WAY: RefCell<Vec<(u64, u64, f32)>> = const { RefCell::new(Vec::new()) };
}

/// The option's value (`crate::settings`): the width of the view on foot,
/// degrees across at 16:9; [`OWN_VIEW`] (or `None`) the title's own.
pub fn set(degrees: Option<f32>) {
    CHOSEN.store(degrees.map_or(1.0, part).to_bits(), Ordering::Release);
}

/// The title's normal view on foot, degrees across at 16:9.
fn normal_across() -> f32 {
    2.0 * ((NORMAL.to_radians() / 2.0).tan() * 16.0 / 9.0).atan().to_degrees()
}

/// What part of the title's own width `degrees` are.
fn part(degrees: f32) -> f32 {
    if degrees == OWN_VIEW as f32 { 1.0 } else { degrees / normal_across() }
}

/// A width as versions before 1.0.17 had it, a part of the title's (`115%` or
/// `1.15`, from 90% to 130%), in degrees; `None` for any other text.
pub(crate) fn of_part(text: &str) -> Option<f64> {
    let text = text.trim();
    let part = match text.strip_suffix('%') {
        Some(n) => n.trim().parse::<f64>().ok()? / 100.0,
        None => text.parse::<f64>().ok()?,
    };
    (0.9..=1.3).contains(&part).then(|| if part == 1.0 { OWN_VIEW } else { part * f64::from(normal_across()) })
}

/// The value of `LARP_FIELD_OF_VIEW`: degrees from 70 to 105, or a part.
pub(crate) fn degrees(text: &str) -> Option<f64> {
    let whole = || text.trim().parse::<f64>().ok().filter(|v| (70.0..=105.0).contains(v));
    whole().or_else(|| of_part(text))
}

fn chosen() -> f32 {
    f32::from_bits(CHOSEN.load(Ordering::Acquire))
}

/// Whether the option can do nothing in this run, and so has no row.
pub fn left_out() -> bool {
    LEFT_OUT.load(Ordering::Acquire)
}

/// Whether `LARP_FIELD_OF_VIEW` asks for no hook at all.
pub(crate) fn is_off(text: &str) -> bool {
    text.trim().eq_ignore_ascii_case("off")
}

/// Redirects the call that makes the main viewport, if the image is build
/// 1.0.2.1 (`blake3_hex`) and `LARP_FIELD_OF_VIEW` is not `off`.
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(blake3_hex: &str, base: usize) {
    let off = std::env::var("LARP_FIELD_OF_VIEW").is_ok_and(|v| is_off(&v));
    // SAFETY: the caller's promise.
    let hooked = unsafe { hook(blake3_hex, base, off) };
    LEFT_OUT.store(hooked.is_err(), Ordering::Release);
    match hooked {
        Ok(()) => tracing::info!("field of view: hook installed (F10: field of view)"),
        Err(why) => tracing::warn!("field of view: no hook, the option is not offered: {why}"),
    }
}

/// # Safety
/// As [`install`].
unsafe fn hook(blake3_hex: &str, base: usize, off: bool) -> Result<(), String> {
    if off {
        return Err("LARP_FIELD_OF_VIEW=off".to_owned());
    }
    if !blake3_hex.to_ascii_lowercase().starts_with(BUILD_1_0_2_1) {
        return Err("not for this build of the game".to_owned());
    }
    // SAFETY: the caller's promise; the bytes are checked to be that call first.
    unsafe { callhook::redirect_call(base + VIEWPORT_CALL_SITE, base + VIEWPORT_FROM_FRAME, making) }
        .map_err(|e| e.to_string())?;
    BASE.store(base, Ordering::Release);
    Ok(())
}

/// The title's vertical field of view `fov` with the view `part` as wide as
/// the title's (degrees across, of its normal view on foot).
fn changed(fov: f32, part: f32) -> f32 {
    if part == 1.0 || fov <= AIMING || !TITLES.contains(&fov) {
        return fov;
    }
    // By the picture's width, not the angle: every view grows by the same
    // factor on the screen.
    let half = ((NORMAL.to_radians() / 2.0).tan() * 16.0 / 9.0).atan();
    let factor = (half * part).tan() / half.tan();
    let weight = ((fov - AIMING) / (FULL - AIMING)).min(1.0);
    let factor = 1.0 + (factor - 1.0) * weight;
    (2.0 * ((fov.to_radians() / 2.0).tan() * factor).atan()).to_degrees().clamp(*TITLES.start(), *TITLES.end())
}

/// Whether the view shown is one to change; `gameplay` is
/// `crate::vehicle::gameplay_camera`'s answer.
fn ours(gameplay: Option<bool>, first_person: bool, held: &AtomicBool) -> bool {
    match gameplay {
        Some(gameplay) => {
            let ours = gameplay && !first_person;
            held.store(ours, Ordering::Relaxed);
            ours
        }
        None => held.load(Ordering::Relaxed),
    }
}

/// Before the viewport is made from the copy of the camera's frame.
unsafe extern "C" fn making(regs: *mut Regs) {
    let part = chosen();
    let base = BASE.load(Ordering::Acquire);
    if part == 1.0 || base == 0 {
        return;
    }
    // SAFETY: the image `hook` checked.
    let gameplay = unsafe { crate::vehicle::gameplay_camera(base) };
    if !ours(gameplay, crate::firstperson::on(), &HELD) {
        return;
    }
    let Ok(stub) = callhook::after_stub(made) else { return };
    // SAFETY: `callhook`'s saved registers; `rdx` is the title's copy of the
    // frame, on the stack of the function making this call.
    unsafe {
        let at = (*regs).rdx + FRAME_FOV;
        let title = (at as *const f32).read_unaligned();
        let new = changed(title, part);
        if new == title {
            return;
        }
        UNDER_WAY.with_borrow_mut(|calls| calls.push(((*regs).ret, at, title)));
        (*regs).ret = stub as u64;
        (at as *mut f32).write_unaligned(new);
    }
}

/// The viewport is made: the title's value back in its copy.
unsafe extern "C" fn made(_rax: u64, back_to: *mut u64) {
    let Some((back, at, title)) = UNDER_WAY.with_borrow_mut(Vec::pop) else {
        crate::hook_return_lost("the field of view hook (fov)");
    };
    // SAFETY: what `making` kept of this call, whose caller's stack is still
    // there; `back_to` is the stub's slot for the return address.
    unsafe {
        (at as *mut f32).write_unaligned(title);
        *back_to = back;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use larp_game::settings::{SETTINGS, Target};

    fn across(vertical: f32) -> f32 {
        (2.0 * ((vertical.to_radians() / 2.0).tan() * 16.0 / 9.0).atan()).to_degrees()
    }

    fn choices() -> impl Iterator<Item = f32> {
        let setting = SETTINGS.iter().find(|s| s.target == Target::FieldOfView).expect("the option");
        setting.choices.iter().map(|c| part(c.value as f32))
    }

    #[test]
    fn a_width_is_degrees_and_an_older_part_still_counts() {
        assert_eq!((part(80.0), of_part("100%"), of_part("1"), of_part("1.0")), (1.0, Some(80.0), Some(80.0), Some(80.0)));
        assert!((of_part("130%").unwrap() - 102.3).abs() < 0.1);
        assert_eq!((degrees("70"), degrees(" 92.5 "), degrees("105"), degrees("100%")), (Some(70.0), Some(92.5), Some(105.0), Some(80.0)));
        for text in ["69", "106", "80%", "131%", "0", "NaN", "wide", ""] {
            assert_eq!(degrees(text), None, "{text}");
        }
    }

    #[test]
    fn the_normal_view_is_as_wide_as_chosen() {
        for part in choices() {
            let made = across(changed(NORMAL, part));
            assert!((made - across(NORMAL) * part).abs() < 0.01, "{part}: {made}");
        }
        assert!((across(NORMAL) - 79.0).abs() < 0.5);
    }

    #[test]
    fn the_titles_own_view_is_not_touched_at_all() {
        for tenth in 0..1400 {
            let fov = tenth as f32 / 10.0;
            assert_eq!(changed(fov, 1.0).to_bits(), fov.to_bits());
        }
    }

    #[test]
    fn aiming_scopes_and_what_is_no_view_are_left_alone() {
        for part in choices() {
            for fov in [0.0, 1.0, 8.0, 20.0, 33.0, AIMING, 130.5, -5.0, f32::INFINITY] {
                assert_eq!(changed(fov, part), fov, "{part} {fov}");
            }
            assert!(changed(f32::NAN, part).is_nan());
        }
    }

    /// Raising a weapon only ever narrows the view, with each choice, and no
    /// view passes the title's limits.
    #[test]
    fn a_narrower_view_of_the_titles_stays_the_narrower_one() {
        for part in choices() {
            let mut last = 0.0;
            for tenth in 10..=1300 {
                let now = changed(tenth as f32 / 10.0, part);
                assert!(now > last || now == 130.0, "{part}: {} gives {now} after {last}", tenth as f32 / 10.0);
                assert!(TITLES.contains(&now));
                last = now;
            }
        }
    }

    /// Refused before anything of the image is read (there is none here).
    #[test]
    fn no_hook_when_switched_off_or_for_another_build() {
        // SAFETY: both return before they touch the image.
        unsafe {
            assert!(hook(BUILD_1_0_2_1, 0, true).is_err());
            assert!(hook("0123456789abcdef", 0, false).is_err());
        }
        assert!(is_off(" OFF ") && !is_off("100%") && !is_off("0.9"));
    }

    /// At the title's own width the routine does not even look at the registers.
    #[test]
    fn at_100_percent_the_routine_touches_nothing() {
        assert_eq!(chosen(), 1.0);
        // SAFETY: it returns before it reads through the pointer.
        unsafe { making(std::ptr::null_mut()) };
        assert!(UNDER_WAY.with_borrow(Vec::is_empty));
    }

    #[test]
    fn only_the_gameplay_camera_in_third_person_and_held_in_menus() {
        let held = AtomicBool::new(false);
        assert!(!ours(None, false, &held), "before the first tick in play");
        assert!(ours(Some(true), false, &held));
        assert!(ours(None, false, &held), "a menu over it");
        assert!(!ours(Some(false), false, &held), "a cutscene");
        assert!(!ours(None, false, &held), "a menu over the cutscene");
        assert!(!ours(Some(true), true, &held), "first person");
    }

    #[test]
    fn the_copy_has_the_titles_value_again_after_the_call() {
        let mut frame = [0u8; 0xb0];
        let at = frame.as_mut_ptr() as u64 + FRAME_FOV;
        UNDER_WAY.with_borrow_mut(|calls| calls.push((0x1234, at, 49.5)));
        let mut slot = 0u64;
        // SAFETY: a frame and a slot of the test's own.
        unsafe { made(0, &mut slot) };
        assert_eq!(slot, 0x1234);
        // SAFETY: as above.
        assert_eq!(unsafe { (at as *const f32).read_unaligned() }, 49.5);
        assert!(UNDER_WAY.with_borrow(Vec::is_empty));
    }
}
