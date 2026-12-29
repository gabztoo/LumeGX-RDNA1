//! Keys by their place on the keyboard: a window message's scan code to the code the title's
//! mapper knows the key by (`KEY_*`, the virtual key the US layout has there), the pair the
//! title's keyboard reading makes that code of, and what the player's layout prints on it.

/// Escape while a menu of the title's is open ([`super::feed`]): a source of its own, so that one
/// key pauses in play and goes back in menus. `KEY_RAGE_EXTRA1`, which no keyboard sends.
pub(crate) const MENU_ESCAPE: u8 = 0xF0;
pub(crate) const ESCAPE: u8 = 0x1B;
const NUMPAD_ENTER: u8 = 0xFD;

/// The codes of the keys without the extended bit, by scan code from 1; 0 for none.
const PLAIN: [u8; 0x58] = [
    0x1B, b'1', b'2', b'3', b'4', b'5', b'6', b'7', b'8', b'9', b'0', 0xBD, 0xBB, 0x08, 0x09, // 0x01
    b'Q', b'W', b'E', b'R', b'T', b'Y', b'U', b'I', b'O', b'P', 0xDB, 0xDD, 0x0D, 0xA2, // 0x10
    b'A', b'S', b'D', b'F', b'G', b'H', b'J', b'K', b'L', 0xBA, 0xDE, 0xC0, 0xA0, 0xDC, // 0x1E
    b'Z', b'X', b'C', b'V', b'B', b'N', b'M', 0xBC, 0xBE, 0xBF, 0xA1, 0x6A, 0xA4, 0x20, 0x14, // 0x2C
    0x70, 0x71, 0x72, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x13, 0x91, // 0x3B
    0x67, 0x68, 0x69, 0x6D, 0x64, 0x65, 0x66, 0x6B, 0x61, 0x62, 0x63, 0x60, 0x6E, // 0x47
    0, 0, 0xE2, 0x7A, 0x7B, // 0x54
];

/// `(scan code, code)` of the keys with the extended bit.
const EXTENDED: [(u8, u8); 20] = [
    (0x1C, NUMPAD_ENTER),
    (0x1D, 0xA3),
    (0x35, 0x6F),
    (0x37, 0x2C),
    (0x38, 0xA5),
    (0x45, 0x90),
    (0x47, 0x24),
    (0x48, 0x26),
    (0x49, 0x21),
    (0x4B, 0x25),
    (0x4D, 0x27),
    (0x4F, 0x23),
    (0x50, 0x28),
    (0x51, 0x22),
    (0x52, 0x2D),
    (0x53, 0x2E),
    (0x5B, 0x5B),
    (0x5C, 0x5C),
    (0x5D, 0x5D),
    (0x36, 0xA1),
];

/// The code of the key at `scan`; of a key without a place there (a program's, a remote desk's)
/// that of its virtual key.
pub(crate) fn code(scan: u8, extended: bool, virtual_key: u8) -> Option<u8> {
    let placed = if extended {
        EXTENDED.iter().find(|k| k.0 == scan).map(|k| k.1)
    } else {
        usize::from(scan).checked_sub(1).and_then(|at| PLAIN.get(at)).copied().filter(|&c| c != 0)
    };
    placed.or(match virtual_key {
        // No key, mouse buttons, and what the title gives no source.
        0..=0x07 | 0xFF => None,
        0x10 => Some(0xA0),
        0x11 => Some(0xA2),
        0x12 => Some(0xA4),
        other => Some(other),
    })
}

/// The scan code and the virtual key from which the title's keyboard reading makes `code`: it
/// takes the cursor keys for the number pad's unless the scan code is an extended one.
pub(crate) fn reading(code: u8) -> (u32, u8) {
    match code {
        0x0D => (0x1C, 0x0D),
        NUMPAD_ENTER => (0xE01C, 0x0D),
        0x21..=0x28 | 0x2D | 0x2E => {
            let scan = EXTENDED.iter().find(|k| k.1 == code).map_or(0, |k| k.0);
            (0xE000 | u32::from(scan), code)
        }
        other => (0, other),
    }
}

