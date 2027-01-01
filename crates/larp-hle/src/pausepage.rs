//! The layer's settings as a page of the title's own Settings screen: what
//! the row of [`crate::pauserow`] opens.
//!
//! After PengVIn (`NOTICE`), adapted to this layer's settings (`crate::settings`, the ones `F10` shows):
//!
//! - **Opening it.** Our row's flow event is turned into the title's own
//!   Settings event with [`enter`] called first: the title opens its Settings
//!   screen, and while the page is ours the hooks below fill it.
//! - **Tabs and rows.** The title's functions that list the tabs and fill
//!   one are detoured. Ours are the settings menu's tabs
//!   (`crate::settings::native_names`), and a tab's rows are items of ours
//!   laid out as the title's own setting items are, in vtables of ours that
//!   hold the title's functions for all but what an item of ours answers
//!   itself: a switch for a row that is off or on, a stepper over the
//!   values of any other.
//! - **Texts.** Tab names, section titles, row titles and descriptions are
//!   hashes the title looks up: each text of ours has a hash of its own
//!   ([`word`]) that the detoured lookup answers while the page is ours. A
//!   stepper shows its position as a number: `fwuiText::ApplyText`
//!   (detoured by `pauserow`) is given the value's name instead
//!   ([`text_for`]), found by the row the number's widget is in, and the
//!   "/ total" beside it is hidden.
//! - **Changes.** A row changed gives its value to the settings as a press
//!   in the `F10` menu does (written to `settings.ini` at once). What the
//!   title's own settings take of it they are given once the page is left
//!   ([`shown`]): given while its Settings screen is up, the title asks on
//!   the way out whether to save them. A row that has nothing to do as
//!   another stands is greyed and says why, where the `F10` menu leaves it
//!   out: a tab made of other rows is filled again, which puts the focus
//!   back on its first row. The title's restore of the row in focus puts
//!   ours back to its default; its restores of a whole tab or of everything
//!   do nothing while the page is ours.
//! - **Leaving.** The Settings screen's exit (its vtable slot 12) makes the
//!   page the title's again.
//!
//! Build 1.0.2.1 only, as `pauserow`: every function is compared with the
//! image first. `LARP_PAUSE_PAGE=0` keeps the row opening the `F10` menu, which is how it is on the Vulkan layer.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock};

use crate::pauserow::{NODE_CHILD_COUNT, NODE_CHILDREN, NODE_PARENT, SET_VISIBLE, VT_TEXT, hook_slot, peek, peek_bytes, read32, read64};
use crate::settings::{NativeRow, NativeTab, Tone};

// ---- The title's Settings screen (build 1.0.2.1) ----

/// The Settings screen's vtable: its exit (slot 12) and its update (slot 19).
const VT_SETTINGS: usize = 0x061b_31e0;
const SLOT_EXIT: usize = 12;
const SETTINGS_EXIT: usize = 0x0235_0ec0;
const SLOT_UPDATE: usize = 19;
const SETTINGS_UPDATE: usize = 0x0235_0ff0;
/// The screen's model in it, and in the model: the tabs, the tab picked and what it is bound to, the row in focus.
const SCREEN_MODEL: usize = 0x80;
const MODEL_TABS: usize = 0xed8;
const MODEL_TAB_BINDING: usize = 0xe00;
const MODEL_TAB_PICKED: usize = 0x1b6c;
const MODEL_ROW_IN_FOCUS: usize = 0x1b70;
/// In a tab's items: how many are shown, and the tab they are of.
const ITEMS_SHOWN: usize = 0x228;
const ITEMS_TAB: usize = 0x22c;
/// A node's size as laid out: width, height.
const NODE_SIZE: usize = 0x118;

/// The text lookup: `(context, hash, flag) -> text`.
const TEXT_GET: (usize, &[u8]) = (0x0375_d280, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x40]);
/// `(model)`: lists the tabs.
const POPULATE_TABS: (usize, &[u8]) = (0x023a_5590, &[0x56, 0x57, 0x48, 0x83, 0xec, 0x58]);
/// `(items, tab id*)`: frees the rows shown and fills the tab's.
const POPULATE_TAB: (usize, &[u8]) = (0x0239_d470, &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54]);
/// The restores, each `(model)`: of the row in focus (two ways in), and of a tab or of everything (four).
const RESTORE_FOCUSED: (usize, &[u8]) = (0x023a_70b0, &[0x56, 0x57, 0x48, 0x83, 0xec, 0x58]);
const RESTORE_SINGLE: (usize, &[u8]) = (0x0239_ab60, &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53]);
const RESTORE_ALL_ASKED: (usize, &[u8]) = (0x023a_d1c0, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x30]);
const RESTORE_TAB_ASKED: (usize, &[u8]) = (0x023a_ccd0, &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28]);
const RESTORE_ALL_CONFIRMED: (usize, &[u8]) = (0x023a_6f10, &[0x56, 0x48, 0x83, 0xec, 0x50, 0x48, 0x89, 0xce]);
const RESTORE_ALL: (usize, &[u8]) = (0x0239_9be0, &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53]);

/// `(model)`: fills the tab picked again, and reads the focused row's title and description again.
const SELECT_TAB: usize = 0x0239_d1b0;
const REFRESH_INFO: usize = 0x0239_b480;
/// Listing tabs: `(tabs)`, `() -> manager`, `(picked*, -1, manager, binding, property*)`,
/// `(model, id*, title, title, layout)`.
const CLEAR_TABS: usize = 0x0599_9fc0;
const TAB_MANAGER: usize = 0x0078_7a40;
const RESET_TAB_PICKED: usize = 0x0038_ab60;
const ADD_TAB: usize = 0x023a_5790;
/// Filling a tab: `(items, key*) -> section`, `(section, capacity)`, `(items, shown*) -> rows`, `(items, rows)`,
/// `(count*, shown, 0)`.
const SECTION: usize = 0x0239_e120;
const GROW_SECTION: usize = 0x022b_e480;
const FINISH_SECTIONS: usize = 0x0239_e0a0;
const SET_ROWS: usize = 0x0230_f020;
const NOTIFY_SHOWN: usize = 0x05a0_eca0;
/// `(cached*, value, widget path, property)`: gives a widget a property where it is not the cached one.
const PUSH_BOOL: usize = 0x0239_eee0;
const PUSH_INT: usize = 0x023a_38e0;
/// What an item's vtables hold of the title's own: a setting item's slots 1 and 3 to 6, the structure of a
/// switch and of a stepper (slot 2), and the two bases every item has.
const ITEM_QUERY: usize = 0x023a_34a0;
const ITEM_IS_TYPE: usize = 0x023a_34d0;
const ITEM_TYPE: usize = 0x023a_3510;
const ITEM_SLOT_5: usize = 0x023a_3530;
const ITEM_SLOT_6: usize = 0x022f_bba0;
const STRUCTURE_BOOL: usize = 0x0238_1810;
const STRUCTURE_INT: usize = 0x0238_1c20;
const BASE_08: [usize; 4] = [0x0239_eca0, 0x0042_6320, 0x0001_cef0, 0x0239_ecb0];
const BASE_10: [usize; 7] = [0x0239_eb80, 0x0222_1120, 0x0239_eb90, 0x0222_1120, 0x0000_4810, 0x0000_4380, 0x0000_4810];

