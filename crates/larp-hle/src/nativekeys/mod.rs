//! Keys and mouse as sources of the title's own input mapper (`LARP_CONTROLS=native`; build
//! 1.0.2.1 only).
//!
//! The title reads the keyboard as it reads any device and maps sources to named actions; this
//! build ships without a key mapped to any. With this mode on:
//!
//! - keys come from the window's messages into a set ([`keyset`]), which the title's own keyboard
//!   reading is made of when it asks: nothing polls them, nothing queues them;
//! - the mapper listens to the keyboard, and mouse buttons and wheel are told to it as sources of
//!   the same device ([`device`]);
//! - as the title makes an action's mappings, those of the key file ([`file`], [`plan`]) are put
//!   beside its own ([`title`]). Which of several actions on a key counts is then the title's
//!   choice, as it is for a pad button;
//! - no key presses the pad. The pad stays at rest but for what only its right stick can do
//!   (`gameinput::mouse::native_pad`);
//! - prompts show the keys or the pad's buttons by what was used last
//!   (`larp_game::prompts::live`).

mod addr;
pub(crate) mod codes;
mod device;
pub(crate) mod file;
pub(crate) mod keyset;
mod plan;
mod title;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use file::KeyFile;
use keyset::{Bits, Keys};

use crate::modules::gameinput::Motion;

/// The build whose places [`addr`] names, by the start of its hash.
const BUILD: &str = "b99f876b74d4a77f";

const OFF: u8 = 0;
/// The image is the known one; the hooks are still to come.
const CHECKED: u8 = 1;
const ON: u8 = 2;
static STATE: AtomicU8 = AtomicU8::new(OFF);

static KEYS: Mutex<Keys> = Mutex::new(Keys::new());
/// The mouse's buttons, left, right, middle and two more, from 0 on.
static BUTTONS: Mutex<Keys> = Mutex::new(Keys::new());
static WHEEL: Mutex<device::Wheel> = Mutex::new(device::Wheel::new());
/// The virtual key each key's press came with, by its code: Windows knows it by that. 0 for one it
/// cannot be asked for.
static PRESSED_AS: [AtomicU8; 256] = [const { AtomicU8::new(0) }; 256];
static MOTION: Motion = Motion::new();
/// The map's clicks as keys and buttons, as of the title's last read.
static MAP: Mutex<(Bits, Bits)> = Mutex::new((Bits::new(), Bits::new()));

static FILE: LazyLock<Mutex<Arc<KeyFile>>> = LazyLock::new(|| Mutex::new(Arc::new(file::defaults())));

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn file() -> Arc<KeyFile> {
    lock(&FILE).clone()
}

/// Whether the mode is asked for and this is the build it knows; its hooks may still be to come.
pub fn chosen() -> bool {
    STATE.load(Ordering::Acquire) != OFF
}

/// Whether the mode is on.
pub fn on() -> bool {
    STATE.load(Ordering::Acquire) == ON
}

/// Whether `LARP_CONTROLS` asks for this mode.
fn asked(value: &str) -> bool {
    value.trim().eq_ignore_ascii_case("native")
}

/// Looks at every place this mode changes or calls, and changes none. With another build, or one
/// byte that is not as expected, the mode stays off and `LARP_CONTROLS=native` is `auto`.
///
/// # Safety
/// `base` is the mapped title image with the hash `blake3_hex`, and no title thread runs yet.
pub unsafe fn check(blake3_hex: &str, base: usize) {
    if !std::env::var("LARP_CONTROLS").is_ok_and(|v| asked(&v)) {
        return;
    }
    let why = if !blake3_hex.to_ascii_lowercase().starts_with(BUILD) {
        "not build 1.0.2.1".to_owned()
    } else if crate::modules::gameinput::mnk::enabled() {
        "LARP_MNK=1 has the keyboard and the mouse".to_owned()
    } else {
        // SAFETY: the caller's, of the known build.
        match unsafe { title::check(base) } {
            Some(at) => format!("the title's code at {at:#x} is not as expected"),
            None => {
                STATE.store(CHECKED, Ordering::Release);
                return;
            }
        }
    };
    tracing::warn!("native keys: off ({why}): LARP_CONTROLS=native is auto");
}

