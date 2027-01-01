//! The keyboards and mice plugged in, as the Controls page draws them.
//!
//! What a device says of itself is of little use: a 60% keyboard answers with 264 keys, a gaming
//! mouse is a keyboard too (its macros) and a keyboard a mouse. So a device is what its first
//! interface is, and a keyboard's size comes from its model's name; where that says nothing, the
//! player's choice does, kept in `input-devices.json` by the device's ids.
use std::sync::mpsc::{Receiver, channel};

/// The sizes of keyboard, widest first.
pub const SIZES: [&str; 5] = ["Full size", "TKL", "75%", "65%", "60%"];
const FULL: usize = 0;
const TKL: usize = 1;
const S75: usize = 2;
const S65: usize = 3;
const S60: usize = 4;

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    /// `vid:pid`, or the path's hash where it has none: the key of the player's choice.
    pub id: String,
    pub name: String,
    pub mouse: bool,
    /// A mouse's buttons as Windows counts them (5 at most reach a game).
    pub buttons: u32,
    /// A keyboard's size by its name.
    pub size: Option<usize>,
}

/// A keyboard's size from its model's name.
pub fn size_of(name: &str) -> Option<usize> {
    let n = name.to_ascii_lowercase();
    let has = |list: &[&str]| list.iter().any(|w| n.contains(w));
    let word = |w: &str| n.split(|c: char| !c.is_ascii_alphanumeric() && c != '%').any(|p| p == w);
    if has(&["blackwidow v3 mini", "k65 mini", "k65 rgb mini", "one 2 sf", "one 3 sf", "falchion", "alloy origins 65", "g515 65"]) || word("65%") || word("65") {
        return Some(S65);
    }
    if has(&["huntsman mini", "huntsman v3 pro mini", "apex pro mini", "apex 9 mini", "one 2 mini", "one 3 mini", "ducky mini", "wooting 60", "anne pro", "k60 mini", "pro x 60"])
        || ["60%", "60", "rk61", "gk61", "sk61", "gk64"].iter().any(|w| word(w))
    {
        return Some(S60);
    }
    if has(&["azoth", "gmmk pro", "k65 plus", "blackwidow v4 75"]) || word("75%") || word("75") {
        return Some(S75);
    }
    if has(&["tkl", "tenkeyless", "tournament edition", "wooting two he 80", "wooting 80", "apex 9"]) || word("87") || word("g pro") {
        return Some(TKL);
    }
    let full = [
        "blackwidow", "huntsman", "ornata", "cynosa", "deathstalker", "apex 3", "apex 5", "apex 7", "apex pro", "k55", "k60", "k68", "k70", "k95", "k100",
        "g213", "g413", "g512", "g513", "g613", "g810", "g815", "g910", "g915", "mx keys", "alloy core", "alloy elite", "strix scope", "wooting two",
    ];
    if has(&full) { Some(FULL) } else { None }
}