/// The first bytes of every function above that is called or put in a vtable, in build 1.0.2.1.
const FUNCTIONS: [(usize, [u8; 8]); 28] = [
    (SELECT_TAB, [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54]),
    (REFRESH_INFO, [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54]),
    (CLEAR_TABS, [0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec]),
    (TAB_MANAGER, [0x48, 0x8b, 0x05, 0x61, 0xd3, 0x69, 0x09, 0xc3]),
    (RESET_TAB_PICKED, [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x30, 0x48]),
    (ADD_TAB, [0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57]),
    (SECTION, [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48]),
    (GROW_SECTION, [0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec]),
    (FINISH_SECTIONS, [0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec]),
    (SET_ROWS, [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x30, 0x89]),
    (NOTIFY_SHOWN, [0xe9, 0x0b, 0x00, 0x00, 0x00, 0xcc, 0xcc, 0xcc]),
    (PUSH_BOOL, [0x48, 0x83, 0xec, 0x38, 0x4c, 0x89, 0xc0, 0x4c]),
    (PUSH_INT, [0x48, 0x83, 0xec, 0x38, 0x4c, 0x89, 0xc0, 0x4c]),
    (ITEM_QUERY, [0x48, 0x83, 0xec, 0x28, 0x48, 0x89, 0xc8, 0x8b]),
    (ITEM_IS_TYPE, [0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x8d]),
    (ITEM_TYPE, [0x56, 0x48, 0x83, 0xec, 0x20, 0x48, 0x89, 0xd1]),
    (ITEM_SLOT_5, [0x56, 0x48, 0x83, 0xec, 0x20, 0x48, 0x89, 0xd6]),
    (ITEM_SLOT_6, [0xb8, 0x60, 0x00, 0x00, 0x00, 0xc3, 0xcc, 0xcc]),
    (STRUCTURE_BOOL, [0x48, 0x8b, 0x05, 0xe9, 0xd3, 0x4f, 0x04, 0xc3]),
    (STRUCTURE_INT, [0x48, 0x8b, 0x05, 0x59, 0xc8, 0x4f, 0x04, 0xc3]),
    (BASE_08[0], [0x8b, 0x49, 0x14, 0x48, 0x89, 0xd0, 0x89, 0x0a]),
    (BASE_08[1], [0xb8, 0x01, 0x00, 0x00, 0x00, 0xc3, 0xcc, 0xcc]),
    (BASE_08[2], [0x48, 0x8d, 0x41, 0x08, 0xc3, 0xcc, 0xcc, 0xcc]),
    (BASE_08[3], [0x49, 0x8d, 0x40, 0x10, 0x41, 0xc7, 0x80, 0xd0]),
    (BASE_10[0], [0x8b, 0x49, 0x10, 0x48, 0x89, 0xd0, 0x89, 0x0a]),
    (BASE_10[1], [0x48, 0x89, 0xd0, 0x48, 0xc7, 0x02, 0x00, 0x00]),
    (BASE_10[2], [0x8b, 0x49, 0x20, 0x48, 0x89, 0xd0, 0x89, 0x0a]),
    (BASE_10[4], [0x31, 0xc0, 0xc3, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc]),
];

/// The title's hashes: the Settings screen's header, a list tab's layout, the property a tab reset names; an
/// item's templates and the format of a switch's value; the properties an item gives its widget.
const PAGE_HEADER: u32 = 0x7021_d371;
const TAB_LAYOUT_LIST: u32 = 0xe4df_46d5;
const TAB_RESET_PROPERTY: u32 = 0xb565_da65;
const TEMPLATE_BOOL: u32 = 0x21fd_55a2;
const TEMPLATE_INT: u32 = 0xe870_16bd;
const FORMAT_OFF_ON: u32 = 0x471b_54f1;
const PROPERTY_SHOWN_ENABLED: u32 = 0x769b_5cd3;
const PROPERTY_ENABLED: u32 = 0x654f_7df1;
const PROPERTY_VALUE: u32 = 0xf4e5_3011;
const PROPERTY_ABOVE_MIN: u32 = 0x3dbc_f2f4;
const PROPERTY_SPAN: u32 = 0x3790_f4f2;

/// The Settings screen's header while the page is ours.
const HEADER: &std::ffi::CStr = c"LUMEGX";
/// Our texts' hashes (`LG`, then the text's number) and our tabs' ids (`LT`, then the tab's place from 1).
const WORD_BASE: u32 = 0x4c47_0000;
const WORD_MOST: usize = 0xffff;
const TAB_BASE: u32 = 0x4c54_0000;
/// The title sorts a section's rows by priority, the highest first.
const FIRST_PRIORITY: u32 = 1000;
/// A widget just bound shows its value's name only once its row's title is read and it is laid out: the steppers
/// are given their values again this many updates after a binding, and once more as many later.
const REPOLL_EVERY: u32 = 4;

static ON: LazyLock<bool> = LazyLock::new(|| page(std::env::var("LARP_PAUSE_PAGE").ok().as_deref(), crate::lgx::on()));

/// Whether the page is used: as `said`, else with D3D12 alone.
fn page(said: Option<&str>, vulkan: bool) -> bool {
    said.map_or(!vulkan, |v| !matches!(v.trim(), "0" | "off" | "false" | "no"))
}

static BASE: AtomicUsize = AtomicUsize::new(0);
/// Every hook is placed: the row may open the page.
static READY: AtomicBool = AtomicBool::new(false);
/// The Settings screen is ours from [`enter`] to its exit; `LISTED` once it has listed our tabs.
static ACTIVE: AtomicBool = AtomicBool::new(false);
static LISTED: AtomicBool = AtomicBool::new(false);
/// The id of the tab whose rows are shown (0 for none, as while they are being exchanged).
static TAB: AtomicU32 = AtomicU32::new(0);
/// For the next update: fill the tab again; read the focused row's texts again; updates until the steppers are
/// given their values again (0 for none due).
static REBUILD: AtomicBool = AtomicBool::new(false);
static REREAD: AtomicBool = AtomicBool::new(false);
static REPOLL_IN: AtomicU32 = AtomicU32::new(0);
static LOGGED_PAGE: AtomicBool = AtomicBool::new(false);

static EXIT_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static UPDATE_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static TEXT_GET_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static POPULATE_TABS_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static POPULATE_TAB_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static RESTORE_FOCUSED_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static RESTORE_SINGLE_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static RESTORE_ALL_ASKED_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static RESTORE_TAB_ASKED_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static RESTORE_ALL_CONFIRMED_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static RESTORE_ALL_ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// A row shown: its item, and what the settings hold for it.
struct Shown {
    /// The row's number in the settings (`NativeRow::id`).
    id: u32,
    /// The item the title holds for it.
    item: usize,
    switch: bool,
    /// A stepper's place in `names`; of a switch, 1 when on.
    value: i32,
    /// A stepper's last place.
    last: i32,
    /// Of a switch: which of its two values is on.
    on_at: usize,
    /// A stepper's values as the title's text takes them.
    names: Vec<&'static [u8]>,
    /// The row's title as the title's text takes it.
    title: &'static [u8],
}

/// The keys of the tabs listed, in their order; the rows of the tab shown, in the order shown; and what that tab
/// is made of ([`shape`]).
static TABS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
static ROWS: Mutex<Vec<Shown>> = Mutex::new(Vec::new());
static SHAPE: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// None of these is held across a call into the title: a call may come back through one of the hooks here.
fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(|e| e.into_inner())
}

// ---- Texts ----

/// A text as the title takes one (UTF-8, NUL-terminated), kept for as long as the process: the title holds on
/// to the pointers it is given. One copy of each.
fn keep(text: &str) -> &'static [u8] {
    static KEPT: LazyLock<Mutex<HashSet<&'static [u8]>>> = LazyLock::new(Default::default);
    let mut bytes: Vec<u8> = text.bytes().filter(|&b| b != 0).collect();
    bytes.push(0);
    let mut kept = lock(&KEPT);
    if let Some(&has) = kept.get(bytes.as_slice()) {
        return has;
    }
    let new: &'static [u8] = Box::leak(bytes.into_boxed_slice());
    kept.insert(new);
    new
}

#[derive(Default)]
struct Words {
    texts: Vec<&'static [u8]>,
    numbers: HashMap<&'static [u8], u32>,
}

static WORDS: LazyLock<Mutex<Words>> = LazyLock::new(Default::default);

/// The hash [`text_got`] answers with `text`. A text has one hash for as long as the process, and another text
/// another: the title reads a description again only where its hash is a new one. Past [`WORD_MOST`] texts (not
/// reached by a menu's words) every new one gets the first's hash.
fn word(text: &str) -> u32 {
    let text = keep(text);
    let mut words = lock(&WORDS);
    if let Some(&number) = words.numbers.get(text) {
        return WORD_BASE + number;
    }
    if words.texts.len() >= WORD_MOST {
        return WORD_BASE;
    }
    let number = words.texts.len() as u32;
    words.texts.push(text);
    words.numbers.insert(text, number);
    WORD_BASE + number
}

fn word_text(hash: u32) -> Option<&'static [u8]> {
    if hash & 0xffff_0000 != WORD_BASE {
        return None;
    }
    lock(&WORDS).texts.get((hash & 0xffff) as usize).copied()
}

/// A row's description, and the reason it is not changed here where it is not: the last line of what is said
/// about it (a note says why), or all of it.
fn words_about(row: &NativeRow) -> (u32, u32) {
    let reason = if row.fixed { word(&row.why) } else { 0 };
    (word(&described(row)), reason)
}

/// A row's description as the title shows it: the lines of `about`, each part in the marks of the title's
/// text for how it reads (a colour, a weight), as the settings menu draws it.
fn described(row: &NativeRow) -> String {
    let mut out = String::new();
    for line in &row.about {
        if !out.is_empty() {
            out.push('\n');
        }
        for (tone, text) in line {
            marked(&mut out, *tone, text);
        }
    }
    out
}