/// Reads the key file and places the hooks, after [`check`] and the mouse's own hooks.
///
/// # Safety
/// As [`check`].
pub unsafe fn install(base: usize) {
    if STATE.load(Ordering::Acquire) != CHECKED {
        return;
    }
    load(true);
    // SAFETY: the caller's; `check` found the known build.
    let known = unsafe { title::action_names(base) };
    let unknown = file().unknown(&known);
    if !unknown.is_empty() {
        tracing::warn!("native keys: the title has no action called {}", unknown.join(", "));
    }
    // SAFETY: the caller's.
    match unsafe { title::install(base) } {
        Ok(()) => {
            STATE.store(ON, Ordering::Release);
            tracing::info!("native keys: on; keys from {}", path().display());
        }
        Err(why) => {
            STATE.store(OFF, Ordering::Release);
            // The icon movie is placed already: the pad's pictures, as nothing says what is used.
            larp_game::prompts::live::always(false);
            tracing::warn!("native keys: off ({why}): LARP_CONTROLS=native is auto");
        }
    }
}

fn path() -> PathBuf {
    crate::modules::gameinput::mouse::default_controls_save_path().with_file_name("keys.ini")
}

/// Reads the key file, the defaults under it; writes one that shows them when there is none and `make` says so.
fn load(make: bool) {
    let path = path();
    let mut keys = file::defaults();
    match std::fs::read(&path) {
        Ok(bytes) => {
            for line in keys.read(&crate::modules::gameinput::mouse::decode_controls(&bytes)) {
                tracing::warn!("native keys: {}, {line}: left out", path.display());
            }
        }
        Err(e) if make && e.kind() == std::io::ErrorKind::NotFound => {
            if let Err(e) = std::fs::write(&path, file::new_file()) {
                tracing::warn!("native keys: {} not written: {e}", path.display());
            }
        }
        // Being saved, most likely: the keys stay as they are.
        Err(e) => {
            tracing::warn!("native keys: {} not read: {e}", path.display());
            return;
        }
    }
    *lock(&FILE) = Arc::new(keys);
}

/// Now and then, from the poll: the key file read again when it was saved, and what has come of
/// the last rebuild said in the log.
pub(crate) fn tick() {
    struct Seen {
        next: Option<Instant>,
        saved: Option<SystemTime>,
        bound: (usize, usize),
    }
    static SEEN: Mutex<Seen> = Mutex::new(Seen { next: None, saved: None, bound: (0, 0) });
    if !on() {
        return;
    }
    #[cfg(windows)]
    let_go_lost();
    let mut seen = lock(&SEEN);
    let now = Instant::now();
    if seen.next.is_some_and(|next| now < next) {
        return;
    }
    let first = seen.next.is_none();
    seen.next = Some(now + Duration::from_secs(1));
    let saved = std::fs::metadata(path()).and_then(|m| m.modified()).ok();
    if saved.is_some() && std::mem::replace(&mut seen.saved, saved) != saved && !first {
        load(false);
        title::REBIND.store(true, Ordering::Release);
        tracing::info!("native keys: the key file read again");
    }
    let bound = title::bound();
    if std::mem::replace(&mut seen.bound, bound) != bound {
        tracing::info!("native keys: {} actions of the title have keys, {} mappings", bound.0, bound.1);
    }
}

/// The virtual key to ask Windows for of a key pressed with `virtual_key`: messages do not tell the
/// left Shift, Ctrl and Alt from the right, a key's place does. 0 for none: what an input method
/// or a program's text comes as is no key that is ever down.
fn asked_as(code: u8, scan: u8, virtual_key: u8) -> u8 {
    match virtual_key {
        0x10..=0x12 if scan != 0 => code,
        0xE5 | 0xE7 => 0,
        other => other,
    }
}

/// The virtual key of a mouse button. Windows answers for the button of the mouse, and its
/// messages name the one it stands for (`swapped`, left-handed).
fn button_key(button: u8, swapped: bool) -> u8 {
    match button {
        0 | 1 => if (button == 0) != swapped { 1 } else { 2 },
        2..=4 => button + 2,
        _ => 0,
    }
}