/// The scan code of a key without the extended bit.
fn plain_scan(code: u8) -> Option<u8> {
    PLAIN.iter().position(|&c| c == code).map(|at| at as u8 + 1)
}

/// What a key cap shows for a source of keyboard or mouse. A key whose print differs by layout is
/// named as `printed` gives it for its scan code.
pub(crate) fn label(source: u32, printed: &dyn Fn(u8) -> Option<char>) -> Option<String> {
    let fixed = match source {
        0x1000 => "LMB",
        0x1001 => "RMB",
        0x1002 => "MMB",
        0x1003 => "M4",
        0x1004 => "M5",
        0x1008 => "Wh\u{2191}",
        0x1009 => "Wh\u{2193}",
        0x100A | 0x100B => "Mouse",
        0x08 => "\u{232B}",
        0x09 => "Tab",
        0x0D | 0xFD => "\u{21B5}",
        0x13 => "Pause",
        0x14 => "Caps",
        0x1B | 0xF0 => "Esc",
        0x20 => "Space",
        0x21 => "PgUp",
        0x22 => "PgDn",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "\u{2190}",
        0x26 => "\u{2191}",
        0x27 => "\u{2192}",
        0x28 => "\u{2193}",
        0x2D => "Ins",
        0x2E => "Del",
        0x6A => "Num*",
        0x6B => "Num+",
        0x6D => "Num-",
        0x6E => "Num.",
        0x6F => "Num/",
        0xA0 | 0xA1 => "Shift",
        0xA2 | 0xA3 => "Ctrl",
        0xA4 | 0xA5 => "Alt",
        0x30..=0x39 => return char::from_u32(source).map(String::from),
        0x60..=0x69 => return Some(format!("Num{}", source - 0x60)),
        0x70..=0x87 => return Some(format!("F{}", source - 0x6F)),
        _ => {
            let code = u8::try_from(source).ok()?;
            let us = match code {
                b'A'..=b'Z' => char::from(code),
                0xBA => ';',
                0xBB => '=',
                0xBC => ',',
                0xBD => '-',
                0xBE => '.',
                0xBF => '/',
                0xC0 => '`',
                0xDB => '[',
                0xDC => '\\',
                0xDD => ']',
                0xDE => '\'',
                0xE2 => '<',
                _ => return None,
            };
            let shown = plain_scan(code).and_then(printed).unwrap_or(us);
            return Some(shown.to_uppercase().collect());
        }
    };
    Some(fixed.to_owned())
}

/// What the layout of the window with the focus prints on the key at `scan`.
#[cfg(windows)]
pub(crate) fn printed(scan: u8) -> Option<char> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayout, MAPVK_VK_TO_CHAR, MAPVK_VSC_TO_VK_EX, MapVirtualKeyExW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    // SAFETY: plain queries.
    let character = unsafe {
        let thread = GetWindowThreadProcessId(GetForegroundWindow(), std::ptr::null_mut());
        let layout = GetKeyboardLayout(thread);
        let key = MapVirtualKeyExW(u32::from(scan), MAPVK_VSC_TO_VK_EX, layout);
        if key == 0 {
            return None;
        }
        // (The top bit says a dead key: its character is below it all the same.)
        MapVirtualKeyExW(key, MAPVK_VK_TO_CHAR, layout) & 0x7FFF_FFFF
    };
    char::from_u32(character).filter(|c| !c.is_control() && !c.is_whitespace())
}

