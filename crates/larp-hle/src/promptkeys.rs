//! The key a prompt shows, chosen as the title makes the prompt.
//!
//! The title turns a prompt's text (`~INPUT_VEH_HORN~`) into the numbers of
//! icons that picture gamepad controls. The icon movie redrawn for the
//! keyboard (`larp_game::prompts`) has an icon for every key besides; right
//! after the title has read the text, each control's icon is replaced with
//! that of the key that does the control's job where the player is, with
//! the bindings as they are now: W for the gas at the wheel, G for the horn.
//! A control no key does the job of keeps its icon.

use std::cell::Cell;
use std::ffi::CStr;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use larp_loader::callhook::{self, Regs};

use crate::modules::gameinput;

/// The build the offsets are for: the first 16 digits of its executable's BLAKE3.
const BUILD_1_0_2_1: &str = "b99f876b74d4a77f";
/// The call that reads a prompt's text for the icons it shows, and the function called:
/// `(parser, text, out)`, with the text NUL-terminated and [`Icons`] written to `out`.
/// (`0x1be_4755` calls it too, and is left alone.)
const READ_CALL_SITE: usize = 0x1be_3e06;
const READ_TEXT: usize = 0x5b6_c900;

/// The most icons one prompt has.
const MOST_ICONS: usize = 6;
/// [`Icons::kind`] of a text that names an input.
const INPUT: u32 = 5;

/// The start of what the title reads out of a prompt's text.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Icons {
    numbers: [u32; MOST_ICONS],
    count: u32,
    kind: u32,
}

/// `LARP_SHOWN_KEYS`: on; `0` has the prompts show the keys bound on foot at the start, and at the wheel
/// `Shift` and `Ctrl` only lean, as up to 1.0.17.
pub(crate) fn on() -> bool {
    static ON: LazyLock<bool> = LazyLock::new(|| larp_core::switch::on_or("LARP_SHOWN_KEYS", true));
    *ON
}

static RETURN_STUB: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// The read under way on this thread: the return address, the text, and where the
    /// icons go.
    static UNDER_WAY: Cell<(u64, usize, usize)> = const { Cell::new((0, 0, 0)) };
}

/// The input a prompt's text names: `INPUT_VEH_HORN` of `~INPUT_VEH_HORN|Hint~`.
fn input_name(text: &str) -> &str {
    let text = text.strip_prefix('~').unwrap_or(text);
    text.split(['~', '|']).next().unwrap_or_default()
}

/// Each icon of `icons` that pictures a control replaced with the one of the keys `keys`
/// gives for it, when the movie has it (`icon`).
fn show_keys(
    icons: &mut Icons,
    keys: impl Fn(&[larp_core::pad::PadControl]) -> Option<Vec<u8>>,
    icon: impl Fn(&[u8]) -> Option<u32>,
) {
    if icons.kind != INPUT {
        return;
    }
    let count = usize::try_from(icons.count).map_or(MOST_ICONS, |count| count.min(MOST_ICONS));
    for number in &mut icons.numbers[..count] {
        let shown = larp_game::prompts::icon_controls(*number).and_then(&keys).and_then(|keys| icon(&keys));
        if let Some(shown) = shown {
            *number = shown;
        }
    }
}

unsafe extern "C" fn reading(regs: *mut Regs) {
    let stub = RETURN_STUB.load(Ordering::Acquire);
    // SAFETY: `callhook`'s saved registers, whose `ret` may be replaced with a stub of its own.
    let regs = unsafe { &mut *regs };
    if stub == 0 || regs.rdx == 0 || regs.r8 == 0 {
        return;
    }
    #[expect(clippy::cast_possible_truncation, reason = "addresses of a 64-bit process")]
    UNDER_WAY.set((regs.ret, regs.rdx as usize, regs.r8 as usize));
    regs.ret = stub as u64;
}

unsafe extern "C" fn read(rax: u64, back_to: *mut u64) {
    let (back, text, icons) = UNDER_WAY.get();
    // SAFETY: the stub's slot for the return address.
    unsafe { *back_to = back };
    // The function answers in al whether the text was read.
    if rax & 0xFF == 0 {
        return;
    }
    // SAFETY: the text and the record the title passed and still holds: this runs before its
    // caller goes on.
    let (text, icons) = unsafe { (CStr::from_ptr(text as *const _), &mut *(icons as *mut Icons)) };
    let name = text.to_str().map(input_name).unwrap_or_default();
    let title = *icons;
    show_keys(icons, |controls| gameinput::keys_here(controls, name), larp_game::prompts::key_icon);
    tracing::debug!(name, from = ?title.numbers, to = ?icons.numbers, "prompts: the keys shown");
}

/// Has prompts show the keys that work where the player is, if the image is build 1.0.2.1
/// (`blake3_hex`).
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(blake3_hex: &str, base: usize) {
    if !on() {
        tracing::info!("prompts: the keys shown are those bound on foot at the start (LARP_SHOWN_KEYS)");
        return;
    }
    if !blake3_hex.to_ascii_lowercase().starts_with(BUILD_1_0_2_1) {
        tracing::warn!("prompts: not for this build, the keys shown are those bound on foot at the start");
        return;
    }
    let placed = callhook::after_stub(read).and_then(|stub| {
        RETURN_STUB.store(stub, Ordering::Release);
        // SAFETY: the caller's promise; the bytes are checked to be that call first.
        unsafe { callhook::redirect_call(base + READ_CALL_SITE, base + READ_TEXT, reading) }
    });
    match placed {
        Ok(()) => tracing::info!("prompts: the keys shown follow the bindings and the vehicle"),
        Err(e) => tracing::warn!(error = %e, "prompts: not hooked, the keys shown are those bound on foot at the start"),
    }
}

#[cfg(test)]
mod tests {
    use larp_core::pad::PadControl as C;

    use super::*;

    #[test]
    fn the_name_of_an_input_ends_at_its_options_or_its_tilde() {
        for text in ["~INPUT_VEH_HORN~", "INPUT_VEH_HORN", "~INPUT_VEH_HORN|PromptId=X~ now", "INPUT_VEH_HORN|Hint"] {
            assert_eq!(input_name(text), "INPUT_VEH_HORN", "{text}");
        }
        assert_eq!(input_name(""), "");
    }

    #[test]
    fn only_icons_of_controls_a_key_is_known_for_change() {
        // RT, A, a number of no control, L3; the last two are past the count.
        let title = Icons { numbers: [37, 30, 900, 16, 37, 37], count: 4, kind: INPUT };
        let keys = |controls: &[C]| match controls {
            [C::RightTrigger] => Some(vec![b'W']),
            [C::A] => Some(vec![0x07]),
            _ => None,
        };
        let icon = |keys: &[u8]| (keys == [b'W']).then_some(150);
        let mut shown = title;
        show_keys(&mut shown, keys, icon);
        assert_eq!(shown, Icons { numbers: [150, 30, 900, 16, 37, 37], ..title });

        // A text that names an icon by its number, not an input, keeps it.
        let mut other = Icons { kind: 1, ..title };
        show_keys(&mut other, keys, icon);
        assert_eq!(other.numbers, title.numbers);

        // A count past the record is not followed.
        let mut wild = Icons { numbers: [37; MOST_ICONS], count: u32::MAX, kind: INPUT };
        show_keys(&mut wild, keys, icon);
        assert_eq!(wild.numbers, [150; MOST_ICONS]);
    }
}