/// A few times a second: lets go of keys and buttons whose release never came to the window
/// ([`Keys::let_go_lost`]). The player would run on or shoot until the next press and release.
#[cfg(windows)]
fn let_go_lost() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON};
    const EVERY: Duration = Duration::from_millis(250);
    static NEXT: Mutex<Option<Instant>> = Mutex::new(None);
    static SAID: AtomicU8 = AtomicU8::new(0);
    let now = Instant::now();
    {
        let mut next = lock(&NEXT);
        if next.is_some_and(|next| now < next) {
            return;
        }
        *next = Some(now + EVERY);
    }
    let of_key = |code| PRESSED_AS[usize::from(if code == codes::MENU_ESCAPE { codes::ESCAPE } else { code })].load(Ordering::Relaxed);
    // SAFETY: a plain query.
    let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0;
    let of_button = |button| button_key(button, swapped);
    let sets: [(&str, &Mutex<Keys>, &dyn Fn(u8) -> u8); 2] = [("key", &KEYS, &of_key), ("mouse button", &BUTTONS, &of_button)];
    for (what, set, virtual_key) in sets {
        let down = lock(set).down();
        let mut up = Bits::new();
        for code in down.iter() {
            let key = virtual_key(code);
            // SAFETY: a plain query.
            up.set(code, key != 0 && unsafe { GetAsyncKeyState(i32::from(key)) } >= 0);
        }
        let lost = lock(set).let_go_lost(up);
        for code in lost.iter() {
            if SAID.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| (n < 10).then_some(n + 1)).is_ok() {
                tracing::info!("native keys: {what} {code:#x} let go: its release did not come to the window");
            }
        }
    }
}

/// The keys the layer keeps: F6 to F10.
fn ours(code: u8) -> bool {
    (0x75..=0x79).contains(&code)
}

/// A key message, taken before anything else looks at it. Nothing of it is used up.
#[cfg(windows)]
pub(crate) fn feed(message: u32, wparam: usize, lparam: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging as wm;
    if !on() {
        return;
    }
    match message {
        wm::WM_KEYDOWN | wm::WM_SYSKEYDOWN | wm::WM_KEYUP | wm::WM_SYSKEYUP => {
            let down = matches!(message, wm::WM_KEYDOWN | wm::WM_SYSKEYDOWN);
            // Bit 30 of a press: the key was down before, so this is the keyboard's repeat.
            if down && lparam & (1 << 30) != 0 {
                return;
            }
            // With Alt held these are the window's (the next one, full screen, close).
            if message == wm::WM_SYSKEYDOWN && lparam & (1 << 29) != 0 && matches!(wparam, 0x09 | 0x0D | 0x73) {
                return;
            }
            let scan = (lparam >> 16) as u8;
            let Some(code) = codes::code(scan, lparam & (1 << 24) != 0, wparam as u8) else {
                return;
            };
            if down {
                PRESSED_AS[usize::from(code)].store(asked_as(code, scan, wparam as u8), Ordering::Relaxed);
            }
            let menu = down && code == codes::ESCAPE && crate::mousehook::is_menu_or_paused();
            key(code, down, menu);
        }
        wm::WM_KILLFOCUS => focus_lost(),
        wm::WM_ACTIVATE if wparam & 0xFFFF == 0 => focus_lost(),
        wm::WM_ACTIVATEAPP if wparam == 0 => focus_lost(),
        // Another layout: the prompts name the keys anew.
        wm::WM_INPUTLANGCHANGE => title::REBIND.store(true, Ordering::Release),
        _ => {}
    }
}

/// A key down or up. Escape pressed in a menu of the title's is a key of its own, up with it.
fn change(keys: &mut Keys, code: u8, down: bool, menu: bool) {
    if code != codes::ESCAPE {
        keys.change(code, down);
    } else if down {
        keys.change(if menu { codes::MENU_ESCAPE } else { code }, true);
    } else {
        keys.change(code, false);
        keys.change(codes::MENU_ESCAPE, false);
    }
}

fn key(code: u8, down: bool, menu: bool) {
    change(&mut lock(&KEYS), code, down, menu);
    if down {
        larp_game::prompts::live::use_keys(true);
    }
}

fn focus_lost() {
    lock(&KEYS).clear();
    mouse_let_go();
}

/// The mouse is no longer the title's: its buttons are up, its wheel at rest.
pub(crate) fn mouse_let_go() {
    lock(&BUTTONS).clear();
    lock(&WHEEL).drop_waiting();
    MOTION.take();
}