#[cfg(not(windows))]
pub(crate) fn printed(_: u8) -> Option<char> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_read_by_their_place() {
        // The scan code decides: on AZERTY the key at Q's place sends the virtual key A.
        assert_eq!(code(0x10, false, b'A'), Some(b'Q'));
        assert_eq!(code(0x11, false, b'Z'), Some(b'W'));
        assert_eq!(code(0x1E, false, b'Q'), Some(b'A'));
        assert_eq!(code(0x2C, false, b'W'), Some(b'Z'));
        assert_eq!(code(0x39, false, 0x20), Some(0x20));
        assert_eq!(code(0x01, false, 0x1B), Some(0x1B));
        assert_eq!(code(0x3B, false, 0x70), Some(0x70));
        assert_eq!(code(0x58, false, 0x7B), Some(0x7B));
        assert_eq!(code(0x47, false, 0x24), Some(0x67), "the number pad, num lock off");
        assert_eq!(code(0x53, false, 0x2E), Some(0x6E));
        assert_eq!(code(0x56, false, 0xE2), Some(0xE2));
    }

    #[test]
    fn left_and_right_and_the_cursor_keys_are_told_apart() {
        assert_eq!(code(0x2A, false, 0x10), Some(0xA0));
        assert_eq!(code(0x36, false, 0x10), Some(0xA1));
        assert_eq!(code(0x1D, false, 0x11), Some(0xA2));
        assert_eq!(code(0x1D, true, 0x11), Some(0xA3));
        assert_eq!(code(0x38, false, 0x12), Some(0xA4));
        assert_eq!(code(0x38, true, 0x12), Some(0xA5));
        assert_eq!(code(0x48, true, 0x26), Some(0x26));
        assert_eq!(code(0x1C, false, 0x0D), Some(0x0D));
        assert_eq!(code(0x1C, true, 0x0D), Some(0xFD));
    }

    #[test]
    fn a_key_without_a_place_goes_by_its_virtual_key() {
        assert_eq!(code(0, false, b'W'), Some(b'W'));
        assert_eq!(code(0, false, 0x10), Some(0xA0));
        assert_eq!(code(0, false, 0), None);
        assert_eq!(code(0, false, 1), None);
    }

    /// The title's own way from a reading to a code (0x1443a1f60), for the keys it changes.
    fn as_the_title_reads(scan: u32, key: u8) -> u8 {
        let extended = scan & 0xE000 == 0xE000;
        match key {
            0x0D if extended => 0xFD,
            0x0C => 101,
            0x21 if !extended => 105,
            0x22 if !extended => 99,
            0x23 if !extended => 97,
            0x24 if !extended => 103,
            0x25 if !extended => 100,
            0x26 if !extended => 104,
            0x27 if !extended => 102,
            0x28 if !extended => 98,
            0x2D if !extended => 96,
            0x2E if !extended => 190,
            other => other,
        }
    }

    #[test]
    fn every_code_comes_back_from_the_titles_reading() {
        let placed = PLAIN.into_iter().filter(|&c| c != 0).chain(EXTENDED.map(|k| k.1)).chain([MENU_ESCAPE]);
        for code in placed {
            let (scan, key) = reading(code);
            assert_eq!(as_the_title_reads(scan, key), code, "{code:#x}");
            assert!(scan != 0 || key != 0);
        }
    }

    #[test]
    fn labels_follow_the_layout_and_digits_stay_digits() {
        let azerty = |scan: u8| Some(match scan {
            0x10 => 'A',
            0x11 => 'Z',
            0x02 => '&',
            0x1A => '^',
            _ => return None,
        });
        let show = |source| label(source, &azerty);
        assert_eq!(show(u32::from(b'Q')).as_deref(), Some("A"));
        assert_eq!(show(u32::from(b'W')).as_deref(), Some("Z"));
        assert_eq!(show(u32::from(b'E')).as_deref(), Some("E"), "no answer: the US print");
        assert_eq!(show(u32::from(b'1')).as_deref(), Some("1"));
        assert_eq!(show(0xDB).as_deref(), Some("^"));
        assert_eq!(show(0xA0).as_deref(), Some("Shift"));
        assert_eq!(show(0x1000).as_deref(), Some("LMB"));
        assert_eq!(show(0x74).as_deref(), Some("F5"));
        assert_eq!(show(0x69).as_deref(), Some("Num9"));
        assert_eq!(show(0x2003), None);
    }
}