/// Adds `text` to `out` in the marks of `tone`. The title's text takes a font's colour and a heavy weight as
/// a text field of its UI does; what would read as a mark in `text` itself is written as what looks like it.
fn marked(out: &mut String, tone: Tone, text: &str) {
    use std::fmt::Write;
    let (colour, heavy) = tone.look();
    if let Some((r, g, b)) = colour {
        let _ = write!(out, "<font color=\"#{r:02x}{g:02x}{b:02x}\">");
    }
    if heavy {
        out.push_str("<b>");
    }
    out.extend(text.chars().map(|c| match c {
        '<' => '‹',
        '>' => '›',
        other => other,
    }));
    if heavy {
        out.push_str("</b>");
    }
    if colour.is_some() {
        out.push_str("</font>");
    }
}

fn names_of(row: &NativeRow) -> Vec<&'static [u8]> {
    row.values.iter().map(|value| keep(value.trim())).collect()
}

/// What a tab is made of: each section's title and its rows, and of a row whether it is a switch. Where this
/// is as it was, the rows shown are given their values where they stand; where it is not, the tab is filled
/// again (which puts the focus on its first row).
fn shape(tab: &NativeTab) -> Vec<u32> {
    let mut out = Vec::new();
    for section in &tab.sections {
        out.push(word(&section.title));
        out.extend(section.rows.iter().map(|row| row.id | u32::from(row.switch) << 31));
        out.push(u32::MAX);
    }
    out
}

// ---- The items ----

/// What every item of the title's settings starts with.
#[repr(C)]
struct Header {
    vtable: *const usize,
    base_08: *const usize,
    base_10: *const usize,
    priority: u32,
    title: u32,
    about: u32,
    preview: u32,
    /// Why the row is not changed, shown where `state` is 1.
    reason: u32,
    action: u32,
    extra: u32,
    template: u32,
    /// 0 as usual, 1 greyed out, 2 hidden.
    state: u8,
    cached_shown: u8,
    cached_enabled: u8,
    _pad: [u8; 5],
    /// What a setting of the title's own is bound by: zero in an item of ours.
    _native: [u64; 3],
    format: u32,
    _pad_5c: u32,
}

/// The path to a widget, as the title passes one to an item it binds.
#[repr(C)]
struct WidgetPath {
    at: *const u32,
    len: usize,
    parts: [u32; 48],
    count: i32,
    _pad: u32,
}

/// A setting item: the header, the observer the title calls on a change (its slot 1, with the observer's
/// address), the value and its range where the title's widget reads and writes them, then what is ours.
#[repr(C)]
struct Item<T, const PAD: usize> {
    header: Header,
    observer: *const usize,
    value: T,
    min: T,
    max: T,
    step: T,
    above_min: T,
    span: T,
    _pad: [u8; PAD],
    /// `path` is the widget this item shows in.
    bound: u8,
    _pad_path: [u8; 7],
    path: WidgetPath,
    /// The row's number in the settings.
    id: u32,
}

type Switch = Item<u8, 2>;
type Stepper = Item<i32, 0>;

const _: () = {
    assert!(std::mem::size_of::<Header>() == 0x60);
    assert!(std::mem::offset_of!(Header, title) == 0x1c);
    assert!(std::mem::offset_of!(Header, state) == 0x38);
    assert!(std::mem::offset_of!(Header, _native) == 0x40);
    assert!(std::mem::offset_of!(Header, format) == 0x58);
    assert!(std::mem::offset_of!(Switch, observer) == 0x60);
    assert!(std::mem::offset_of!(Switch, value) == 0x68);
    assert!(std::mem::offset_of!(Switch, path) == 0x78);
    assert!(std::mem::offset_of!(Stepper, observer) == 0x60);
    assert!(std::mem::offset_of!(Stepper, value) == 0x68);
    assert!(std::mem::offset_of!(Stepper, path) == 0x88);
};

/// A section of a tab's items, as the title keeps one: its rows, its title and its place.
#[repr(C)]
struct Section {
    capacity: u32,
    count: u32,
    items: *mut *mut u8,
    title: u32,
    order: u32,
    has_shown: u8,
    _pad: [u8; 7],
}

#[repr(C)]
struct SectionKey {
    title: u32,
    order: u32,
}

/// The vtables of our items, made once the image's base is known.
struct Tables {
    base_08: [usize; 5],
    base_10: [usize; 8],
    switch: [usize; 10],
    switch_observer: [usize; 2],
    stepper: [usize; 10],
    stepper_observer: [usize; 2],
}

static TABLES: OnceLock<&'static Tables> = OnceLock::new();

unsafe extern "C" fn kept_alive(this: usize, _flags: u32) -> usize {
    this
}

unsafe extern "C" fn nothing(_this: usize) {}

/// An item's slot 8: whether its row is shown.
unsafe extern "C" fn is_shown(this: *const Header) -> u8 {
    // SAFETY: the title calls this on an item of ours, which starts with a header.
    u8::from(unsafe { (*this).state } != 2)
}

/// An item's slot 0: the title destroys what it was given, which [`fill`] boxed.
unsafe extern "C" fn dropped<T>(this: *mut T, flags: u32) -> *mut T {
    if flags & 1 != 0 && !this.is_null() {
        // SAFETY: an item of ours, boxed as a `T` by `fill`, destroyed once by the title.
        unsafe { drop(Box::from_raw(this)) };
    }
    this
}

fn tables(base: usize) -> &'static Tables {
    TABLES.get_or_init(|| {
        let setting = |drop: usize, structure: usize, bind: usize| {
            [
                drop,
                base + ITEM_QUERY,
                base + structure,
                base + ITEM_IS_TYPE,
                base + ITEM_TYPE,
                base + ITEM_SLOT_5,
                base + ITEM_SLOT_6,
                nothing as *const () as usize,
                is_shown as *const () as usize,
                bind,
            ]
        };
        let keep = kept_alive as *const () as usize;
        Box::leak(Box::new(Tables {
            base_08: [keep, base + BASE_08[0], base + BASE_08[1], base + BASE_08[2], base + BASE_08[3]],
            base_10: [
                keep,
                base + BASE_10[0],
                base + BASE_10[1],
                base + BASE_10[2],
                base + BASE_10[3],
                base + BASE_10[4],
                base + BASE_10[5],
                base + BASE_10[6],
            ],
            switch: setting(dropped::<Switch> as *const () as usize, STRUCTURE_BOOL, switch_bound as *const () as usize),
            switch_observer: [keep, switch_changed as *const () as usize],
            stepper: setting(dropped::<Stepper> as *const () as usize, STRUCTURE_INT, stepper_bound as *const () as usize),
            stepper_observer: [keep, stepper_changed as *const () as usize],
        }))
    })
}

/// # Safety
/// The title's function of build 1.0.2.1 (compared at install), on the thread that owns the UI.
unsafe fn push_bool(cached: *mut u8, value: u8, path: usize, property: u32) {
    // SAFETY: the caller's promise.
    unsafe {
        let push: unsafe extern "C" fn(*mut u8, u8, usize, u32) =
            std::mem::transmute(BASE.load(Ordering::Acquire) + PUSH_BOOL);
        push(cached, value, path, property);
    }
}

/// # Safety
/// As [`push_bool`].
unsafe fn push_int(cached: *mut i32, value: i32, path: usize, property: u32) {
    // SAFETY: the caller's promise.
    unsafe {
        let push: unsafe extern "C" fn(*mut i32, i32, usize, u32) =
            std::mem::transmute(BASE.load(Ordering::Acquire) + PUSH_INT);
        push(cached, value, path, property);
    }
}

impl<T: Copy, const PAD: usize> Item<T, PAD> {
    /// Gives the widget at `path` the row as it is: whether it is changed here, its value and its range.
    ///
    /// # Safety
    /// As [`push_bool`]; `path` is a widget path the title gave or this item's own.
    unsafe fn show(&mut self, value: T, path: usize, push: unsafe fn(*mut T, T, usize, u32), less: fn(T, T) -> T, most: fn(T, T) -> T) {
        let enabled = u8::from(self.header.state != 1);
        // SAFETY: the caller's promise.
        unsafe {
            push_bool(&mut self.header.cached_enabled, enabled, path, PROPERTY_ENABLED);
            push_bool(&mut self.header.cached_shown, enabled, path, PROPERTY_SHOWN_ENABLED);
            push(&mut self.value, value, path, PROPERTY_VALUE);
            push(&mut self.above_min, less(self.value, self.min), path, PROPERTY_ABOVE_MIN);
            push(&mut self.span, less(most(self.max, self.value), self.min), path, PROPERTY_SPAN);
        }
    }