/// A button of the captured mouse, from 0 for the left one.
pub(crate) fn mouse_button(button: u8, down: bool) {
    if on() {
        lock(&BUTTONS).change(button, down);
        if down {
            larp_game::prompts::live::use_keys(true);
        }
    }
}

/// The captured mouse's wheel turned: 120 a notch, up positive.
pub(crate) fn mouse_wheel(by: i32) {
    if on() {
        lock(&WHEEL).turn(by, Instant::now());
        larp_game::prompts::live::use_keys(true);
    }
}

/// The captured mouse moved.
pub(crate) fn mouse_motion(dx: i32, dy: i32) {
    if on() && (dx, dy) != (0, 0) {
        MOTION.add(dx, dy);
        larp_game::prompts::live::use_keys(true);
    }
}

/// Whether a pad's value changed enough to make it the device in use. A stick at rest off its
/// centre does not change, and so does not.
pub(crate) fn counts_as_use(old: f32, new: f32) -> bool {
    (new - old).abs() > 0.1 * old.abs().max(new.abs()).max(1.0)
}

/// A pad of the host's is used ([`counts_as_use`]).
pub(crate) fn pad_used() {
    larp_game::prompts::live::use_keys(false);
}

/// Our menu or a wait for shaders has the input, or gives it back.
pub(crate) fn block(blocked: bool) {
    lock(&KEYS).block(blocked);
    lock(&BUTTONS).block(blocked);
    if blocked {
        lock(&WHEEL).drop_waiting();
        MOTION.take();
    }
}

/// The clicks on the title's map as the keys that do there what they do.
fn map_presses(map: crate::mapmouse::MapPad, file: &KeyFile) -> (Bits, Bits) {
    let presses = [
        (map.a, "INPUT_MAP_MENU_ACCEPT", 0x3006),
        (map.b, "INPUT_MAP_MENU_CANCEL", 0x3005),
        (map.x, "INPUT_MAP_MENU_OPTION", 0x3007),
        (map.left_shoulder, "", 0x3008),
        (map.right_shoulder, "", 0x300B),
        (map.left_trigger, "", 0x3009),
        (map.right_trigger, "", 0x300C),
    ];
    let (mut keys, mut buttons) = (Bits::new(), Bits::new());
    for (_, action, pad) in presses.into_iter().filter(|p| p.0) {
        match file.first(action, pad) {
            Some(source @ 0..=0xFF) => keys.set(source as u8, true),
            Some(source @ 0x1000..=0x1004) => buttons.set((source - 0x1000) as u8, true),
            _ => {}
        }
    }
    (keys, buttons)
}

/// The keys of the title's reading of its keyboard: `(scan code, virtual key)`. Asked once a frame,
/// on its input thread.
pub(crate) fn reading() -> Vec<(u32, u8)> {
    static BEFORE: Mutex<Bits> = Mutex::new(Bits::new());
    static SAID: AtomicBool = AtomicBool::new(false);
    let clicks = if lock(&KEYS).blocked() { Default::default() } else { crate::mapmouse::pad() };
    let map = map_presses(clicks, &file());
    *lock(&MAP) = map;
    let down = lock(&KEYS).read();
    for code in down.without(std::mem::replace(&mut *lock(&BEFORE), down)).iter() {
        title::used(u32::from(code));
    }
    if !down.is_empty() && !SAID.swap(true, Ordering::Relaxed) {
        tracing::info!("native keys: the title has its first key");
    }
    down.or(map.0).iter().filter(|&code| !ours(code)).map(codes::reading).collect()
}

/// The mouse since the title's last update of its keyboard.
fn moved() -> device::Moved {
    static BEFORE: Mutex<Bits> = Mutex::new(Bits::new());
    let buttons = lock(&BUTTONS).read();
    for button in buttons.without(std::mem::replace(&mut *lock(&BEFORE), buttons)).iter() {
        title::used(0x1000 + u32::from(button));
    }
    let notches = lock(&WHEEL).notch(Instant::now());
    if notches != 0 {
        title::used(if notches > 0 { 0x1008 } else { 0x1009 });
    }
    device::Moved { buttons: buttons.or(lock(&MAP).1), notches, by: MOTION.take() }
}