/// The rows of a keyboard: a key, `:` and its width in keys where not 1; `-` is a gap, `@` a key
/// the game cannot be given.
pub fn rows(size: usize) -> &'static [&'static str] {
    match size {
        FULL | TKL => &[
            "ESC -:1 F1 F2 F3 F4 -:.5 F5 F6 F7 F8 -:.5 F9 F10 F11 F12 -:.25 @Prt @Scr @Brk",
            "GRAVE 1 2 3 4 5 6 7 8 9 0 MINUS EQUALS BACKSPACE:2 -:.25 INSERT HOME PAGEUP",
            "TAB:1.5 Q W E R T Y U I O P LBRACKET RBRACKET BACKSLASH:1.5 -:.25 DELETE END PAGEDOWN",
            "CAPSLOCK:1.75 A S D F G H J K L SEMICOLON QUOTE ENTER:2.25",
            "SHIFT:2.25 Z X C V B N M COMMA PERIOD SLASH RSHIFT:2.75 -:1.25 UP",
            "CTRL:1.25 @Win:1.25 ALT:1.25 SPACE:6.25 RALT:1.25 @Fn:1.25 @Menu:1.25 RCTRL:1.25 -:.25 LEFT DOWN RIGHT",
        ],
        S75 => &[
            "ESC F1 F2 F3 F4 F5 F6 F7 F8 F9 F10 F11 F12 @Prt INSERT DELETE",
            "GRAVE 1 2 3 4 5 6 7 8 9 0 MINUS EQUALS BACKSPACE:2 HOME",
            "TAB:1.5 Q W E R T Y U I O P LBRACKET RBRACKET BACKSLASH:1.5 PAGEUP",
            "CAPSLOCK:1.75 A S D F G H J K L SEMICOLON QUOTE ENTER:2.25 PAGEDOWN",
            "SHIFT:2.25 Z X C V B N M COMMA PERIOD SLASH RSHIFT:1.75 UP END",
            "CTRL:1.25 @Win:1.25 ALT:1.25 SPACE:6.25 RALT @Fn RCTRL LEFT DOWN RIGHT",
        ],
        S65 => &[
            "ESC 1 2 3 4 5 6 7 8 9 0 MINUS EQUALS BACKSPACE:2 DELETE",
            "TAB:1.5 Q W E R T Y U I O P LBRACKET RBRACKET BACKSLASH:1.5 PAGEUP",
            "CAPSLOCK:1.75 A S D F G H J K L SEMICOLON QUOTE ENTER:2.25 PAGEDOWN",
            "SHIFT:2.25 Z X C V B N M COMMA PERIOD SLASH RSHIFT:1.75 UP END",
            "CTRL:1.25 @Win:1.25 ALT:1.25 SPACE:6.25 RALT @Fn RCTRL LEFT DOWN RIGHT",
        ],
        _ => &[
            "ESC 1 2 3 4 5 6 7 8 9 0 MINUS EQUALS BACKSPACE:2",
            "TAB:1.5 Q W E R T Y U I O P LBRACKET RBRACKET BACKSLASH:1.5",
            "CAPSLOCK:1.75 A S D F G H J K L SEMICOLON QUOTE ENTER:2.25",
            "SHIFT:2.25 Z X C V B N M COMMA PERIOD SLASH RSHIFT:2.75",
            "CTRL:1.25 @Win:1.25 ALT:1.25 SPACE:6.25 RALT:1.25 @Fn:1.25 @Menu:1.25 RCTRL:1.25",
        ],
    }
}
/// A row's keys with their widths.
pub fn keys(row: &'static str) -> impl Iterator<Item = (&'static str, f32)> {
    row.split_whitespace().map(|t| {
        let (k, w) = t.split_once(':').unwrap_or((t, "1"));
        (k, w.parse().unwrap_or(1.))
    })
}
/// Whether a keyboard of this size has a key of its own for `k`, without Fn.
pub fn has(size: usize, k: &str) -> bool {
    k.starts_with("MOUSE")
        || k.eq_ignore_ascii_case("none")
        || matches!(k, "LSHIFT" | "LCTRL" | "LALT")
        || size == FULL && k.starts_with("NUM")
        || rows(size).iter().any(|r| keys(r).any(|(name, _)| name.eq_ignore_ascii_case(k)))
}