    /// After the title's widget wrote a new value: the widget is given how far above the least it is.
    ///
    /// # Safety
    /// As [`push_bool`].
    unsafe fn changed(&mut self, above_min: T, push: unsafe fn(*mut T, T, usize, u32)) {
        if self.bound != 0 {
            self.path.at = self.path.parts.as_ptr();
            // SAFETY: the caller's promise; the item's own path, bound.
            unsafe { push(&mut self.above_min, above_min, (&raw const self.path) as usize, PROPERTY_ABOVE_MIN) };
        }
    }
}

/// Where the item at `item` keeps the widget it is bound to.
///
/// # Safety
/// `item` is a live item of ours, a switch if `switch` and a stepper if not, and nothing else borrows it.
unsafe fn binding<'a>(item: usize, switch: bool) -> (&'a mut u8, &'a mut WidgetPath) {
    // SAFETY: the caller's promise.
    unsafe {
        if switch {
            let item = &mut *(item as *mut Switch);
            (&mut item.bound, &mut item.path)
        } else {
            let item = &mut *(item as *mut Stepper);
            (&mut item.bound, &mut item.path)
        }
    }
}

/// Copies the widget path at `from` into `to`. False where there is none.
///
/// # Safety
/// `from` is a widget path of the title's, or `to` itself.
unsafe fn copy_path(from: usize, to: &mut WidgetPath) -> bool {
    if from < 0x1_0000 {
        return false;
    }
    if from != std::ptr::from_mut(to) as usize {
        // SAFETY: the caller's promise: a path, whose parts `at` points at `len` of.
        unsafe {
            let from = &*(from as *const WidgetPath);
            let len = from.len.min(48);
            to.parts = [0; 48];
            if len > 0 && !from.at.is_null() {
                std::ptr::copy_nonoverlapping(from.at, to.parts.as_mut_ptr(), len);
            }
            to.len = len;
            to.count = len as i32;
        }
    }
    to.at = to.parts.as_ptr();
    true
}

/// The item at `item` is bound to the widget at `path`. Widgets are used again for other rows, so a row that
/// was bound to this one is bound to none from now on. A new binding asks for the steppers' values again.
///
/// # Safety
/// As [`binding`], for every row shown; `path` as [`copy_path`]'s `from`.
unsafe fn bind(item: usize, switch: bool, path: usize) {
    let others: Vec<(usize, bool)> = lock(&ROWS).iter().map(|row| (row.item, row.switch)).collect();
    // SAFETY: the caller's promise.
    unsafe {
        let (bound, own) = binding(item, switch);
        let before = (*bound != 0).then_some((own.parts, own.len));
        if !copy_path(path, own) {
            return;
        }
        *bound = 1;
        let now = (own.parts, own.len);
        if before == Some(now) {
            return;
        }
        for (other, other_switch) in others {
            if other != item && now.1 > 0 {
                let (other_bound, taken) = binding(other, other_switch);
                if *other_bound != 0 && (taken.parts, taken.len) == now {
                    *other_bound = 0;
                }
            }
        }
    }
    REPOLL_IN.store(2 * REPOLL_EVERY, Ordering::Release);
}

/// What the settings hold for the row of the item at `item`: its value and its last place.
fn held(item: usize) -> Option<(i32, i32)> {
    lock(&ROWS).iter().find(|row| row.item == item).map(|row| (row.value, row.last))
}

/// A switch's slot 9: the title binds it to a widget, which is given the row as it is.
unsafe extern "C" fn switch_bound(this: *mut Switch, path: usize) {
    // SAFETY: the title calls this on a switch of ours with a widget path of its own.
    unsafe {
        bind(this as usize, true, path);
        let item = &mut *this;
        let value = held(this as usize).map_or(item.value, |(value, _)| u8::from(value != 0));
        item.show(value, path, push_bool, |a, b| u8::from(a != b), u8::max);
    }
}

/// A stepper's slot 9.
unsafe extern "C" fn stepper_bound(this: *mut Stepper, path: usize) {
    // SAFETY: the title calls this on a stepper of ours with a widget path of its own.
    unsafe {
        bind(this as usize, false, path);
        let item = &mut *this;
        let mut value = item.value;
        if let Some((now, last)) = held(this as usize) {
            item.max = last;
            value = now;
        }
        item.show(value.clamp(item.min, item.max.max(item.min)), path, push_int, i32::saturating_sub, i32::max);
    }
}

/// A switch's observer, called with the observer's address once the widget wrote the new value.
unsafe extern "C" fn switch_changed(observer: usize) {
    // SAFETY: the observer is the field of a switch of ours at 0x60.
    let item = unsafe { &mut *(observer.wrapping_sub(std::mem::offset_of!(Switch, observer)) as *mut Switch) };
    if !ACTIVE.load(Ordering::Acquire) || item.header.state == 1 {
        return;
    }
    let on = item.value != 0;
    // SAFETY: on the thread that owns the UI, from the title's own call.
    unsafe { item.changed(u8::from(item.value != item.min), push_bool) };
    let at = std::ptr::from_mut(item) as usize;
    let on_at = lock(&ROWS).iter().find(|row| row.item == at).map(|row| row.on_at);
    if let Some(on_at) = on_at {
        crate::settings::native_set(item.id, if on { on_at } else { 1 - on_at });
        tracing::debug!(id = format_args!("{:#x}", item.id), on, "settings page: a switch changed");
        sync_tab();
    }
}

/// A stepper's observer.
unsafe extern "C" fn stepper_changed(observer: usize) {
    // SAFETY: the observer is the field of a stepper of ours at 0x60.
    let item = unsafe { &mut *(observer.wrapping_sub(std::mem::offset_of!(Stepper, observer)) as *mut Stepper) };
    if !ACTIVE.load(Ordering::Acquire) || item.header.state == 1 {
        return;
    }
    let to = item.value.clamp(item.min, item.max.max(item.min));
    // SAFETY: on the thread that owns the UI, from the title's own call.
    unsafe { item.changed(to.saturating_sub(item.min), push_int) };
    crate::settings::native_set(item.id, to as usize);
    tracing::debug!(id = format_args!("{:#x}", item.id), to, "settings page: a stepper changed");
    sync_tab();
}

/// Gives the widget of the item at `item` the row as it is now, if it is bound to one. `again` gives a stepper
/// its value even where it is the one cached, so that the title writes its text again.
///
/// # Safety
/// As [`binding`], on the thread that owns the UI, with no lock of this module held.
unsafe fn show_in_place(item: usize, switch: bool, again: bool) {
    // SAFETY: the caller's promise.
    unsafe {
        let (bound, path) = binding(item, switch);
        if *bound == 0 {
            return;
        }
        path.at = path.parts.as_ptr();
        let path = std::ptr::from_mut(path) as usize;
        if switch {
            switch_bound(item as *mut Switch, path);
        } else {
            if again {
                let stepper = &mut *(item as *mut Stepper);
                stepper.value = stepper.value.wrapping_add(1);
                stepper.above_min = stepper.above_min.wrapping_add(1);
            }
            stepper_bound(item as *mut Stepper, path);
        }
    }
}

/// After a change: the rows shown are given what the settings hold now, where they stand; a tab that is no
/// longer made of the same rows is filled again at the next update.
fn sync_tab() {
    let Some(key) = tab_key(TAB.load(Ordering::Acquire)) else { return };
    let Some(tab) = crate::settings::native_tab(key) else {
        REBUILD.store(true, Ordering::Release);
        return;
    };
    if shape(&tab) != *lock(&SHAPE) {
        REBUILD.store(true, Ordering::Release);
        return;
    }
    let mut shown = Vec::new();
    let mut reread = false;
    {
        let mut rows = lock(&ROWS);
        for (row, now) in rows.iter_mut().zip(tab.sections.iter().flat_map(|section| &section.rows)) {
            let names = names_of(now);
            let renamed = names != row.names;
            set_held(row, now, names);
            let (about, reason) = words_about(now);
            // SAFETY: a live item of ours (the title frees them only as the tab is filled again, which empties
            // `ROWS` first), on the thread that owns the UI.
            let header = unsafe { &mut *(row.item as *mut Header) };
            reread |= header.about != about || header.reason != reason;
            header.about = about;
            header.reason = reason;
            header.state = u8::from(now.fixed);
            shown.push((row.item, row.switch, renamed));
        }
    }
    for (item, switch, renamed) in shown {
        // SAFETY: as above; no lock is held.
        unsafe { show_in_place(item, switch, renamed) };
    }
    if reread {
        REREAD.store(true, Ordering::Release);
    }
}