/// The keys for our own menu, which knows them by their virtual keys.
pub(crate) fn menu_keys() -> Vec<u8> {
    let as_menu = |code| match code {
        codes::MENU_ESCAPE => codes::ESCAPE,
        0xFD => 0x0D,
        other => other,
    };
    lock(&KEYS).read_menu().iter().map(as_menu).collect()
}

fn held(source: u32) -> bool {
    match source {
        0..=0xFF => lock(&KEYS).held().has(source as u8),
        0x1000..=0x1004 => lock(&BUTTONS).held().has((source - 0x1000) as u8),
        _ => false,
    }
}

/// Whether a key that gives the mouse to the pad's right stick is held.
pub(crate) fn stick_held() -> bool {
    file().stick.iter().any(|&source| held(source))
}

/// Where the look keys held push the view, right and up positive. While the player flies
/// (`pilot`), those that fly do only that.
pub(crate) fn look(pilot: impl FnOnce() -> bool) -> (f32, f32) {
    let file = file();
    let mut down: Vec<_> = file.look().filter(|(_, key)| held(key.source)).collect();
    if down.iter().any(|(_, key)| file.flies(key.source)) && pilot() {
        down.retain(|(_, key)| !file.flies(key.source));
    }
    pushed(&down)
}

/// The keys of one side count once; both sides at once are none.
fn pushed(down: &[(file::Axis, file::Key)]) -> (f32, f32) {
    let side = |axis, negative| f32::from(u8::from(down.iter().any(|(a, key)| *a == axis && key.negative == negative)));
    let axis = |axis| side(axis, false) - side(axis, true);
    // (The title's sticks count down as positive.)
    (axis(file::Axis::Across), 0.0 - axis(file::Axis::Up))
}

/// Whether the player aims on foot.
pub(crate) fn aim_held() -> bool {
    file().first("INPUT_AIM", 0x3009).is_some_and(held)
}

/// How long the stand-in pad's button is down for the title to pair it, and how often at most.
const PAIR_PRESS: Duration = Duration::from_millis(150);
const PAIR_AGAIN: Duration = Duration::from_secs(2);
/// How often in all: the title may never pair the stand-in, and in play the button acts.
const PAIR_TRIES: u32 = 3;

/// What the stand-in pad does about being paired.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pairing {
    /// It is: it may do what it is asked.
    Paired,
    /// Not yet: one button of no use to anyone is down now.
    Press,
    Rest,
}

/// The title takes a pad for the player's once a button of it is down, and an event of one that
/// is not brings up its screen about a pad that is gone. So a stand-in in use (`wanted`) presses
/// its right stick for a moment and does nothing else until it is paired: [`PAIR_TRIES`] times,
/// and again as often once a pad was paired and is not any more.
#[derive(Debug, Default)]
struct Presses {
    last: Option<Instant>,
    tries: u32,
    /// The last try is over, without a pad paired.
    given_up: bool,
    paired: bool,
}

/// What a poll brought of the pairing, for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum News {
    Pressed(u32),
    /// After so many presses.
    Paired(u32),
    GivenUp,
}

impl Presses {
    fn next(&mut self, paired: bool, wanted: bool, now: Instant) -> Pairing {
        if paired {
            *self = Presses { paired: true, ..Presses::default() };
            return Pairing::Paired;
        }
        self.paired = false;
        let since = self.last.map(|at| now.duration_since(at));
        if since.is_some_and(|since| since < PAIR_PRESS) {
            return Pairing::Press;
        }
        if since.is_some_and(|since| since < PAIR_AGAIN) {
            return Pairing::Rest;
        }
        if self.tries == PAIR_TRIES {
            self.given_up = true;
        } else if wanted {
            self.last = Some(now);
            self.tries += 1;
            return Pairing::Press;
        }
        Pairing::Rest
    }

    /// [`Presses::next`], and what is new since the poll before.
    fn step(&mut self, paired: bool, wanted: bool, now: Instant) -> (Pairing, Option<News>) {
        let (tries, given_up, was_paired) = (self.tries, self.given_up, self.paired);
        let pairing = self.next(paired, wanted, now);
        let news = if self.paired && !was_paired {
            Some(News::Paired(tries))
        } else if self.tries > tries {
            Some(News::Pressed(self.tries))
        } else {
            (self.given_up && !given_up).then_some(News::GivenUp)
        };
        (pairing, news)
    }
}