/// One interface of a device, as Raw Input lists it.
struct Part {
    path: String,
    mouse: bool,
    buttons: u32,
    name: String,
}
/// `hid#vid_1532&pid_0257&mi_00&col01#...`: the ids, and the interface and collection.
fn ids(path: &str) -> (String, (u32, u32)) {
    let p = path.to_ascii_lowercase();
    // Bluetooth writes `vid&021532_pid&0257`, the vendor behind two digits of its source.
    let after = |tag: &str, long: usize| -> Option<String> {
        let rest = &p[p.find(tag)? + tag.len()..];
        let hex: String = rest.trim_start_matches(['_', '&']).chars().take_while(char::is_ascii_hexdigit).collect();
        Some(hex[hex.len().saturating_sub(long)..].to_owned()).filter(|h| h.len() == long)
    };
    let number = |tag: &str| {
        p.find(tag).and_then(|i| u32::from_str_radix(&p[i + tag.len()..].chars().take(2).collect::<String>(), 16).ok()).unwrap_or(0)
    };
    let id = match (after("vid", 4), after("pid", 4)) {
        (Some(v), Some(d)) => format!("{v}:{d}"),
        // A laptop's own (`ACPI#...`): its hardware's name.
        _ => p.trim_start_matches(r"\\?\").split('#').take(2).collect::<Vec<_>>().join(":").replace([' ', '='], "-"),
    };
    (id, (number("&mi_"), number("&col")))
}
/// The devices behind the interfaces, each once and as what it is.
fn gather(mut parts: Vec<Part>) -> Vec<Device> {
    parts.sort_by_key(|p| ids(&p.path).1);
    let mut out: Vec<Device> = vec![];
    for p in &parts {
        let (id, _) = ids(&p.path);
        let real = !p.path.to_ascii_lowercase().contains("root#rdp") && !id.starts_with("root:");
        if !real {
            continue;
        }
        match out.iter_mut().find(|d| d.id == id) {
            Some(d) => {
                if d.name.is_empty() {
                    d.name = p.name.clone();
                }
                if p.mouse {
                    d.buttons = d.buttons.max(p.buttons);
                }
            }
            None => out.push(Device { id, name: p.name.clone(), mouse: p.mouse, buttons: if p.mouse { p.buttons } else { 0 }, size: None }),
        }
    }
    // A receiver is both at once: a keyboard and a mouse behind one id.
    let receivers: Vec<Device> = out
        .iter()
        .filter(|d| d.name.to_ascii_lowercase().contains("receiver"))
        .filter_map(|d| {
            let other = parts.iter().find(|p| ids(&p.path).0 == d.id && p.mouse != d.mouse)?;
            Some(Device { mouse: other.mouse, buttons: parts.iter().filter(|p| ids(&p.path).0 == d.id).map(|p| p.buttons).max().unwrap_or(0), ..d.clone() })
        })
        .collect();
    out.extend(receivers);
    for d in &mut out {
        if d.name.trim().is_empty() {
            d.name = match (d.mouse, d.id.contains(':') && !d.id.starts_with("acpi")) {
                (true, _) => "Mouse",
                (false, true) => "Keyboard",
                (false, false) => "Built-in keyboard",
            }
            .into();
        }
        d.size = if d.mouse { None } else { size_of(&d.name) };
    }
    // The ones known by name lead: the first of each kind is the one drawn.
    out.sort_by_key(|d| (d.mouse, d.size.is_none(), matches!(d.name.as_str(), "Mouse" | "Keyboard" | "Built-in keyboard")));
    out
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Raw {
    handle: usize,
    kind: u32,
}
#[link(name = "user32")]
unsafe extern "system" {
    fn GetRawInputDeviceList(list: *mut Raw, n: *mut u32, size: u32) -> u32;
    fn GetRawInputDeviceInfoW(handle: usize, query: u32, data: *mut core::ffi::c_void, len: *mut u32) -> u32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateFileW(name: *const u16, access: u32, share: u32, security: *const core::ffi::c_void, how: u32, flags: u32, template: isize) -> isize;
    fn CloseHandle(h: isize) -> i32;
    fn ReadFile(h: isize, buffer: *mut u8, len: u32, got: *mut u32, overlapped: *mut core::ffi::c_void) -> i32;
}
#[link(name = "hid")]
unsafe extern "system" {
    fn HidD_GetProductString(h: isize, buffer: *mut core::ffi::c_void, len: u32) -> u8;
    fn HidD_GetPreparsedData(h: isize, data: *mut isize) -> u8;
    fn HidD_FreePreparsedData(data: isize) -> u8;
    fn HidP_GetCaps(data: isize, caps: *mut [u16; 32]) -> i32;
}
/// The reports of the controller at `path`, each given to `each` with whether it came over
/// Bluetooth, until that answers false or the controller is gone. Shared with whoever else reads.
pub fn read_reports(path: &str, mut each: impl FnMut(&[u8], bool) -> bool) {
    let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
    // SAFETY: the handle and the description are let go of below; the buffers outlive their calls.
    unsafe {
        let h = CreateFileW(wide.as_ptr(), 0x8000_0000, 3, std::ptr::null(), 3, 0, 0);
        if h == -1 {
            return;
        }
        // HIDP_CAPS: its third number is how long a report is, and a read takes no less.
        let (mut data, mut caps) = (0, [0u16; 32]);
        if HidD_GetPreparsedData(h, &mut data) != 0 {
            HidP_GetCaps(data, &mut caps);
            HidD_FreePreparsedData(data);
        }
        let mut report = vec![0u8; caps[2].into()];
        let bluetooth = path.to_ascii_lowercase().contains("{00001124-") || report.len() > 64;
        let mut got = 0;
        while !report.is_empty() && ReadFile(h, report.as_mut_ptr(), report.len() as u32, &mut got, std::ptr::null_mut()) != 0 && each(&report[..got as usize], bluetooth) {}
        CloseHandle(h);
    }
}
/// The input devices there are, by handle: cheap, to see that one came or went.
fn handles() -> Vec<Raw> {
    let (mut n, size) = (0, size_of_raw());
    unsafe { GetRawInputDeviceList(std::ptr::null_mut(), &mut n, size) };
    let mut list = vec![Raw::default(); n.min(4096) as usize];
    let mut n = list.len() as u32;
    let got = if n == 0 { 0 } else { unsafe { GetRawInputDeviceList(list.as_mut_ptr(), &mut n, size) } };
    list.truncate(if got == u32::MAX { 0 } else { got as usize });
    list
}
fn size_of_raw() -> u32 {
    std::mem::size_of::<Raw>() as u32
}
fn path_of(r: Raw) -> Option<String> {
    let mut name = [0u16; 1024];
    let mut len = 1024;
    let n = unsafe { GetRawInputDeviceInfoW(r.handle, 0x2000_0007, name.as_mut_ptr().cast(), &mut len) };
    (n > 0 && n < 1024).then(|| String::from_utf16_lossy(&name[..n as usize]).trim_end_matches('\0').to_owned())
}
/// Whether a path is a DualSense's, or a DualSense Edge's: the ones larp reads as such.
fn is_sense(path: &str) -> bool {
    matches!(ids(path).0.as_str(), "054c:0ce6" | "054c:0df2")
}
/// Names and button counts only: no key or movement is read.
fn part(r: Raw) -> Option<Part> {
    let path = path_of(r)?;
    // RID_DEVICE_INFO: its size, the kind, then (mouse) id, buttons, rate, wheel.
    let mut info = [0u32; 8];
    info[0] = 32;
    let mut len = 32;
    unsafe { GetRawInputDeviceInfoW(r.handle, 0x2000_000b, info.as_mut_ptr().cast(), &mut len) };
    let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let mut product = [0u16; 127];
    unsafe {
        // Opened for nothing but its name; the keyboard in use stays Windows'.
        let h = CreateFileW(wide.as_ptr(), 0, 3, std::ptr::null(), 3, 0, 0);
        if h != -1 {
            if HidD_GetProductString(h, product.as_mut_ptr().cast(), 252) == 0 {
                product = [0; 127];
            }
            CloseHandle(h);
        }
    }
    let end = product.iter().position(|c| *c == 0).unwrap_or(product.len());
    let mouse = r.kind == 0;
    Some(Part { path, mouse, buttons: if mouse { info[3] } else { 0 }, name: String::from_utf16_lossy(&product[..end]).trim().to_owned() })
}

/// Looks again whenever a device comes or goes; the asking is on a thread, since a sleeping
/// wireless device can take its time to answer.
#[derive(Default)]
pub struct Watch {
    seen: Option<Vec<usize>>,
    rx: Option<Receiver<Vec<Device>>>,
    pub devices: Vec<Device>,
    /// The DualSense controllers, by path.
    pub senses: Vec<String>,
}
impl Watch {
    pub fn look(&mut self) {
        if let Some(d) = self.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.devices = d;
            self.rx = None;
        }
        if self.rx.is_some() {
            return;
        }
        let list = handles();
        let now: Vec<usize> = list.iter().map(|r| r.handle).collect();
        if self.seen.as_ref() == Some(&now) {
            return;
        }
        self.seen = Some(now);
        self.senses = list.iter().filter(|r| r.kind == 2).filter_map(|r| path_of(*r)).filter(|p| is_sense(p)).collect();
        let (tx, rx) = channel();
        self.rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(gather(list.into_iter().filter(|r| r.kind < 2).filter_map(part).collect()));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn p(path: &str, mouse: bool, buttons: u32, name: &str) -> Part {
        Part { path: path.into(), mouse, buttons, name: name.into() }
    }
    /// As a real PC lists them: each of the two is both a keyboard and a mouse.
    #[test]
    fn a_keyboard_and_a_mouse_are_told_apart() {
        let d = gather(vec![
            p(r"\\?\HID#VID_1532&PID_0257&MI_02#8&fd66f1b&0&0000#{x}", true, 5, "Razer Huntsman Mini"),
            p(r"\\?\HID#VID_1038&PID_183C&MI_01&Col01#8&62fb075&0&0000#{x}", true, 5, ""),
            p(r"\\?\HID#VID_1038&PID_183C&MI_03&Col01#8&209fb8fa&0&0000#{x}", false, 0, "SteelSeries Rival 5"),
            p(r"\\?\HID#VID_1038&PID_183C&MI_01&Col02#8&62fb075&0&0001#{x}", false, 0, ""),
            p(r"\\?\HID#VID_1532&PID_0257&MI_00#8&31458153&0&0000#{x}", false, 0, "Razer Huntsman Mini"),
        ]);
        let short: Vec<_> = d.iter().map(|d| (d.name.as_str(), d.mouse, d.size, d.id.as_str())).collect();
        assert_eq!(short, [("Razer Huntsman Mini", false, Some(S60), "1532:0257"), ("SteelSeries Rival 5", true, None, "1038:183c")]);
        assert_eq!(d[1].buttons, 5);
    }
    #[test]
    fn a_receiver_is_both_and_a_laptop_has_a_keyboard() {
        let d = gather(vec![
            p(r"\\?\HID#VID_046D&PID_C52B&MI_00#1#{x}", false, 0, "USB Receiver"),
            p(r"\\?\HID#VID_046D&PID_C52B&MI_01&Col01#1#{x}", true, 16, "USB Receiver"),
            p(r"\\?\ACPI#PNP0303#4&1#{x}", false, 0, ""),
        ]);
        assert_eq!(d.iter().filter(|d| d.mouse).map(|d| d.buttons).collect::<Vec<_>>(), [16]);
        assert!(d.iter().any(|d| d.name == "Built-in keyboard" && !d.mouse));
        assert_eq!(ids(r"\\?\HID#{00001812-0000-1000-8000-00805f9b34fb}_Dev_VID&021532_PID&009c_REV&0001#9#").0, "1532:009c");
    }
    #[test]
    fn a_dualsense_is_known_by_cable_and_by_bluetooth() {
        assert!(is_sense(r"\\?\HID#VID_054C&PID_0CE6&MI_03#8&1&0&0000#{x}"));
        assert!(is_sense(r"\\?\HID#{00001124-0000-1000-8000-00805f9b34fb}_VID&0002054c_PID&0df2#9&2&0&0000#{x}"));
        // A DualShock 4 has other reports.
        assert!(!is_sense(r"\\?\HID#VID_054C&PID_09CC&MI_03#8&1&0&0000#{x}"));
    }
    #[test]
    fn sizes_come_from_the_models_name() {
        for (name, size) in [
            ("Razer Huntsman Mini", Some(S60)), ("Razer BlackWidow V3 Mini Hyperspeed", Some(S65)), ("Razer Huntsman V2 Tenkeyless", Some(TKL)),
            ("Razer BlackWidow V4", Some(FULL)), ("Razer BlackWidow V4 75%", Some(S75)), ("SteelSeries Apex Pro TKL", Some(TKL)),
            ("SteelSeries Apex Pro Mini", Some(S60)), ("Corsair K70 RGB PRO", Some(FULL)), ("CORSAIR K65 PLUS", Some(S75)),
            ("HyperX Alloy Origins 60", Some(S60)), ("HyperX Alloy Origins 65", Some(S65)), ("Wooting 60HE", Some(S60)),
            ("USB Keyboard", None), ("Gaming Keyboard", None),
        ] {
            assert_eq!(size_of(name), size, "{name}");
        }
    }
    #[test]
    fn every_row_of_a_keyboard_ends_at_the_same_edge() {
        for (size, units) in [18.25, 18.25, 16., 16., 15.].into_iter().enumerate() {
            for (n, r) in rows(size).iter().enumerate() {
                let w: f32 = keys(r).map(|k| k.1).sum();
                // On the wide ones nothing stands beside Enter, nor to the right of the up arrow.
                let end = match n {
                    3 if size <= TKL => 15.,
                    4 if size <= TKL => units - 1.,
                    _ => units,
                };
                assert_eq!(w, end, "{} row {n}", SIZES[size]);
            }
        }
        assert!(has(S60, "W") && !has(S60, "UP") && !has(S60, "F1") && !has(S60, "NUM8"));
        assert!(has(S65, "UP") && !has(S65, "F1") && has(S75, "F1") && !has(TKL, "NUM8") && has(FULL, "NUM8"));
    }
}