fn set_held(row: &mut Shown, now: &NativeRow, names: Vec<&'static [u8]>) {
    if row.switch {
        row.value = i32::from(now.on);
        row.last = 1;
        row.on_at = if now.on { now.at.min(1) } else { 1 - now.at.min(1) };
    } else {
        row.last = names.len().max(1) as i32 - 1;
        row.value = (now.at as i32).min(row.last);
    }
    row.names = names;
}

/// The item of `row`, for the title to own, and what is kept of it here.
fn item_of(base: usize, row: &NativeRow) -> (*mut u8, Shown) {
    let tables = tables(base);
    let title = row.label.trim();
    let (about, reason) = words_about(row);
    let mut shown =
        Shown { id: row.id, item: 0, switch: row.switch, value: 0, last: 0, on_at: 1, names: Vec::new(), title: keep(title) };
    set_held(&mut shown, row, names_of(row));
    let header = |vtable: *const usize, template: u32, format: u32| Header {
        vtable,
        base_08: tables.base_08.as_ptr(),
        base_10: tables.base_10.as_ptr(),
        priority: 0,
        title: word(title),
        about,
        preview: 0,
        reason,
        action: 0,
        extra: 0,
        template,
        state: u8::from(row.fixed),
        cached_shown: u8::from(!row.fixed),
        cached_enabled: u8::from(!row.fixed),
        _pad: [0; 5],
        _native: [0; 3],
        format,
        _pad_5c: 0,
    };
    let path = || WidgetPath { at: std::ptr::null(), len: 0, parts: [0; 48], count: 0, _pad: 0 };
    let item: *mut u8 = if row.switch {
        let value = u8::from(shown.value != 0);
        Box::into_raw(Box::new(Switch {
            header: header(tables.switch.as_ptr(), TEMPLATE_BOOL, FORMAT_OFF_ON),
            observer: tables.switch_observer.as_ptr(),
            value,
            min: 0,
            max: 1,
            step: 1,
            above_min: value,
            span: 1,
            _pad: [0; 2],
            bound: 0,
            _pad_path: [0; 7],
            path: path(),
            id: row.id,
        }))
        .cast()
    } else {
        Box::into_raw(Box::new(Stepper {
            header: header(tables.stepper.as_ptr(), TEMPLATE_INT, 0),
            observer: tables.stepper_observer.as_ptr(),
            value: shown.value,
            min: 0,
            max: shown.last,
            step: 1,
            above_min: shown.value,
            span: shown.last,
            _pad: [],
            bound: 0,
            _pad_path: [0; 7],
            path: path(),
            id: row.id,
        }))
        .cast()
    };
    shown.item = item as usize;
    (item, shown)
}

/// Fills the title's `items` with the rows of `tab`.
///
/// # Safety
/// `items` is the Settings screen's item list, emptied, on the thread that owns the UI; the title's functions
/// are those of build 1.0.2.1 (compared at install).
unsafe fn fill(base: usize, items: usize, tab: &NativeTab) {
    let mut rows = Vec::new();
    let mut order = 100u32;
    for part in &tab.sections {
        // SAFETY: the title's own lookup of a section by its title and place, which makes it where there is none.
        let section = unsafe {
            let section: unsafe extern "C" fn(usize, *const SectionKey) -> *mut Section = std::mem::transmute(base + SECTION);
            section(items, &SectionKey { title: word(&part.title), order })
        };
        order = order.saturating_sub(2);
        if section.is_null() {
            continue;
        }
        for row in &part.rows {
            let (item, shown) = item_of(base, row);
            // SAFETY: the section the title just gave, whose array it grows by its own function; the item is
            // one of ours, just made.
            unsafe {
                let section = &mut *section;
                // The order pushed is the order shown, which the row in focus is counted in.
                (*item.cast::<Header>()).priority = FIRST_PRIORITY.saturating_sub(section.count);
                if section.count >= section.capacity {
                    let grow: unsafe extern "C" fn(*mut Section, u32) = std::mem::transmute(base + GROW_SECTION);
                    grow(section, section.count + (section.count / 2).max(1));
                }
                if section.items.is_null() || section.count >= section.capacity {
                    // No room in the title's array: the row is left out, and its item is ours to free.
                    if row.switch {
                        drop(Box::from_raw(item.cast::<Switch>()));
                    } else {
                        drop(Box::from_raw(item.cast::<Stepper>()));
                    }
                    continue;
                }
                *section.items.add(section.count as usize) = item;
                section.count += 1;
            }
            rows.push(shown);
        }
    }
    *lock(&ROWS) = rows;
    *lock(&SHAPE) = shape(tab);
}

// ---- Which row a widget is in ----

/// The row's container of a node shown (by its size as laid out) with the row it shows; a row title's text node
/// with its row, for a title is written before its row is laid out; and each stepper's number met on a row of
/// ours, with the "/" and the total hidden beside it. A row is `None` where it is a switch, whose value the
/// title names itself.
static CONTAINERS: Mutex<Vec<(usize, u32)>> = Mutex::new(Vec::new());
static TITLES: Mutex<Vec<(usize, u32)>> = Mutex::new(Vec::new());
static COUNTERS: Mutex<Vec<(usize, Option<[usize; 2]>)>> = Mutex::new(Vec::new());

/// Records the row a node shows; a node that shows a row without one any more forgets it.
fn note(map: &mut Vec<(usize, u32)>, node: usize, row: Option<u32>) {
    match (map.iter().position(|entry| entry.0 == node), row) {
        (Some(at), Some(row)) => map[at].1 = row,
        (Some(at), None) => {
            map.remove(at);
        }
        (None, Some(row)) => {
            if map.len() >= 128 {
                map.drain(0..32);
            }
            map.push((node, row));
        }
        (None, None) => {}
    }
}

fn size_of(node: usize) -> Option<[f32; 2]> {
    let bytes = peek::<8>(node + NODE_SIZE)?;
    Some([f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]), f32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]])])
}

/// Whether a node of this size holds one row and no more, and whether it is the list of them all.
fn is_one_row(size: [f32; 2]) -> bool {
    size[0] >= 1200.0 && (80.0..=220.0).contains(&size[1])
}

fn is_the_list(size: [f32; 2]) -> bool {
    size[1] > 260.0
}

/// The container of the one row `node` is in: the search stops below the list all rows share.
fn container_of(node: usize) -> Option<usize> {
    let mut at = node;
    for _ in 0..12 {
        let parent = read64(at + NODE_PARENT).filter(|&parent| parent >= 0x1_0000 && parent != at)?;
        if let Some(size) = size_of(parent) {
            if is_one_row(size) {
                return Some(parent);
            }
            if is_the_list(size) {
                return None;
            }
        }
        at = parent;
    }
    None
}

/// The nodes above `node`, up to the list all rows share.
fn ancestors(node: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let mut at = node;
    for _ in 0..8 {
        let Some(parent) = read64(at + NODE_PARENT).filter(|&parent| parent >= 0x1_0000 && parent != at) else { break };
        if size_of(parent).is_some_and(is_the_list) {
            break;
        }
        out.push(parent);
        at = parent;
    }
    out
}

/// The titles seen whose rows are laid out by now give their containers their rows.
fn place_titles() {
    let titles = lock(&TITLES).clone();
    for (node, row) in titles {
        if let Some(container) = container_of(node) {
            note(&mut lock(&CONTAINERS), container, Some(row));
        }
    }
}

/// The row whose title shares an ancestor with `node` that no other row's title shares. With fewer than two
/// rows' titles seen an ancestor all rows share cannot be told from a row's own.
fn row_by_title(node: usize) -> Option<u32> {
    let titles = lock(&TITLES).clone();
    let first = titles.first()?.1;
    if !titles.iter().any(|title| title.1 != first) {
        return None;
    }
    let above: Vec<(Vec<usize>, u32)> = titles.iter().map(|&(title, row)| (ancestors(title), row)).collect();
    for candidate in ancestors(node).into_iter().take(5) {
        let mut found = None;
        for (nodes, row) in &above {
            if nodes.iter().take(5).any(|&n| n == candidate) {
                match found {
                    Some(other) if other != *row => return None,
                    _ => found = Some(*row),
                }
            }
        }
        if found.is_some() {
            return found;
        }
    }
    None
}

/// The row `node` is in, from the row titles seen so far.
fn row_of(node: usize) -> Option<u32> {
    place_titles();
    if let Some(container) = container_of(node)
        && let Some(&(_, row)) = lock(&CONTAINERS).iter().find(|entry| entry.0 == container)
    {
        return Some(row);
    }
    row_by_title(node)
}