/// [`Pairing`] of the pad in the title's first place, at a poll in which a key is down or the pad
/// is asked for something.
pub(crate) fn pad_pairing(wanted: bool) -> Pairing {
    static PRESSES: Mutex<Presses> = Mutex::new(Presses { last: None, tries: 0, given_up: false, paired: false });
    let wanted = wanted || !lock(&KEYS).held().is_empty();
    let (pairing, news) = lock(&PRESSES).step(title::pad_paired(), wanted, Instant::now());
    match news {
        Some(News::Pressed(tries)) => {
            tracing::info!("native keys: the title has no pad paired: the stand-in's right stick is pressed for it, try {tries}");
        }
        Some(News::Paired(tries)) => tracing::info!("native keys: the title has the player's pad paired, after {tries} presses of the stand-in's"),
        Some(News::GivenUp) => {
            tracing::warn!("native keys: no pad paired after {PAIR_TRIES} presses: no more of them, the mouse moves no stick");
        }
        None => {}
    }
    pairing
}

/// The keys an icon of the title's shows when it is not known whose it is.
pub fn keys_of_icon(number: u32) -> Vec<String> {
    title::keys_of_icon(number)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_is_asked_for_the_key_and_the_button_it_knows() {
        assert_eq!(asked_as(b'Q', 0x10, b'A'), b'A', "AZERTY");
        assert_eq!(asked_as(0x67, 0x47, 0x24), 0x24, "the number pad, num lock off");
        assert_eq!([asked_as(0xA1, 0x36, 0x10), asked_as(0xA5, 0x38, 0x12)], [0xA1, 0xA5]);
        assert_eq!(asked_as(0xA0, 0, 0x10), 0x10, "no place: either side");
        assert_eq!([asked_as(b'W', 0x11, 0xE5), asked_as(0xE7, 0, 0xE7)], [0, 0]);
        assert_eq!([0, 1, 2, 3, 4].map(|b| button_key(b, false)), [1, 2, 4, 5, 6]);
        assert_eq!([0, 1, 2, 3, 4].map(|b| button_key(b, true)), [2, 1, 4, 5, 6]);
    }

    /// Each report moves right and down alike: an update of the title's that takes one axis of it is seen.
    #[test]
    fn the_title_takes_both_axes_of_a_report() {
        const REPORTS: i32 = 200_000;
        let (mut by, mut torn) = ((0, 0), None);
        let mut update = |(x, y): (i32, i32)| {
            by = (by.0 + x, by.1 + y);
            if x != -y {
                torn.get_or_insert((x, y));
            }
        };
        std::thread::scope(|s| {
            let mouse = s.spawn(|| (0..REPORTS).for_each(|_| MOTION.add(3, -3)));
            while !mouse.is_finished() {
                update(moved().by);
            }
        });
        update(moved().by);
        assert_eq!((torn, by), (None, (REPORTS * 3, -REPORTS * 3)));
    }

    #[test]
    fn a_pad_counts_by_its_change_not_by_where_it_rests() {
        assert!(!counts_as_use(0.3, 0.3), "a stick off its centre");
        assert!(!counts_as_use(0.3, 0.38), "its noise");
        assert!(counts_as_use(0.0, 0.2));
        assert!(counts_as_use(0.0, 1.0) && counts_as_use(1.0, 0.0));
        assert!(!counts_as_use(0.92, 1.0));
    }

    #[test]
    fn escape_goes_back_in_menus_and_pauses_in_play() {
        let shown = |keys: &mut Keys| keys.read().iter().collect::<Vec<_>>();
        let mut keys = Keys::new();
        change(&mut keys, 0x1B, true, false);
        assert_eq!(shown(&mut keys), [0x1B]);
        // The menu is open by the time it is let go.
        change(&mut keys, 0x1B, false, true);
        assert!(shown(&mut keys).is_empty());
        change(&mut keys, 0x1B, true, true);
        assert_eq!(shown(&mut keys), [codes::MENU_ESCAPE]);
        change(&mut keys, 0x1B, false, false);
        assert!(shown(&mut keys).is_empty());
    }

    #[test]
    fn clicks_on_the_map_press_the_keys_bound_there() {
        let mut keys = file::defaults();
        let map = crate::mapmouse::MapPad { a: true, right_trigger: true, ..Default::default() };
        let (down, buttons) = map_presses(map, &keys);
        assert_eq!(down.iter().collect::<Vec<_>>(), [0x0D]);
        assert_eq!(buttons.iter().collect::<Vec<_>>(), [0]);
        keys.read("INPUT_MAP_MENU_ACCEPT = G");
        assert_eq!(map_presses(map, &keys).0.iter().collect::<Vec<_>>(), [b'G']);
        assert_eq!(map_presses(Default::default(), &keys), (Bits::new(), Bits::new()));
    }

    #[test]
    fn the_stand_in_pad_is_pressed_for_a_moment_until_it_is_paired() {
        let (start, mut pad) = (Instant::now(), Presses::default());
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(pad.next(false, false, at(0)), Pairing::Rest);
        assert_eq!(pad.next(false, true, at(10)), Pairing::Press);
        assert_eq!(pad.next(false, false, at(100)), Pairing::Press);
        assert_eq!(pad.next(false, true, at(200)), Pairing::Rest);
        assert_eq!(pad.next(false, true, at(2010)), Pairing::Press);
        assert_eq!(pad.next(true, true, at(2020)), Pairing::Paired);
    }

    #[test]
    fn after_three_presses_without_a_pad_paired_there_are_no_more() {
        let start = Instant::now();
        // The presses begun by a key held for a minute, polled every 10 ms.
        let begun = |pad: &mut Presses, from: u64| {
            let mut before = Pairing::Rest;
            let mut begun = 0;
            for poll in 0..6_000 {
                let now = pad.next(false, true, start + Duration::from_millis(from + poll * 10));
                begun += u32::from(now == Pairing::Press && before != Pairing::Press);
                before = now;
            }
            begun
        };
        let mut pad = Presses::default();
        assert_eq!(begun(&mut pad, 0), PAIR_TRIES);
        assert!(pad.given_up);
        assert_eq!(begun(&mut pad, 60_000), 0);
        // A pad paired after all, and lost: as at the start.
        assert_eq!(pad.next(true, false, start + Duration::from_secs(130)), Pairing::Paired);
        assert_eq!(begun(&mut pad, 140_000), PAIR_TRIES);
    }

    #[test]
    fn the_log_hears_once_of_a_pad_paired_and_once_of_none_after_the_last_press() {
        let start = Instant::now();
        // The news of a minute of polls 10 ms apart; paired from `paired` ms on.
        let news = |pad: &mut Presses, from: u64, paired: u64| {
            let poll = |ms| pad.step(ms >= paired, ms < from + 5_000, start + Duration::from_millis(ms)).1;
            (0..6_000).map(|n| from + n * 10).filter_map(poll).collect::<Vec<_>>()
        };
        let mut pad = Presses::default();
        assert_eq!(news(&mut pad, 0, 2_500), [News::Pressed(1), News::Pressed(2), News::Paired(2)]);
        // Lost, and nothing asked of it after the third press.
        let none = [News::Pressed(1), News::Pressed(2), News::Pressed(3), News::GivenUp];
        assert_eq!(news(&mut pad, 60_000, u64::MAX), none);
        // Paired after all, by a pad of the player's.
        assert_eq!(news(&mut pad, 200_000, 0), [News::Paired(3)]);
        assert_eq!(news(&mut Presses::default(), 0, 0), [News::Paired(0)], "a pad from the start");
    }

    #[test]
    fn look_keys_push_the_way_they_say() {
        let keys = file::defaults();
        let down = |codes: &[u8]| {
            let down: Vec<_> = keys.look().filter(|(_, k)| codes.iter().any(|&c| k.source == u32::from(c))).collect();
            pushed(&down)
        };
        assert_eq!([down(b"J"), down(b"L"), down(b"I"), down(b"K")], [(-1.0, 0.0), (1.0, 0.0), (0.0, 1.0), (0.0, -1.0)]);
        assert_eq!([down(b"JL"), down(b"LI"), down(b"")], [(0.0, 0.0), (1.0, 1.0), (0.0, 0.0)]);
    }

    #[test]
    fn the_mode_goes_by_its_name() {
        assert!(asked("native") && asked(" Native"));
        assert!(!asked("mnk") && !asked("") && !on());
    }
}