fn is_text(node: usize) -> bool {
    node >= 0x1_0000 && read64(node) == Some(BASE.load(Ordering::Acquire) + VT_TEXT)
}

/// A stepper's number: the first of three or more children of its parent, the next two texts ("/", the total).
fn total_beside(node: usize) -> Option<[usize; 2]> {
    let parent = read64(node + NODE_PARENT).filter(|&parent| parent >= 0x1_0000)?;
    let children = read64(parent + NODE_CHILDREN).filter(|&children| children >= 0x1_0000)?;
    if read32(parent + NODE_CHILD_COUNT)? < 3 || read64(children)? != node {
        return None;
    }
    let total = [read64(children + 8)?, read64(children + 16)?];
    (is_text(total[0]) && is_text(total[1])).then_some(total)
}

/// Hides the total of each number on a row of ours and shows it again once its widget is on another row.
/// `look_up` gives whether a number is on a row of ours and its total's nodes, or `None` for a node that is no
/// stepper's number any more.
fn update_counters(
    counters: &mut Vec<(usize, Option<[usize; 2]>)>,
    look_up: impl Fn(usize) -> Option<(bool, [usize; 2])>,
    mut set_shown: impl FnMut(usize, bool),
) {
    counters.retain_mut(|(number, hidden)| {
        let found = look_up(*number);
        let hide = found.and_then(|(ours, total)| ours.then_some(total));
        // Shown by the nodes remembered from hiding them: a number that fails the lookup no longer leads there.
        if *hidden != hide {
            (*hidden).into_iter().flatten().for_each(|node| set_shown(node, true));
        }
        hide.into_iter().flatten().for_each(|node| set_shown(node, false));
        *hidden = hide;
        found.is_some()
    });
}

/// Brings every total noted in line with its row; with `hide` false all are shown.
fn sync_totals(hide: bool) {
    // Taken out of the lock: showing a node runs the title's code, which may write a text and note a counter.
    let mut counters = std::mem::take(&mut *lock(&COUNTERS));
    if counters.is_empty() {
        return;
    }
    let base = BASE.load(Ordering::Acquire);
    let look_up = |number: usize| {
        if !is_text(number) {
            return None;
        }
        let total = total_beside(number)?;
        let container = container_of(number);
        let ours = container.is_some() && lock(&CONTAINERS).iter().any(|entry| Some(entry.0) == container);
        Some((ours && hide, total))
    };
    let set_shown = |node: usize, shown: bool| {
        // A remembered address may hold something else since.
        if is_text(node) {
            // SAFETY: a live text node (its vtable was just read), on the thread that owns the UI; the title's
            // own setter, compared at install.
            unsafe {
                let set_visible: unsafe extern "C" fn(usize, u8) = std::mem::transmute(base + SET_VISIBLE);
                set_visible(node, u8::from(shown));
            }
        }
    };
    update_counters(&mut counters, look_up, set_shown);
    let mut kept = lock(&COUNTERS);
    for (number, _) in std::mem::replace(&mut *kept, counters) {
        if !kept.iter().any(|counter| counter.0 == number) {
            kept.push((number, None));
        }
    }
}

/// What `fwuiText::ApplyText` is to write on `node` in place of the text at `text`, while the page is ours: the
/// name of a stepper's value where the title writes its place as a number. A row's title is taken note of on
/// the way, for it tells which row the widgets beside it show.
pub(crate) fn text_for(node: usize, text: usize) -> Option<usize> {
    if !ACTIVE.load(Ordering::Relaxed) || node < 0x1_0000 || text < 0x1_0000 {
        return None;
    }
    let bytes = peek_bytes(text, 256)?;
    let len = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let written = std::str::from_utf8(&bytes[..len]).ok()?.trim();
    if written.is_empty() {
        return None;
    }
    let titled = lock(&ROWS)
        .iter()
        .find(|row| row.title.strip_suffix(b"\0") == Some(written.as_bytes()))
        .map(|row| (!row.switch).then_some(row.id));
    if let Some(row) = titled {
        note(&mut lock(&TITLES), node, row);
        if let Some(container) = container_of(node) {
            note(&mut lock(&CONTAINERS), container, row);
        }
        return None;
    }
    let place: usize = written.parse().ok().filter(|place| (1..=256).contains(place))?;
    total_beside(node)?;
    let row = row_of(node)?;
    let name = lock(&ROWS).iter().find(|shown| shown.id == row && !shown.switch)?.names.get(place - 1).copied()?;
    let mut counters = lock(&COUNTERS);
    if !counters.iter().any(|counter| counter.0 == node) {
        counters.push((node, None));
    }
    Some(name.as_ptr() as usize)
}

// ---- The page ----

fn tab_key(id: u32) -> Option<&'static str> {
    if id & 0xffff_0000 != TAB_BASE {
        return None;
    }
    lock(&TABS).get(((id & 0xffff) as usize).checked_sub(1)?).copied()
}

/// The row asks for the page: true where the Settings screen opened next is ours, false where the row is to
/// open the `F10` menu as before (no hooks, switched off, or no settings read).
pub(crate) fn enter() -> bool {
    if !READY.load(Ordering::Acquire) || crate::settings::native_names().is_empty() {
        return false;
    }
    LISTED.store(false, Ordering::Release);
    ACTIVE.store(true, Ordering::Release);
    true
}

/// The Settings screen did not open after [`enter`]: the next one is the title's.
pub(crate) fn cancel() {
    ACTIVE.store(false, Ordering::Release);
}

/// The title's own Settings row was chosen: a page asked for that never listed its tabs is forgotten, so that
/// this screen is the title's.
pub(crate) fn settings_chosen() {
    if !LISTED.load(Ordering::Acquire) {
        ACTIVE.store(false, Ordering::Release);
    }
}

/// The title's Settings screen shows the layer's page: from its tabs listed until the screen is left. A change
/// of the layer's settings waits that long to reach the title's own (`crate::settings::asking`).
pub(crate) fn shown() -> bool {
    ACTIVE.load(Ordering::Acquire) && LISTED.load(Ordering::Acquire)
}

fn forget_rows() {
    lock(&ROWS).clear();
    lock(&SHAPE).clear();
}

/// The Settings screen's exit: the page is the title's again, before the title frees the screen's nodes.
unsafe extern "C" fn settings_left(screen: usize) {
    let ours = ACTIVE.swap(false, Ordering::AcqRel);
    if ours {
        LISTED.store(false, Ordering::Release);
        TAB.store(0, Ordering::Release);
        REBUILD.store(false, Ordering::Release);
        REREAD.store(false, Ordering::Release);
        REPOLL_IN.store(0, Ordering::Release);
        forget_rows();
        lock(&CONTAINERS).clear();
        lock(&TITLES).clear();
        // While the nodes are still there: a widget must not reach the title's own rows without its total.
        sync_totals(false);
        lock(&COUNTERS).clear();
    }
    // SAFETY: the function the slot held, stored before the slot was written.
    unsafe {
        let original: unsafe extern "C" fn(usize) = std::mem::transmute(EXIT_ORIGINAL.load(Ordering::Acquire));
        original(screen);
    }
    if ours {
        tracing::debug!("settings page: left; the Settings screen is the title's again");
    }
}

/// The Settings screen's update: what a change asked for is done after the title's own.
unsafe extern "C" fn settings_updated(screen: usize) {
    // SAFETY: the function the slot held, stored before the slot was written.
    unsafe {
        let original: unsafe extern "C" fn(usize) = std::mem::transmute(UPDATE_ORIGINAL.load(Ordering::Acquire));
        original(screen);
    }
    if !ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let base = BASE.load(Ordering::Acquire);
    let reread = REREAD.swap(false, Ordering::AcqRel);
    if REBUILD.swap(false, Ordering::AcqRel) {
        // SAFETY: the title's own choice of the tab picked, on its model, on the thread that updates it.
        unsafe {
            let select_tab: unsafe extern "C" fn(usize) = std::mem::transmute(base + SELECT_TAB);
            select_tab(screen + SCREEN_MODEL);
        }
        tracing::debug!("settings page: the tab is filled again");
    } else if let Ok(left) = REPOLL_IN.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1))
        && (left - 1).is_multiple_of(REPOLL_EVERY)
    {
        place_titles();
        let steppers: Vec<usize> = lock(&ROWS).iter().filter(|row| !row.switch).map(|row| row.item).collect();
        for item in steppers {
            // SAFETY: live items of ours, on the thread that owns the UI; no lock is held.
            unsafe { show_in_place(item, false, true) };
        }
    }
    if reread {
        // SAFETY: as `select_tab` above.
        unsafe {
            let refresh_info: unsafe extern "C" fn(usize) = std::mem::transmute(base + REFRESH_INFO);
            refresh_info(screen + SCREEN_MODEL);
        }
    }
    sync_totals(true);
}

/// The text lookup: our hashes have our texts while the page is ours, and the screen's header is ours.
unsafe extern "C" fn text_got(context: usize, hash: u32, flag: u32) -> *const u8 {
    if ACTIVE.load(Ordering::Relaxed) {
        if let Some(text) = word_text(hash) {
            return text.as_ptr();
        }
        if hash == PAGE_HEADER {
            return HEADER.as_ptr().cast();
        }
    }
    // SAFETY: the function as it was (`larp_loader::detour`), with its own arguments.
    unsafe {
        let original: unsafe extern "C" fn(usize, u32, u32) -> *const u8 =
            std::mem::transmute(TEXT_GET_ORIGINAL.load(Ordering::Acquire));
        original(context, hash, flag)
    }
}

/// The tabs are listed: ours while the page is ours.
unsafe extern "C" fn tabs_populated(model: usize) {
    let names = if ACTIVE.load(Ordering::Acquire) { crate::settings::native_names() } else { Vec::new() };
    if names.is_empty() {
        ACTIVE.store(false, Ordering::Release);
        // SAFETY: the function as it was (`larp_loader::detour`), with its own argument.
        unsafe {
            let original: unsafe extern "C" fn(usize) = std::mem::transmute(POPULATE_TABS_ORIGINAL.load(Ordering::Acquire));
            original(model);
        }
        return;
    }
    let base = BASE.load(Ordering::Acquire);
    *lock(&TABS) = names.iter().map(|name| name.0).collect();
    // SAFETY: what the title's own function does before it adds its tabs, with the title's functions of build
    // 1.0.2.1, on its model, on the thread that owns the UI.
    unsafe {
        let clear_tabs: unsafe extern "C" fn(usize) = std::mem::transmute(base + CLEAR_TABS);
        clear_tabs(model + MODEL_TABS);
        let manager: unsafe extern "C" fn() -> usize = std::mem::transmute(base + TAB_MANAGER);
        let reset_picked: unsafe extern "C" fn(usize, i32, usize, usize, *const u32) =
            std::mem::transmute(base + RESET_TAB_PICKED);
        reset_picked(model + MODEL_TAB_PICKED, -1, manager(), model + MODEL_TAB_BINDING, &TAB_RESET_PROPERTY);
        let add_tab: unsafe extern "C" fn(usize, *const u32, u32, u32, u32) = std::mem::transmute(base + ADD_TAB);
        for (i, (_, name)) in names.iter().enumerate() {
            let id = TAB_BASE | (i as u32 + 1);
            let title = word(name);
            add_tab(model, &id, title, title, TAB_LAYOUT_LIST);
        }
    }
    LISTED.store(true, Ordering::Release);
    if !LOGGED_PAGE.swap(true, Ordering::Relaxed) {
        tracing::info!(tabs = names.len(), "settings page: the title's Settings screen shows the layer's settings");
    }
}

/// A tab's rows are filled: ours while the page is ours.
unsafe extern "C" fn tab_populated(items: usize, tab: *const u32) {
    // SAFETY: the function as it was (`larp_loader::detour`).
    let original: unsafe extern "C" fn(usize, *const u32) =
        unsafe { std::mem::transmute(POPULATE_TAB_ORIGINAL.load(Ordering::Acquire)) };
    if !ACTIVE.load(Ordering::Acquire) {
        // SAFETY: the title's own arguments.
        unsafe { original(items, tab) };
        return;
    }
    // SAFETY: the title's own argument, read as the function reads it.
    let id = if tab.is_null() { 0 } else { unsafe { tab.read_unaligned() } };
    // No row is shown from here: the title frees the items next.
    let before = TAB.swap(0, Ordering::AcqRel);
    forget_rows();
    sync_totals(false);
    // SAFETY: the title's function with no tab, which frees the rows shown and fills none.
    unsafe { original(items, &0) };
    let Some(tab) = tab_key(id).and_then(crate::settings::native_tab) else { return };
    if before != id {
        lock(&CONTAINERS).clear();
        lock(&TITLES).clear();
    }
    let base = BASE.load(Ordering::Acquire);
    // SAFETY: the item list just emptied, on the thread that owns the UI; then what the title's own function does
    // once its rows are in, with the title's functions of build 1.0.2.1.
    unsafe {
        ((items + ITEMS_TAB) as *mut u32).write_unaligned(id);
        fill(base, items, &tab);
        let finish: unsafe extern "C" fn(usize, *mut u32) -> u32 = std::mem::transmute(base + FINISH_SECTIONS);
        let mut shown = 0u32;
        let mut rows = finish(items, &mut shown);
        if rows >= 2 {
            rows -= 1;
        }
        let set_rows: unsafe extern "C" fn(usize, u32) = std::mem::transmute(base + SET_ROWS);
        set_rows(items, rows);
        let notify: unsafe extern "C" fn(usize, u32, u32) = std::mem::transmute(base + NOTIFY_SHOWN);
        notify(items + ITEMS_SHOWN, shown, 0);
    }
    TAB.store(id, Ordering::Release);
}

/// The row in focus back to its default; true while the page is ours, for the title's restore is not to run.
fn restore_focused(model: usize) -> bool {
    if !ACTIVE.load(Ordering::Acquire) {
        return false;
    }
    let focus = read32(model + MODEL_ROW_IN_FOCUS).unwrap_or(u32::MAX) as usize;
    let row = lock(&ROWS).get(focus).map(|row| row.id);
    if let Some(row) = row {
        crate::settings::native_reset(row);
        tracing::debug!(id = format_args!("{row:#x}"), "settings page: the row in focus is back to its default");
        sync_tab();
    }
    true
}

macro_rules! restores {
    ($($hook:ident = $original:ident, $ours:expr;)+) => {$(
        unsafe extern "C" fn $hook(model: usize) {
            let ours: fn(usize) -> bool = $ours;
            if ours(model) {
                return;
            }
            // SAFETY: the function as it was (`larp_loader::detour`), with its own argument.
            unsafe {
                let original: unsafe extern "C" fn(usize) = std::mem::transmute($original.load(Ordering::Acquire));
                original(model);
            }
        }
    )+};
}

/// A restore of a tab or of everything, while the page is ours: not the title's settings', and not ours either
/// (one press would put a whole tab of the file back).
fn restore_none(_model: usize) -> bool {
    ACTIVE.load(Ordering::Acquire)
}

restores! {
    focused_restored = RESTORE_FOCUSED_ORIGINAL, restore_focused;
    single_restored = RESTORE_SINGLE_ORIGINAL, restore_focused;
    all_restore_asked = RESTORE_ALL_ASKED_ORIGINAL, restore_none;
    tab_restore_asked = RESTORE_TAB_ASKED_ORIGINAL, restore_none;
    all_restore_confirmed = RESTORE_ALL_CONFIRMED_ORIGINAL, restore_none;
    all_restored = RESTORE_ALL_ORIGINAL, restore_none;
}

/// Places the page's hooks when the Settings screen is build 1.0.2.1's; without them the row opens the `F10`
/// menu.
///
/// # Safety
/// `base` is the mapped, relocated title image of `size` bytes and no title thread runs yet. Every function's
/// first bytes and both vtable slots are compared inside the image first.
pub(crate) unsafe fn install(base: usize, size: usize) {
    if !*ON {
        tracing::info!("settings page: the row opens the F10 menu (LARP_PAUSE_PAGE)");
        return;
    }
    let same = |rva: usize, bytes: &[u8]| {
        rva.saturating_add(bytes.len()) <= size
            // SAFETY: inside the mapped image, whose headers gave its size.
            && unsafe { std::slice::from_raw_parts((base + rva) as *const u8, bytes.len()) } == bytes
    };
    let slot_holds = |slot: usize, function: usize| {
        let at = VT_SETTINGS + slot * 8;
        // SAFETY: inside the mapped image (checked first).
        at.saturating_add(8) <= size && unsafe { ((base + at) as *const usize).read_unaligned() } == base + function
    };
    let detours: [((usize, &[u8]), usize, &AtomicUsize); 9] = [
        (TEXT_GET, text_got as *const () as usize, &TEXT_GET_ORIGINAL),
        (POPULATE_TABS, tabs_populated as *const () as usize, &POPULATE_TABS_ORIGINAL),
        (POPULATE_TAB, tab_populated as *const () as usize, &POPULATE_TAB_ORIGINAL),
        (RESTORE_FOCUSED, focused_restored as *const () as usize, &RESTORE_FOCUSED_ORIGINAL),
        (RESTORE_SINGLE, single_restored as *const () as usize, &RESTORE_SINGLE_ORIGINAL),
        (RESTORE_ALL_ASKED, all_restore_asked as *const () as usize, &RESTORE_ALL_ASKED_ORIGINAL),
        (RESTORE_TAB_ASKED, tab_restore_asked as *const () as usize, &RESTORE_TAB_ASKED_ORIGINAL),
        (RESTORE_ALL_CONFIRMED, all_restore_confirmed as *const () as usize, &RESTORE_ALL_CONFIRMED_ORIGINAL),
        (RESTORE_ALL, all_restored as *const () as usize, &RESTORE_ALL_ORIGINAL),
    ];
    let ours = FUNCTIONS.iter().all(|(rva, bytes)| same(*rva, bytes))
        && detours.iter().all(|((rva, bytes), ..)| same(*rva, bytes))
        && slot_holds(SLOT_EXIT, SETTINGS_EXIT)
        && slot_holds(SLOT_UPDATE, SETTINGS_UPDATE);
    if !ours {
        tracing::info!("settings page: not build 1.0.2.1's Settings screen: the row opens the F10 menu");
        return;
    }
    BASE.store(base, Ordering::Release);
    tables(base);
    // Every hook passes everything through until `enter`, which needs them all: with one missing the page is
    // never ours.
    // SAFETY: the caller's promise; each function's first bytes are whole instructions without a relative
    // branch or a RIP-relative operand (pushes and a `sub rsp`), compared again by `detour`.
    unsafe {
        for ((rva, bytes), hook, original) in detours {
            if let Err(e) = larp_loader::detour(base + rva, bytes, &[], hook, original) {
                tracing::warn!("settings page: the row opens the F10 menu (a function at {rva:#x} is not hooked: {e})");
                return;
            }
        }
        if !hook_slot(base + VT_SETTINGS + SLOT_EXIT * 8, base + SETTINGS_EXIT, settings_left as *const () as usize, &EXIT_ORIGINAL)
            || !hook_slot(
                base + VT_SETTINGS + SLOT_UPDATE * 8,
                base + SETTINGS_UPDATE,
                settings_updated as *const () as usize,
                &UPDATE_ORIGINAL,
            )
        {
            tracing::warn!("settings page: the row opens the F10 menu (the Settings screen is not hooked)");
            return;
        }
    }
    READY.store(true, Ordering::Release);
    tracing::info!("settings page: hooks placed for the layer's settings in the title's Settings screen");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_has_one_hash_and_another_text_another() {
        let first = word("settings page test: one");
        assert_eq!(first & 0xffff_0000, WORD_BASE);
        assert_eq!(word("settings page test: one"), first);
        assert_ne!(word("settings page test: two"), first);
        assert_eq!(word_text(first), Some(b"settings page test: one\0".as_slice()));
        assert_eq!(word_text(0x1234_5678), None);
        assert_eq!(word_text(WORD_BASE | 0xfffe), None);
    }

    #[test]
    fn a_kept_text_ends_in_one_nul_and_is_one_copy() {
        let kept = keep("a\0b");
        assert_eq!(kept, b"ab\0");
        assert_eq!(keep("ab").as_ptr(), kept.as_ptr());
    }

    #[test]
    fn the_page_is_for_d3d12_unless_it_is_said() {
        assert!(page(None, false) && !page(None, true));
        assert!(page(Some("1"), true) && page(Some("1"), false));
        assert!(!page(Some("0"), false) && !page(Some(" off"), true));
    }

    fn row(id: u32, values: &[&str], at: usize, switch: bool, on: bool, fixed: bool) -> NativeRow {
        NativeRow {
            id,
            label: format!("row {id}"),
            about: vec![
                vec![(Tone::Plain, "What it does.".to_owned())],
                vec![(Tone::Strong, "    a".to_owned()), (Tone::Lighter, "   −4% <".to_owned())],
                vec![(Tone::Note, "Why it is fixed.".to_owned())],
            ],
            why: "Why it is fixed.".to_owned(),
            values: values.iter().map(|v| (*v).to_owned()).collect(),
            at,
            switch,
            on,
            fixed,
        }
    }

    #[test]
    fn a_fixed_row_gives_its_last_line_as_the_reason() {
        let (about, reason) = words_about(&row(1, &["a"], 0, false, false, true));
        let text = "What it does.\n<b>    a</b><font color=\"#56e0b0\">   −4% ‹</font>\n<font color=\"#ffb094\">Why it is fixed.</font>\0";
        assert_eq!(word_text(about), Some(text.as_bytes()));
        assert_eq!(word_text(reason), Some(b"Why it is fixed.\0".as_slice()));
        assert_eq!(words_about(&row(1, &["a", "b"], 0, false, false, false)).1, 0);
    }

    #[test]
    fn a_tab_of_other_rows_or_kinds_has_another_shape() {
        let tab = |rows: Vec<NativeRow>| NativeTab {
            sections: vec![crate::settings::NativeSection { title: "SECTION".to_owned(), rows }],
        };
        let one = shape(&tab(vec![row(1, &["off", "on"], 0, true, false, false), row(2, &["a", "b"], 1, false, false, false)]));
        // Another value, or a row greyed out, is the same shape: shown where the rows stand.
        assert_eq!(one, shape(&tab(vec![row(1, &["off", "on"], 1, true, true, true), row(2, &["a", "b", "c"], 0, false, false, false)])));
        assert_ne!(one, shape(&tab(vec![row(1, &["off", "on"], 0, false, false, false), row(2, &["a", "b"], 1, false, false, false)])));
        assert_ne!(one, shape(&tab(vec![row(1, &["off", "on"], 0, true, false, false)])));
    }

    #[test]
    fn a_switch_knows_which_of_its_values_is_on() {
        let mut shown = Shown { id: 1, item: 0, switch: true, value: 0, last: 0, on_at: 1, names: Vec::new(), title: b"\0" };
        // On is the first of the two values, and it is on.
        set_held(&mut shown, &row(1, &["1", "0"], 0, true, true, false), Vec::new());
        assert_eq!((shown.value, shown.on_at), (1, 0));
        // The same row off: at its second value.
        set_held(&mut shown, &row(1, &["1", "0"], 1, true, false, false), Vec::new());
        assert_eq!((shown.value, shown.on_at), (0, 0));
        // A stepper stands at a place of its names.
        let mut stepper = Shown { switch: false, ..shown };
        let names = names_of(&row(2, &["a", " b ", "c"], 2, false, false, false));
        set_held(&mut stepper, &row(2, &["a", " b ", "c"], 2, false, false, false), names);
        assert_eq!((stepper.value, stepper.last, stepper.names[1]), (2, 2, b"b\0".as_slice()));
    }

    #[test]
    fn a_node_forgets_the_row_it_showed() {
        let mut map = Vec::new();
        note(&mut map, 0x10, Some(1));
        note(&mut map, 0x20, Some(2));
        note(&mut map, 0x10, Some(3));
        assert_eq!(map, vec![(0x10, 3), (0x20, 2)]);
        note(&mut map, 0x10, None);
        note(&mut map, 0x30, None);
        assert_eq!(map, vec![(0x20, 2)]);
    }

    #[test]
    fn a_total_is_hidden_on_our_rows_and_shown_again_elsewhere() {
        let mut counters = vec![(1usize, None), (2, None), (3, Some([30, 31]))];
        let mut calls = Vec::new();
        // 1 is on a row of ours, 2 on a row of the title's, 3 is no number any more.
        update_counters(
            &mut counters,
            |number| match number {
                1 => Some((true, [10, 11])),
                2 => Some((false, [20, 21])),
                _ => None,
            },
            |node, shown| calls.push((node, shown)),
        );
        assert_eq!(counters, vec![(1, Some([10, 11])), (2, None)]);
        assert_eq!(calls, vec![(10, false), (11, false), (30, true), (31, true)]);
    }

    #[test]
    fn a_row_is_told_from_the_list_by_its_size() {
        assert!(is_one_row([1400.0, 96.0]));
        assert!(!is_one_row([600.0, 96.0]));
        assert!(!is_one_row([1400.0, 900.0]));
        assert!(is_the_list([1400.0, 900.0]));
        assert!(!is_the_list([1400.0, 96.0]));
    }
}
