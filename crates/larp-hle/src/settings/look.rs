//! The settings menu's new look, laid out as Darner's F1 menu and in the
//! launcher's colours: the tabs along the top, the rows of the tab on the
//! left and what the row picked does on the right. The rows, their
//! values and what changing them does are the menu's (`super::menu`); this
//! file says which tab and section a row is in and how it all looks.
//!
//! Painted on the processor with GDI (Bahnschrift and Verdana) into a
//! picture the size of the output only when something changes, and blended
//! over the game by each pixel's alpha (`larp_gpu::overlay`): the
//! background 20% see-through, the text and the controls solid. The layout
//! is that of a 1920 x 1080 reference, scaled and kept in a 16:9 area in
//! the middle. M switches to the classic panel; if the picture cannot be
//! painted the classic panel is shown instead.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, Mutex};

use larp_game::settings::{Page, Target, When};

use crate::modules::gameinput::{combo, mouse};

mod meter;

use super::State;
use super::menu::{self, BACK, CONFIRM, DOWN, LEFT, NEXT_PAGE, PREV_PAGE, RESET, RESET_ALL, RIGHT, UP};

/// Where the cursor is in the new look.
#[derive(Default)]
pub(super) struct Place {
    tab: usize,
    /// Per tab: the row picked (an index into the tab's rows).
    row: Vec<usize>,
    /// Asking whether to reset the tab's options to their defaults.
    ask_reset: bool,
    /// Choosing a value of the row from its list (Enter opened it): the
    /// value the cursor is on.
    pub(super) choosing: Option<usize>,
    /// The last input came from a pad: its buttons are shown at the foot.
    pub(super) pad: bool,
    /// The last input came from the mouse: the list does not move under it to show a heading.
    pub(super) by_mouse: bool,
    /// How far each tab's list is scrolled, in the reference's pixels (as [`view`] last had it).
    scroll: RefCell<Vec<f32>>,
    /// The row whose slider the mouse holds.
    dragging: Option<usize>,
    /// The render size is shown as waiting for the title's frame reset ([`was_taken`]).
    waits: std::cell::Cell<bool>,
    /// A render size was chosen and the player has not settled on it yet ([`settle`]).
    pub(super) unsettled: bool,
    /// A row that has nothing to do as another option stands ([`idle_by`]) is listed all the same: for the
    /// title's page ([`native_tab`]), which shows it greyed where this menu leaves it out, so that its tabs
    /// are made of the same rows whatever is chosen.
    whole: std::cell::Cell<bool>,
}

/// What a press of the mouse on a part of the picture is for.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Tab(usize),
    /// The tab before or after.
    Turn(bool),
    /// A row of the tab, by its index in the tab's rows.
    Row(usize),
    /// A row's arrow: the value before or after.
    Step(usize, bool),
    /// The row's switch, or its value where a press acts.
    Act(usize),
    /// A place on a row's slider: the row, and the value there.
    Set(usize, usize),
    /// A value in the list at the right.
    Value(usize),
    /// A button at the foot, by its pad letter (`Words::buttons`); of the reset question too.
    Foot(char),
    /// The list's ground: only the wheel is for it.
    List,
}

/// Where the parts of the picture last painted are, for the mouse: the picture's size and each
/// part's box in it, the later ones over the earlier.
struct Hits {
    size: (u32, u32),
    parts: Vec<((f32, f32, f32, f32), Hit)>,
}

static HITS: Mutex<Option<Hits>> = Mutex::new(None);

impl Hits {
    /// The part at a place given as shares of the picture's width and height.
    fn at(&self, x: f32, y: f32) -> Option<Hit> {
        let (x, y) = (x * self.size.0 as f32, y * self.size.1 as f32);
        self.parts.iter().rev().find(|((x0, y0, x1, y1), _)| x >= *x0 && x < *x1 && y >= *y0 && y < *y1).map(|p| p.1)
    }

    /// The value of row `n`'s slider nearest to `x`, a share of the width, wherever the mouse is in height.
    fn along(&self, n: usize, x: f32) -> Option<Hit> {
        let x = x * self.size.0 as f32;
        let off = |(x0, _, x1, _): (f32, f32, f32, f32)| (x0 - x).max(x - x1).max(0.0);
        self.parts.iter().filter(|p| matches!(p.1, Hit::Set(row, _) if row == n)).min_by(|a, b| off(a.0).total_cmp(&off(b.0))).map(|p| p.1)
    }
}

/// What the mouse did.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Pointer {
    Moved,
    /// Moved with the left button held.
    Dragged,
    Pressed,
    /// The left button let go.
    Released,
    /// Notches of the wheel, away from the player positive.
    Wheel(i32),
}

/// A row of a tab: an option (an index into the state's) or the menu's style.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Item {
    Opt(usize),
    /// The slider of the upscaler's render size: the value of the option `upscaler_mode` (its index), which has a row
    /// of its own too, in percent.
    Size(usize),
    Style,
    Console,
    See,
    /// The size of the new look's text.
    Text,
    /// NVIDIA's shader heap.
    Heap,
    /// One of `super::extra::STARTS`.
    Start(usize),
    /// Starts the game again (two presses).
    Restart,
    /// Ends the game (two presses).
    Quit,
    /// The two or three buttons of a pad that show and hide the performance panel: Enter listens for them.
    PerfPad,
    /// Keyboard driving (takes effect after a restart).
    KeyboardDriving,
    /// The controls' profile (Classic PC, Modern PC, custom).
    Profile,
    /// An action's key (`mouse::CONTROLS`): Enter listens for a new one.
    Bind(usize),
    /// Every action's key back to the profile's.
    ResetBinds,
    /// Every F10 setting written to one `.ini` to share (`super::share`).
    Export,
    /// An exported `.ini` chosen in Windows' dialog and applied.
    Import,
    /// Every setting back to what this session started with (two presses).
    RestoreLaunch,
    /// Every setting back to the built-in defaults (two presses).
    RestoreBuiltin,
}

struct Section {
    title: &'static str,
    items: Vec<Item>,
}

struct Tab {
    name: &'static str,
    sections: Vec<Section>,
}

/// The options' places: tab, then its sections and their keys. A key that is not an option is
/// passed over; `*style` is the menu's style. An untested option named here has its place here,
/// the others are in the tab for them.
const LAYOUT: &[(&str, &[(&str, &[&str])])] = &[
    (
        "menu.page.picture",
        &[
            ("look.section.output", &["*console", "resolution", "borderless", "+stretch", "+tearing"]),
            ("look.section.upscaler", &["upscaler", "upscaler_mode", "*size", "upscaler_sharpening", "manual_mip_bias", "taa"]),
            ("look.section.image", &["exposure", "gamma", "lighting"]),
            ("look.section.effects", &["motion_blur", "motion_blur_scale", "motion_blur_limit", "vignette", "film_grain", "lens_flares"]),
        ],
    ),
    (
        "look.tab.performance",
        &[
            ("look.section.frame_rate", &["frame_rate", "real_frame_cap", "sync_interval", "frame_generation", "frame_generator", "+fg_present_queue", "reflex", "antilag2"]),
            ("look.section.world_draws", &["draw_scale", "crowd_density", "traffic_density", "managed_loading"]),
            ("look.section.memory", &["texture_detail", "texture_memory", "+stream_budget", "+card_budget", "*heap"]),
        ],
    ),
    (
        "look.tab.controls",
        &[
            ("look.section.mouse", &["darner_mouse", "+sensitivity", "+invert_y", "+wheel_invert"]),
            ("look.section.camera", &["field_of_view", "first_person", "+vehicle_auto_center"]),
            ("look.section.pad", &["+controls", "+prompts", "+ds_triggers"]),
            // Last: a row for each action.
            ("look.section.keys", &["*profile", "*keyboard_driving", "*reset_binds", "*binds"]),
        ],
    ),
    // Last, after the untested options' tab: what is seldom needed or only
    // for diagnosing, and the ways back.
    (
        "look.tab.more",
        &[
            ("look.section.menu", &["language", "*text", "*see", "*style"]),
            ("look.section.indicators", &["+perf_overlay", "*perf_pad", "shader_notice", "+advisor"]),
            ("look.section.defaults", &["*restore_launch", "*restore_builtin"]),
            ("look.section.share", &["*export", "*import", "*restart", "*quit"]),
            ("look.section.compat", &["+mfg_unlocker"]),
        ],
    ),
];

/// Options nothing in the title was found to read: kept in the file and the classic panel, no row
/// here.
const WITHOUT_READER: [&str; 5] = ["desired_fps", "graphics_quality_preset", "texture_quality", "sharpen_intensity", "async_compute_enabled"];

/// Whether the option `key` changes nothing whatever else is set; no row in either menu, its value stays in the file.
/// `scaling_mode`: the title works out a size by it, and its own upscaler, which picks two thirds, writes over that
/// (title+0x1DE4030, +0x28F1E70); with one of the layer's upscalers the size is that one's.
pub(super) fn without_effect(key: &str) -> bool {
    key == "scaling_mode"
}

/// Whether the option `key` never has a row here: nothing reads it, it changes nothing, or it is not offered for now.
fn without_row(key: &str) -> bool {
    WITHOUT_READER.contains(&key) || without_effect(key) || larp_game::settings::hidden(key)
}

/// The untested options' tabs, by their keys.
const UNTESTED_TABS: [&str; 4] = ["look.tab.quality", "look.tab.shadows", "look.tab.textures", "look.tab.water"];

fn untested_tab(key: &str) -> usize {
    if key.contains("shadow") || key.starts_with("rt_") {
        1
    } else if key.starts_with("water") || key.starts_with("volumetrics") {
        3
    } else if key.starts_with("tex_")
        || key.contains("lod")
        || key.contains("texture")
        || key.contains("mip")
        || key.contains("cull")
        || key.contains("decoration")
        || key == "object_detail_distance"
    {
        2
    } else {
        0
    }
}

/// The tabs with the rows that do something as the others stand.
fn tabs(s: &State) -> Vec<Tab> {
    let mut tabs = all_tabs(s);
    let whole = s.menu.look.whole.get();
    for t in &mut tabs {
        for section in &mut t.sections {
            section.items.retain(|i| match *i {
                Item::Opt(o) => !never_shown(&s.opts[o]) && (whole || idle_by(s, i).is_none()),
                // (Fixed by the variable, the row above says the size.)
                Item::Size(o) => !never_shown(&s.opts[o]) && (whole || idle_by(s, i).is_none()) && s.opts[o].env.is_none(),
                // Nothing for it to do with frame generation off, nor with XeSS's, for which the file has the layer's own off.
                Item::Start(i) if super::extra::STARTS[i].key == super::extra::FG_QUEUE => whole || is_on(s, "frame_generation") != Some(false),
                // (One that is on stays in sight, with the note why it does nothing, until it is turned off.)
                Item::Start(i) if super::extra::STARTS[i].key == super::extra::MFG_UNLOCKER => {
                    super::extra::nvidia() || super::extra::fixed(i) || !super::extra::is_default(s, i)
                }
                _ => true,
            });
        }
        t.sections.retain(|s| !s.items.is_empty());
    }
    tabs
}

/// The tabs with the options there are, every option in one of them.
fn all_tabs(s: &State) -> Vec<Tab> {
    let find = |key: &str| s.opts.iter().position(|o| o.def.key == key);
    let mut placed = vec![false; s.opts.len()];
    let mut tabs: Vec<Tab> = LAYOUT
        .iter()
        .map(|(name, sections)| Tab {
            name,
            sections: sections
                .iter()
                .map(|(title, keys)| Section {
                    title,
                    items: keys
                        .iter()
                        .filter_map(|&k| {
                            if k == "*style" {
                                return Some(Item::Style);
                            }
                            if k == "*size" {
                                return find("upscaler_mode").map(Item::Size);
                            }
                            if k == "*see" {
                                return Some(Item::See);
                            }
                            if k == "*text" {
                                return Some(Item::Text);
                            }
                            if k == "*heap" {
                                // NVIDIA's own: no row where no NVIDIA driver
                                // answered at the start (an AMD card).
                                return super::extra::heap().is_some().then_some(Item::Heap);
                            }
                            if k == "*restart" {
                                return Some(Item::Restart);
                            }
                            if k == "*quit" {
                                return Some(Item::Quit);
                            }
                            if k == "*perf_pad" {
                                return Some(Item::PerfPad);
                            }
                            if k == "*restore_launch" {
                                return Some(Item::RestoreLaunch);
                            }
                            if k == "*restore_builtin" {
                                return Some(Item::RestoreBuiltin);
                            }
                            if k == "*export" {
                                return Some(Item::Export);
                            }
                            if k == "*import" {
                                return Some(Item::Import);
                            }
                            if k == "*keyboard_driving" {
                                return Some(Item::KeyboardDriving);
                            }
                            if k == "*profile" {
                                return Some(Item::Profile);
                            }
                            if k == "*binds" {
                                // Stands for every action's row (below).
                                return Some(Item::Bind(usize::MAX));
                            }
                            if k == "*reset_binds" {
                                return Some(Item::ResetBinds);
                            }
                            if let Some(key) = k.strip_prefix('+') {
                                return super::extra::start(key).map(Item::Start);
                            }
                            if k == "*console" {
                                return Some(Item::Console);
                            }
                            let o = find(k)?;
                            placed[o] = true;
                            Some(Item::Opt(o))
                        })
                        .collect(),
                })
                .collect(),
        })
        .collect();
    // Tested options this layout does not name: under "Other" in the first tab.
    let other: Vec<Item> = (0..s.opts.len())
        .filter(|&o| !placed[o] && s.opts[o].def.page == Page::Picture)
        .map(Item::Opt)
        .collect();
    tabs[0].sections.push(Section { title: "look.section.other", items: other });
    let mut untested: Vec<Vec<Item>> = vec![Vec::new(); UNTESTED_TABS.len()];
    for (o, opt) in s.opts.iter().enumerate() {
        if opt.def.page == Page::Untested && !placed[o] {
            untested[untested_tab(opt.def.key)].push(Item::Opt(o));
        }
    }
    // One tab for all of them, a section for each kind, before the last tab.
    let sections = UNTESTED_TABS.iter().zip(untested).map(|(title, items)| Section { title, items }).collect();
    tabs.insert(tabs.len() - 1, Tab { name: "look.tab.untested", sections });
    // Every action of the keyboard, each a row.
    for tab in &mut tabs {
        for section in &mut tab.sections {
            if section.items.contains(&Item::Bind(usize::MAX)) {
                section.items = std::mem::take(&mut section.items)
                    .into_iter()
                    .flat_map(|i| if i == Item::Bind(usize::MAX) { (0..mouse::CONTROLS.len()).map(Item::Bind).collect() } else { vec![i] })
                    .collect();
            }
        }
    }
    for t in &mut tabs {
        t.sections.retain(|s| !s.items.is_empty());
    }
    tabs.retain(|t| !t.sections.is_empty());
    tabs
}

fn rows(tab: &Tab) -> Vec<Item> {
    tab.sections.iter().flat_map(|s| s.items.iter().copied()).collect()
}

fn t(key: &str) -> &str {
    larp_core::i18n::text(key)
}

/// The new look's share of a press: `act`, the actions pressed or repeating.
/// How many values a row has and the index of the one it has, in the order
/// the help lists them; none for a row whose value is not chosen here.
fn values_of(s: &State, item: &Item) -> Option<(usize, usize)> {
    match *item {
        Item::Opt(o) if s.opts[o].env.is_none() => {
            let picks = picks(&s.opts[o]);
            Some((picks.len(), picked_of(&s.opts[o], &picks)))
        }
        Item::Size(o) if s.opts[o].env.is_none() => Some((sizes().count(), size_at(&s.opts[o]))),
        Item::Style => Some((2, usize::from(menu::classic(s)))),
        Item::Text => Some((TEXTS.len(), TEXTS.iter().position(|t| t.0 == text_size(s).0).unwrap_or(0))),
        Item::Heap => {
            let now = super::extra::asked().or(super::extra::heap().flatten());
            Some((super::extra::HEAPS.len(), super::extra::HEAPS.iter().position(|&mb| Some(mb) == now).unwrap_or(0)))
        }
        Item::Start(i) if !super::extra::fixed(i) => {
            let (listed, now) = (super::extra::listed(s, i), super::extra::current(s, i));
            Some((listed.len(), listed.iter().position(|&j| j == now).unwrap_or(0)))
        }
        Item::See => Some((menu::SEES.len(), menu::SEES.iter().position(|&v| v == menu::see(s)).unwrap_or(0))),
        Item::Console if !menu::console_fixed() => Some((2, usize::from(menu::series_s(s)))),
        Item::KeyboardDriving => Some((2, usize::from(mouse::keyboard_driving_wanted()))),
        Item::Profile => Some((mouse::Profile::ALL.len(), mouse::Profile::ALL.iter().position(|&p| p == mouse::profile()).unwrap_or(0))),
        _ => None,
    }
}

/// The row given its value `to`, an index as [`values_of`] counts.
fn set_to(s: &mut State, item: Item, to: usize) {
    match item {
        Item::Opt(o) => {
            let picks = picks(&s.opts[o]);
            if picked_of(&s.opts[o], &picks) != to {
                menu::change(s, o, picks[to]);
            }
        }
        Item::Size(o) => {
            if size_at(&s.opts[o]) != to {
                let to = sizes().nth(to).filter(|&i| Some(i) != default_choice(&s.opts[o]));
                menu::change(s, o, to);
            }
        }
        Item::Style => {
            if (to == 1) != menu::classic(s) {
                menu::switch_style(s);
            }
        }
        Item::Text => menu::set_value(s, "text", (to != 0).then_some(TEXTS[to].0)),
        Item::Heap => {
            let mb = super::extra::HEAPS[to];
            let now = super::extra::asked().or(super::extra::heap().flatten());
            if Some(mb) != now {
                s.menu.note = Some(t(super::extra::ask_heap(s, mb)).to_owned());
            }
        }
        Item::Start(i) => {
            if let Some(&to) = super::extra::listed(s, i).get(to)
                && super::extra::current(s, i) != to
            {
                set_start(s, i, to);
            }
        }
        Item::See => menu::set_see(s, menu::SEES[to]),
        Item::Console => {
            if (to == 1) != menu::series_s(s) {
                menu::switch_console(s);
            }
        }
        Item::KeyboardDriving => menu::set_keyboard_driving(s, to != 0),
        Item::Profile => set_profile(s, mouse::Profile::ALL[to.min(mouse::Profile::ALL.len() - 1)]),
        Item::Restart | Item::Quit | Item::PerfPad | Item::Bind(_) | Item::ResetBinds | Item::Export | Item::Import | Item::RestoreLaunch | Item::RestoreBuiltin => {}
    }
}

/// The answer to Windows' question for the shader heap, if it has come: its note. True if so.
pub(super) fn heap_answered(s: &mut State) -> bool {
    let Some((mb, given)) = super::extra::take_heap_answer(s) else { return false };
    s.menu.note = Some(if given {
        larp_core::i18n::format("look.heap.asked", &[&heap_name(Some(mb))])
    } else {
        t("look.heap.refused").to_owned()
    });
    true
}

/// A start option set by its row; what can crash the game says so as it is turned on.
fn set_start(s: &mut State, i: usize, to: usize) {
    super::extra::set(s, i, to);
    if super::extra::STARTS[i].key == super::extra::FG_QUEUE && to != 0 {
        s.menu.note = Some(t("look.start.fg_present_queue.on").to_owned());
    }
}

/// The controls' profile `p`, saved: every action's key is the profile's (Custom keeps them).
fn set_profile(s: &mut State, p: mouse::Profile) {
    if p == mouse::profile() {
        return;
    }
    s.menu.note = Some(match mouse::set_profile(p) {
        Ok(_) => larp_core::i18n::format("controls.profile.set", &[&profile_name(p)]),
        Err(e) => larp_core::i18n::format("controls.bind.unsaved", &[&profile_name(p), &e]),
    });
}

/// A profile's name in the language shown.
fn profile_name(p: mouse::Profile) -> String {
    t(&format!("controls.profile.{}", p.as_str())).to_owned()
}

/// The performance panel's buttons as the row shows them.
fn perf_pad_value(s: &State) -> String {
    match menu::pad_binding(s).unwrap_or_else(combo::chosen) {
        0 => "...".to_owned(),
        buttons => combo::shown(buttons),
    }
}

/// An action's keys as the row shows them.
fn bind_value(s: &State, i: usize) -> String {
    if menu::rebinding(s) == Some(i) {
        return t("controls.bind.waiting").to_owned();
    }
    let keys = mouse::format_binding(mouse::CONTROLS[i].key);
    if keys == "(unbound)" { t("controls.bind.none").to_owned() } else { keys }
}

/// The new look's share of a press: `act`, the actions pressed or repeating.
/// The mouse over the picture, at shares of its width and height. True if the menu is to be shown
/// again.
pub(super) fn pointer(s: &mut State, x: f32, y: f32, what: Pointer) -> bool {
    let held = s.menu.look.dragging.filter(|_| what == Pointer::Dragged);
    let hit = HITS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|h| match held {
        Some(n) => h.along(n, x),
        None => h.at(x, y),
    });
    point(s, hit, what)
}

fn point(s: &mut State, hit: Option<Hit>, what: Pointer) -> bool {
    let taken = matches!((what, hit), (Pointer::Pressed, Some(Hit::Value(_)))) || s.menu.look.dragging.is_some();
    let news = point_at(s, hit, what);
    settle(s, taken);
    news
}

/// After every press and move: a render size chosen is taken now where the choice was `confirmed` or its rows are left,
/// and not at all while the mouse holds its slider. Else it is a moment after the last change
/// (`larp_gpu::dlss::reset_change_tuned`): taking it is a stop of the game.
fn settle(s: &mut State, confirmed: bool) {
    if !s.menu.look.unsettled {
        return;
    }
    if s.menu.look.dragging.is_some() {
        larp_gpu::dlss::reset_change_held();
    } else if confirmed || !on_size(s) {
        s.menu.look.unsettled = false;
        larp_gpu::dlss::reset_change_settled();
    }
}

/// Whether the row picked is the upscaler's mode or its render size.
fn on_size(s: &State) -> bool {
    let tabs = tabs(s);
    let tab = s.menu.look.tab.min(tabs.len() - 1);
    let list = rows(&tabs[tab]);
    let at = s.menu.look.row.get(tab).copied().unwrap_or(0).min(list.len().saturating_sub(1));
    matches!(list.get(at), Some(&(Item::Opt(o) | Item::Size(o))) if s.opts[o].def.target == Target::UpscalerScale)
}

/// The menu closes: a render size chosen in it is taken now.
pub(super) fn leave(s: &mut State) {
    s.menu.look.dragging = None;
    settle(s, true);
}

/// The mouse holds no slider any more though nothing said so: the button was let go over another window.
pub(super) fn let_go_unseen(s: &mut State) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
    // SAFETY: plain queries. (Both: Windows can have them swapped.)
    let up = |key| unsafe { GetAsyncKeyState(i32::from(key)) } >= 0;
    if s.menu.look.dragging.is_some() && up(VK_LBUTTON) && up(VK_RBUTTON) {
        leave(s);
    }
}

/// The render size shown as waiting was taken since: the menu is to be shown again.
pub(super) fn was_taken(s: &State) -> bool {
    s.menu.look.waits.get() && !larp_gpu::dlss::scale_waits() && s.menu.look.waits.replace(false)
}

fn point_at(s: &mut State, hit: Option<Hit>, what: Pointer) -> bool {
    let tabs = tabs(s);
    s.menu.look.row.resize(tabs.len(), 0);
    let tab = s.menu.look.tab.min(tabs.len() - 1);
    let list = rows(&tabs[tab]);
    let from_pad = std::mem::replace(&mut s.menu.look.pad, false);
    s.menu.look.by_mouse = true;
    // A slider is held from a press on it until the button is let go.
    let held = s.menu.look.dragging.take();
    match (what, hit) {
        (Pointer::Dragged, Some(Hit::Set(n, k))) if held == Some(n) => {
            s.menu.look.dragging = held;
            slide_to(s, list.get(n).copied(), k) || from_pad
        }
        (Pointer::Dragged, _) => from_pad,
        // A value is being chosen: the mouse goes over its list only.
        (Pointer::Moved, Some(Hit::Value(k))) if s.menu.look.choosing.is_some() => s.menu.look.choosing.replace(k) != Some(k) || from_pad,
        (Pointer::Moved, Some(Hit::Row(n) | Hit::Step(n, _) | Hit::Act(n) | Hit::Set(n, _))) if s.menu.look.choosing.is_none() => {
            let to = n.min(list.len().saturating_sub(1));
            let moved = std::mem::replace(&mut s.menu.look.row[tab], to) != to;
            if moved {
                s.menu.note = None;
            }
            moved || from_pad
        }
        (Pointer::Moved, _) => from_pad,
        (Pointer::Pressed, Some(Hit::Foot(key))) => {
            act_on(
                s,
                match key {
                    'Y' => RESET_ALL,
                    'X' => RESET,
                    'T' => NEXT_PAGE,
                    'A' => CONFIRM,
                    _ => BACK,
                },
            );
            true
        }
        (Pointer::Pressed, _) if s.menu.look.ask_reset => from_pad,
        (Pointer::Pressed, Some(Hit::Value(k))) => {
            let item = list.get(s.menu.look.row[tab]).copied();
            s.menu.look.choosing = None;
            if let Some(item) = item
                && values_of(s, &item).is_some_and(|(n, _)| k < n)
            {
                s.menu.note = None;
                set_to(s, item, k);
            }
            true
        }
        // Beside the list of values: it is left, nothing else.
        (Pointer::Pressed, _) if s.menu.look.choosing.take().is_some() => true,
        (Pointer::Pressed, Some(Hit::Tab(to))) => {
            s.menu.note = None;
            s.menu.look.tab = to.min(tabs.len() - 1);
            true
        }
        (Pointer::Pressed, Some(Hit::Turn(next))) => {
            act_on(s, if next { NEXT_PAGE } else { PREV_PAGE });
            true
        }
        (Pointer::Pressed, Some(Hit::Row(n) | Hit::Step(n, _) | Hit::Act(n) | Hit::Set(n, _))) => {
            let to = n.min(list.len().saturating_sub(1));
            if std::mem::replace(&mut s.menu.look.row[tab], to) != to {
                s.menu.note = None;
            }
            match hit {
                Some(Hit::Step(_, next)) => act_on(s, if next { RIGHT } else { LEFT }),
                Some(Hit::Act(_)) => act_on(s, CONFIRM),
                Some(Hit::Set(_, k)) => {
                    s.menu.look.dragging = Some(to);
                    slide_to(s, list.get(to).copied(), k);
                }
                // On the row's name: it is picked, and stays as it is.
                _ => {}
            }
            true
        }
        (Pointer::Wheel(n), _) if s.menu.look.choosing.is_some() => {
            let count = list.get(s.menu.look.row[tab]).and_then(|i| values_of(s, i)).map_or(1, |v| v.0) as i32;
            let now = s.menu.look.choosing.map_or(0, |k| k as i32);
            s.menu.look.choosing = Some((now - n).clamp(0, count - 1) as usize);
            true
        }
        (Pointer::Wheel(n), Some(Hit::List | Hit::Row(_) | Hit::Step(..) | Hit::Act(_) | Hit::Set(..))) if !s.menu.look.ask_reset => {
            let lines = lines_of(&tabs[tab]);
            let place = Rows::new(&lines);
            let mut scrolls = s.menu.look.scroll.borrow_mut();
            scrolls.resize(tabs.len(), 0.0);
            let now = scrolls[tab];
            let to = place.clamped(now - n as f32 * ROW);
            if (to - now).abs() < 0.5 {
                return from_pad;
            }
            scrolls[tab] = to;
            drop(scrolls);
            // The row picked stays in sight.
            let at = place.nearest_shown(to, s.menu.look.row[tab]);
            if std::mem::replace(&mut s.menu.look.row[tab], at) != at {
                s.menu.note = None;
            }
            true
        }
        _ => from_pad,
    }
}

/// The slider of `item` at its value `to`. Whether it was at another.
fn slide_to(s: &mut State, item: Option<Item>, to: usize) -> bool {
    let Some(item) = item else { return false };
    let moved = values_of(s, &item).is_some_and(|(n, now)| to < n && to != now);
    if moved {
        s.menu.note = None;
        set_to(s, item, to);
    }
    moved
}

/// Whether the option's row is a slider.
fn is_slider(opt: &super::Opt) -> bool {
    matches!(opt.def.target, Target::FrameGeneration | Target::RealFrameCap | Target::FieldOfView | Target::TurningRate) && opt.env.is_none()
}

/// The marked stops of a slider's values, which Enter goes through: off, the targets and the whole multipliers;
/// of the real frame cap those that go well with a target, and some between; of the view's width every one.
fn marks(opt: &super::Opt, picks: &[super::Pick]) -> Vec<usize> {
    let marked = |v: f64| match opt.def.target {
        Target::RealFrameCap => [15.0, 20.0, 25.0, 30.0, 40.0, 50.0, 60.0].contains(&v),
        Target::TurningRate => v % 25.0 == 0.0,
        // (Whole numbers, the view's width among them.)
        _ => v.fract() == 0.0,
    };
    (0..picks.len()).filter(|&n| picks[n].is_none_or(|i| marked(opt.def.choices[i].value))).collect()
}

/// The render sizes in the slider's order, the smallest first, as places among the option's choices.
fn sizes() -> impl Iterator<Item = usize> {
    larp_game::settings::RENDER_PERCENTS.filter_map(larp_game::settings::render_choice)
}

/// Where the option's render size is on its slider.
fn size_at(opt: &super::Opt) -> usize {
    let now = opt.wanted.or_else(|| default_choice(opt));
    sizes().position(|i| Some(i) == now).unwrap_or(0)
}

/// A row's height in the list, and what is before a heading but the first.
const ROW: f32 = 68.0;
const HEADING_GAP: f32 = 30.0;
/// Where the list is shown, from top to bottom, in the reference's pixels.
const LIST: (f32, f32) = (171.0, 850.0);

/// A tab's lines, in order: true for a heading.
fn lines_of(tab: &Tab) -> Vec<bool> {
    tab.sections.iter().flat_map(|s| std::iter::once(true).chain(s.items.iter().map(|_| false))).collect()
}

/// Where a list's lines are before it is scrolled.
struct Rows {
    /// Each line's top and bottom, and whether it is a heading.
    lines: Vec<(f32, f32, bool)>,
}

impl Rows {
    fn new(headings: &[bool]) -> Rows {
        let mut y = LIST.0;
        let lines = headings
            .iter()
            .enumerate()
            .map(|(i, &heading)| {
                if heading && i > 0 {
                    y += HEADING_GAP;
                }
                y += ROW;
                (y - ROW, y, heading)
            })
            .collect();
        Rows { lines }
    }

    fn end(&self) -> f32 {
        self.lines.last().map_or(LIST.0, |l| l.1)
    }

    fn clamped(&self, scroll: f32) -> f32 {
        scroll.clamp(0.0, (self.end() - LIST.1).max(0.0))
    }

    /// `scroll` moved no further than it takes to have line `at` in sight, and with `heading` the
    /// heading too where that is the line before.
    fn keeping(&self, scroll: f32, at: usize, heading: bool) -> f32 {
        let Some(&(top, bottom, _)) = self.lines.get(at) else { return self.clamped(scroll) };
        let top = if heading && at > 0 && self.lines[at - 1].2 { self.lines[at - 1].0 } else { top };
        self.clamped(scroll.max(bottom - LIST.1).min(top - LIST.0))
    }

    /// The row (counted without the headings) in sight at `scroll` that is nearest to `row`.
    fn nearest_shown(&self, scroll: f32, row: usize) -> usize {
        self.lines
            .iter()
            .filter(|l| !l.2)
            .enumerate()
            .filter(|(_, l)| l.0 - scroll >= LIST.0 - 0.5 && l.1 - scroll <= LIST.1 + 0.5)
            .min_by_key(|(n, _)| n.abs_diff(row))
            .map_or(row, |(n, _)| n)
    }
}

pub(super) fn act_on(s: &mut State, act: u32) {
    press(s, act);
    settle(s, act & CONFIRM != 0);
}

fn press(s: &mut State, act: u32) {
    let tabs = tabs(s);
    let n = tabs.len();
    s.menu.look.row.resize(n, 0);
    s.menu.look.tab = s.menu.look.tab.min(n - 1);
    let tab = s.menu.look.tab;
    let list = rows(&tabs[tab]);
    let at = s.menu.look.row[tab].min(list.len().saturating_sub(1));
    let armed = s.menu.note.as_deref() == Some(t("look.restart.again"));
    let prev_note = s.menu.note.take();
    // Reset the tab? Yes or no, nothing else.
    if s.menu.look.ask_reset {
        if act & CONFIRM != 0 {
            // The rows not shown as the others stand too, but not what has no row at all.
            for item in rows(&all_tabs(s)[tab]) {
                match item {
                    Item::Opt(o) if s.opts[o].env.is_none() && !without_row(s.opts[o].def.key) => {
                        let default = s.default_pick(o);
                        menu::change(s, o, default);
                    }
                    Item::Start(i) if !super::extra::fixed(i) && !super::extra::is_default(s, i) => super::extra::set(s, i, 0),
                    Item::PerfPad if combo::chosen() != combo::DEFAULT => menu::set_perf_pad(s, 0),
                    Item::Console if !menu::console_fixed() && menu::value(s, "console").is_some() => menu::set_value(s, "console", None),
                    Item::KeyboardDriving if mouse::keyboard_driving_wanted() != mouse::keyboard_driving_default() => {
                        menu::set_keyboard_driving(s, mouse::keyboard_driving_default());
                    }
                    _ => {}
                }
            }
            s.menu.look.ask_reset = false;
        } else if act & BACK != 0 {
            s.menu.look.ask_reset = false;
        }
        return;
    }
    // Choosing from the row's list: up and down move, Enter takes, back leaves.
    if let Some(k) = s.menu.look.choosing {
        let Some((n, _)) = list.get(at).and_then(|i| values_of(s, i)) else {
            s.menu.look.choosing = None;
            return;
        };
        if act & UP != 0 {
            s.menu.look.choosing = Some((k + n - 1) % n);
        } else if act & DOWN != 0 {
            s.menu.look.choosing = Some((k + 1) % n);
        } else if act & CONFIRM != 0 {
            s.menu.look.choosing = None;
            set_to(s, list[at], k);
        } else if act & BACK != 0 {
            s.menu.look.choosing = None;
        }
        return;
    }
    if act & UP != 0 {
        s.menu.look.row[tab] = (at + list.len() - 1) % list.len();
    } else if act & DOWN != 0 {
        s.menu.look.row[tab] = (at + 1) % list.len();
    } else if act & PREV_PAGE != 0 {
        s.menu.look.tab = (tab + n - 1) % n;
    } else if act & NEXT_PAGE != 0 {
        s.menu.look.tab = (tab + 1) % n;
    } else if act & RESET_ALL != 0 {
        s.menu.look.ask_reset = true;
    } else if act & CONFIRM != 0
        && let Some((n, now)) = list.get(at).and_then(|i| values_of(s, i))
        && n > 2
        && !matches!(list[at], Item::Opt(o) if is_slider(&s.opts[o]))
        && !matches!(list[at], Item::Size(_))
    {
        s.menu.look.choosing = Some(now);
    } else if act & (LEFT | RIGHT | CONFIRM | RESET) != 0 {
        let back = act & LEFT != 0;
        match list.get(at) {
            Some(Item::Export) => {
                if act & CONFIRM != 0 {
                    s.menu.note = Some(super::share::export(s));
                }
            }
            Some(Item::Import) => {
                if act & CONFIRM != 0 {
                    s.menu.note = Some(super::share::start_import(s));
                }
            }
            Some(item @ (Item::RestoreLaunch | Item::RestoreBuiltin)) => {
                if act & CONFIRM != 0 {
                    let kind = if *item == Item::RestoreLaunch { super::restore::Kind::Launch } else { super::restore::Kind::Builtin };
                    let again = t(kind.again()).to_owned();
                    s.menu.note = Some(if prev_note.as_deref() == Some(again.as_str()) { super::restore::run(s, kind) } else { again });
                }
            }
            // (Enter only has it taken at once; the row above goes from mode to mode.)
            Some(&Item::Size(o)) => {
                if act & RESET != 0 {
                    let default = s.default_pick(o);
                    menu::change(s, o, default);
                } else if act & CONFIRM == 0 {
                    let now = size_at(&s.opts[o]);
                    set_to(s, Item::Size(o), if back { now.saturating_sub(1) } else { (now + 1).min(sizes().count() - 1) });
                }
            }
            Some(Item::Restart) => {
                if act & CONFIRM != 0 {
                    if !armed {
                        s.menu.note = Some(t("look.restart.again").to_owned());
                    } else {
                        s.menu.note = Some(t(super::extra::restart()).to_owned());
                    }
                }
            }
            Some(Item::Quit) => {
                if act & CONFIRM != 0 {
                    let again = t("look.quit.again");
                    s.menu.note = Some(if prev_note.as_deref() == Some(again) { t(super::extra::quit()) } else { again }.to_owned());
                }
            }
            Some(Item::PerfPad) => {
                if act & CONFIRM != 0 {
                    menu::start_pad_bind(s);
                } else if act & RESET != 0 {
                    menu::set_perf_pad(s, 0);
                }
            }
            Some(Item::Style) => {
                if act & RESET == 0 || menu::classic(s) {
                    menu::switch_style(s);
                }
            }
            Some(Item::Text) => {
                let now = TEXTS.iter().position(|t| t.0 == text_size(s).0).unwrap_or(0);
                let n = TEXTS.len();
                let to = if act & RESET != 0 { 0 } else if back { (now + n - 1) % n } else { (now + 1) % n };
                menu::set_value(s, "text", (to != 0).then_some(TEXTS[to].0));
            }
            Some(Item::Heap) => {
                if act & RESET == 0 {
                    let now = super::extra::asked().or(super::extra::heap().flatten());
                    let to = match now {
                        Some(1024) if !back => 2048,
                        Some(2048) if back => 1024,
                        Some(mb @ (1024 | 2048)) => mb,
                        _ => if back { 2048 } else { 1024 },
                    };
                    if Some(to) != now {
                        s.menu.note = Some(t(super::extra::ask_heap(s, to)).to_owned());
                    }
                }
            }
            Some(&Item::Start(i)) if super::extra::fixed(i) => {
                s.menu.note = Some(t("look.start.fixed").to_owned());
            }
            Some(&Item::Start(i)) => {
                let listed = super::extra::listed(s, i);
                let (n, now) = (listed.len(), super::extra::current(s, i));
                let now = listed.iter().position(|&j| j == now).unwrap_or(0);
                let to = if act & RESET != 0 { 0 } else if back { (now + n - 1) % n } else { (now + 1) % n };
                set_start(s, i, listed[to]);
            }
            Some(Item::See) => {
                let now = menu::SEES.iter().position(|&v| v == menu::see(s)).unwrap_or(2);
                let count = menu::SEES.len();
                let to = if act & RESET != 0 {
                    menu::SEE_DEFAULT
                } else {
                    menu::SEES[if back { (now + count - 1) % count } else { (now + 1) % count }]
                };
                menu::set_see(s, to);
            }
            Some(Item::Console) if menu::console_fixed() => {
                s.menu.note = Some(t("look.console.cli").to_owned());
            }
            Some(Item::Console) => {
                if act & RESET == 0 || menu::series_s(s) {
                    menu::switch_console(s);
                }
            }
            Some(Item::KeyboardDriving) => {
                let now = usize::from(mouse::keyboard_driving_wanted());
                let to = if act & RESET != 0 { usize::from(mouse::keyboard_driving_default()) } else { 1 - now };
                if to != now {
                    menu::set_keyboard_driving(s, to != 0);
                }
            }
            Some(Item::Profile) => {
                let all = mouse::Profile::ALL;
                let now = all.iter().position(|&p| p == mouse::profile()).unwrap_or(0);
                let to = if act & RESET != 0 { 0 } else if back { (now + all.len() - 1) % all.len() } else { (now + 1) % all.len() };
                set_profile(s, all[to]);
            }
            Some(&Item::Bind(i)) => {
                if act & CONFIRM != 0 {
                    menu::start_rebind(s, i);
                }
            }
            Some(Item::ResetBinds) => {
                if act & CONFIRM != 0 {
                    s.menu.note = Some(match mouse::reset_defaults() {
                        Ok(_) => t("controls.bind.reset.done").to_owned(),
                        Err(e) => larp_core::i18n::format("controls.bind.unsaved", &[&t("controls.bind.reset.label"), &e]),
                    });
                }
            }
            Some(&Item::Opt(o)) => match s.opts[o].def.env.filter(|_| s.opts[o].env.is_some()) {
                Some(var) => s.menu.note = Some(larp_core::i18n::format("menu.note.fixed_by_env", &[&var])),
                None if act & RESET != 0 => {
                    let default = s.default_pick(o);
                    menu::change(s, o, default);
                }
                None => {
                    if let Some((count, now)) = values_of(s, &Item::Opt(o)) {
                        if is_slider(&s.opts[o]) {
                            // It stops at its ends; Enter goes on to the next mark, and round.
                            let to = if act & CONFIRM != 0 {
                                marks(&s.opts[o], &picks(&s.opts[o])).into_iter().find(|&m| m > now).unwrap_or(0)
                            } else if back {
                                now.saturating_sub(1)
                            } else {
                                (now + 1).min(count - 1)
                            };
                            return set_to(s, Item::Opt(o), to);
                        }
                        set_to(s, Item::Opt(o), if back { (now + count - 1) % count } else { (now + 1) % count });
                    }
                }
            },
            None => {}
        }
    } else if act & BACK != 0 {
        menu::close(s);
    }
}

/// A row's control at the right of the list.
#[derive(Clone, PartialEq, Debug)]
enum Control {
    /// Off or on, as a switch.
    Switch(bool),
    /// One of a list: the value and both arrows.
    Choice,
    /// One of many in order: the value, a track with a knob on it, and both arrows.
    Slider { at: usize, marks: Vec<usize> },
    /// A pad's buttons, each in a box of its own; `listening`: they are waited for.
    Caps { names: Vec<&'static str>, listening: bool },
}

/// The boxes of [`Control::Caps`]: their size, the gap between two and where the last one ends.
const CAP: (f32, f32, f32) = (46.0, 12.0, 931.0);

/// Where the box `n` of [`Control::Caps`] begins.
fn cap_from(n: usize) -> f32 {
    CAP.2 - CAP.0 - (combo::MOST - 1 - n) as f32 * (CAP.0 + CAP.1)
}

/// A slider's track, from its first value to its last, in the reference's pixels.
const TRACK: (f32, f32) = (560.0, 850.0);

/// Where the values of a slider with these marks are on its track, 0 to 1. A step between two marks
/// side by side is as wide as three others, so that they can be hit.
fn stops(count: usize, marks: &[usize]) -> Vec<f32> {
    let mut at = vec![0.0f32];
    for n in 1..count {
        let wide = marks.contains(&n) && marks.contains(&(n - 1));
        at.push(at[n - 1] + if wide { 3.0 } else { 1.0 });
    }
    let end = at[at.len() - 1].max(1.0);
    at.iter().map(|x| x / end).collect()
}

/// A line of the list as it is laid out.
#[derive(Clone)]
enum Line {
    Heading(String),
    /// `values`: how many there are to choose from (the arrows are there for more than one).
    Row { label: String, value: String, values: Vec<String>, control: Control, dim: bool, pending: bool },
}

/// What the picture shows, read from the state under its lock, so that the
/// painting (at the present) needs nothing of it.
#[derive(Clone)]
struct View {
    chinese: bool,
    title: String,
    tabs: Vec<String>,
    tab: usize,
    lines: Vec<Line>,
    picked: usize,
    /// What the rows weigh on performance.
    impact: meter::Impacts,
    /// How far the list is scrolled.
    scroll: f32,
    /// Whether the values at the right can be pressed.
    pressable: bool,
    help_title: String,
    help_text: String,
    options: Vec<(String, bool)>,
    /// The option the cursor is on while a value is chosen from the list.
    pub(super) choosing: Option<usize>,
    notes: Vec<String>,
    foot_note: Option<String>,
    pad: bool,
    ask_reset: bool,
    see: u8,
    /// The text's own scale (letters and button prompts, not the layout).
    text: f32,
    words: Words,
}

/// The look's own words in the language shown.
#[derive(Clone)]
struct Words {
    options: String,
    buttons: [(String, char); 5],
    reset_title: String,
    reset_text: String,
    yes: String,
    no: String,
}

fn upper(text: &str, chinese: bool) -> String {
    if chinese { text.to_owned() } else { text.to_uppercase() }
}

/// The sizes of the new look's text: kept value, message key, scale (as Darner's).
const TEXTS: [(&str, &str, f32); 4] =
    [("small", "look.text.small", 1.0), ("medium", "look.text.medium", 1.12), ("large", "look.text.large", 1.25), ("xlarge", "look.text.xlarge", 1.4)];

fn text_size(s: &State) -> (&'static str, &'static str, f32) {
    let kept = menu::value(s, "text");
    TEXTS.iter().copied().find(|t| Some(t.0) == kept.as_deref()).unwrap_or(TEXTS[0])
}

/// The text size kept in the menu's file, by its name (`small` when none).
pub(super) fn text_name(s: &State) -> &'static str {
    text_size(s).0
}

/// The names of the text sizes, the default first.
pub(super) fn text_names() -> Vec<&'static str> {
    TEXTS.iter().map(|t| t.0).collect()
}

fn heap_name(mb: Option<u32>) -> String {
    match mb {
        Some(mb) => format!("{mb} MiB"),
        None => format!("512 MiB ({})", t("look.heap.driver_default")),
    }
}

fn console_name(series_s: bool) -> &'static str {
    if series_s { "Xbox Series S" } else { "Xbox Series X" }
}

fn view(s: &State) -> View {
    let chinese = larp_core::i18n::language().starts_with("zh");
    let tabs = tabs(s);
    let tab = s.menu.look.tab.min(tabs.len() - 1);
    let list = rows(&tabs[tab]);
    let at = s.menu.look.row.get(tab).copied().unwrap_or(0).min(list.len().saturating_sub(1));
    let style_words = [t("look.menu_style.new").to_owned(), t("look.menu_style.classic").to_owned()];
    let console_words = [console_name(false).to_owned(), console_name(true).to_owned()];
    let mut lines = Vec::new();
    let mut picked = 0;
    let mut n = 0;
    let mut pending_any = false;
    let size_waits = larp_gpu::dlss::scale_waits();
    s.menu.look.waits.set(size_waits);
    for section in &tabs[tab].sections {
        lines.push(Line::Heading(upper(t(section.title), chinese)));
        for item in &section.items {
            if n == at {
                picked = lines.len();
            }
            n += 1;
            lines.push(match *item {
                Item::Style => Line::Row {
                    label: t("look.menu_style.label").to_owned(),
                    value: style_words[usize::from(menu::classic(s))].clone(),
                    values: style_words.to_vec(),
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Profile => {
                    let names: Vec<String> = mouse::Profile::ALL.iter().map(|&p| profile_name(p)).collect();
                    Line::Row {
                        label: t("controls.profile.label").to_owned(),
                        value: profile_name(mouse::profile()),
                        values: names,
                        control: Control::Choice,
                        dim: false,
                        pending: false,
                    }
                }
                Item::Bind(i) => {
                    let value = bind_value(s, i);
                    Line::Row {
                        label: menu::bind_label(i),
                        values: vec![value.clone()],
                        value,
                        control: Control::Choice,
                        dim: false,
                        pending: menu::rebinding(s) == Some(i),
                    }
                }
                Item::ResetBinds => Line::Row {
                    label: t("controls.bind.reset.label").to_owned(),
                    value: t("controls.bind.reset.value").to_owned(),
                    values: vec![t("controls.bind.reset.value").to_owned()],
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::RestoreLaunch | Item::RestoreBuiltin => {
                    let which = if *item == Item::RestoreLaunch { "launch" } else { "builtin" };
                    Line::Row {
                        label: t(&format!("look.defaults.{which}.label")).to_owned(),
                        value: t("look.defaults.value").to_owned(),
                        values: vec![t("look.defaults.value").to_owned()],
                        control: Control::Choice,
                        dim: false,
                        pending: false,
                    }
                }
                Item::Restart => Line::Row {
                    label: t("look.restart.label").to_owned(),
                    value: t("look.restart.value").to_owned(),
                    values: vec![t("look.restart.value").to_owned()],
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Quit => {
                    let value = t("look.quit.value").to_owned();
                    Line::Row {
                        label: t("look.quit.label").to_owned(),
                        values: vec![value.clone()],
                        value,
                        control: Control::Choice,
                        dim: false,
                        pending: false,
                    }
                }
                Item::PerfPad => {
                    let value = perf_pad_value(s);
                    Line::Row {
                        label: t("look.perf_pad.label").to_owned(),
                        values: vec![value.clone()],
                        value,
                        control: Control::Caps {
                            names: combo::names(menu::pad_binding(s).unwrap_or_else(combo::chosen)),
                            listening: menu::pad_binding(s).is_some(),
                        },
                        dim: false,
                        pending: menu::pad_binding(s).is_some(),
                    }
                }
                Item::Export => Line::Row {
                    label: t("look.share.export.label").to_owned(),
                    value: t("look.share.export.value").to_owned(),
                    values: vec![t("look.share.export.value").to_owned()],
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Import => Line::Row {
                    label: t("look.share.import.label").to_owned(),
                    value: t("look.share.import.value").to_owned(),
                    values: vec![t("look.share.import.value").to_owned()],
                    control: Control::Choice,
                    dim: false,
                    pending: super::share::picking(),
                },
                Item::KeyboardDriving => {
                    let on = mouse::keyboard_driving_wanted();
                    let pending = on != crate::vehicle::keyboard_driving();
                    pending_any |= pending;
                    Line::Row {
                        label: t("controls.keyboard_driving.label").to_owned(),
                        value: t(if on { "menu.choice.on" } else { "menu.choice.off" }).to_owned(),
                        values: vec![t("menu.choice.off").to_owned(), t("menu.choice.on").to_owned()],
                        control: Control::Switch(on),
                        dim: false,
                        pending,
                    }
                }
                Item::Text => Line::Row {
                    label: t("look.text.label").to_owned(),
                    value: t(text_size(s).1).to_owned(),
                    values: TEXTS.iter().map(|x| t(x.1).to_owned()).collect(),
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Heap => {
                    let read = super::extra::heap();
                    let pending = super::extra::asked().is_some_and(|a| Some(Some(a)) != read);
                    pending_any |= pending;
                    let shown = super::extra::asked().map(Some).or(read);
                    Line::Row {
                        label: t("look.heap.label").to_owned(),
                        value: if super::extra::heap_waits(s) {
                            t("look.heap.waiting").to_owned()
                        } else {
                            shown.map_or_else(|| t("look.heap.unknown").to_owned(), heap_name)
                        },
                        values: super::extra::HEAPS.iter().map(|&mb| heap_name(Some(mb))).collect(),
                        control: Control::Choice,
                        dim: read.is_none(),
                        pending,
                    }
                }
                Item::Start(i) => {
                    let o = &super::extra::STARTS[i];
                    let at = super::extra::current(s, i);
                    let fixed = super::extra::fixed(i);
                    let values: Vec<String> = super::extra::listed(s, i).iter().map(|&j| super::extra::name(o.values[j].1).to_owned()).collect();
                    let off_on = o.values.len() == 2 && o.values.iter().all(|v| v.1.starts_with("menu.choice.o"));
                    // Kept for the next start: differs from what this run started with.
                    // (The performance panel changed at once.)
                    let pending = o.store == super::extra::Store::Menu && o.key != super::extra::PERF_OVERLAY && s.launch.starts.get(i).is_some_and(|&was| was != at);
                    pending_any |= pending;
                    Line::Row {
                        label: t(&format!("look.start.{}.label", o.key)).to_owned(),
                        value: super::extra::name(o.values[at].1).to_owned(),
                        control: if off_on { Control::Switch(o.values[at].0 == "1") } else { Control::Choice },
                        values,
                        dim: fixed,
                        pending,
                    }
                }
                Item::See => Line::Row {
                    label: t("look.see.label").to_owned(),
                    value: format!("{} %", menu::see(s)),
                    values: menu::SEES.iter().map(|v| format!("{v} %")).collect(),
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Console => {
                    let chosen = menu::series_s(s);
                    let running = crate::console::current() == crate::console::Console::SeriesS;
                    let pending = !menu::console_fixed() && chosen != running;
                    pending_any |= pending;
                    Line::Row {
                        label: t("look.console.label").to_owned(),
                        value: console_words[usize::from(chosen)].clone(),
                        values: console_words.to_vec(),
                        control: Control::Choice,
                        dim: menu::console_fixed(),
                        pending,
                    }
                }
                Item::Size(o) => {
                    let opt = &s.opts[o];
                    let choices = opt.def.choices;
                    let values: Vec<String> = sizes()
                        .map(|i| with_size(s, opt, Some(i), format!("{}%", larp_game::settings::render_percent(&choices[i]))))
                        .collect();
                    let at = size_at(opt);
                    let marks = sizes().enumerate().filter(|&(_, i)| larp_game::settings::is_mode(&choices[i])).map(|(n, _)| n).collect();
                    Line::Row {
                        label: t("look.render_size.label").to_owned(),
                        value: values[at].clone(),
                        values,
                        control: Control::Slider { at, marks },
                        dim: false,
                        pending: size_waits || opt.wanted != opt.running && matches!(opt.when(s.live), When::Start(_)),
                    }
                }
                Item::Opt(o) => {
                    let opt = &s.opts[o];
                    let label = menu::setting_label(opt.def).to_owned();
                    match &opt.env {
                        Some((text, _)) => Line::Row {
                            label,
                            value: text.clone(),
                            values: vec![text.clone()],
                            control: Control::Choice,
                            dim: true,
                            pending: false,
                        },
                        None => {
                            let picks = picks(opt);
                            let now = picked_of(opt, &picks);
                            let values: Vec<String> = picks.iter().map(|&p| with_size(s, opt, p, pick_text(opt, p))).collect();
                            let control = if is_slider(opt) {
                                Control::Slider { at: now, marks: marks(opt, &picks) }
                            } else if picks.len() == 2 && is_switch(opt) {
                                Control::Switch(now == 1)
                            } else {
                                Control::Choice
                            };
                            let pending = opt.wanted != opt.running && matches!(opt.when(s.live), When::Start(_));
                            pending_any |= pending;
                            let pending = pending || size_waits && opt.def.target == Target::UpscalerScale;
                            let value = values[now].clone();
                            Line::Row { label, value, values, control, dim: false, pending }
                        }
                    }
                }
            });
        }
    }
    let (help_title, help_text, options, mut notes) = match list.get(at) {
        Some(Item::Style) => (
            t("look.menu_style.label").to_owned(),
            t("look.menu_style.about").to_owned(),
            vec![(style_words[0].clone(), !menu::classic(s)), (style_words[1].clone(), menu::classic(s))],
            Vec::new(),
        ),
        Some(item @ (Item::RestoreLaunch | Item::RestoreBuiltin)) => {
            let which = if *item == Item::RestoreLaunch { "launch" } else { "builtin" };
            (
                t(&format!("look.defaults.{which}.label")).to_owned(),
                t(&format!("look.defaults.{which}.about")).to_owned(),
                Vec::new(),
                Vec::new(),
            )
        }
        Some(Item::Restart) => (
            t("look.restart.label").to_owned(),
            t("look.restart.about").to_owned(),
            Vec::new(),
            Vec::new(),
        ),
        Some(Item::Quit) => (
            t("look.quit.label").to_owned(),
            t("look.quit.about").to_owned(),
            Vec::new(),
            Vec::new(),
        ),
        Some(Item::PerfPad) => (
            t("look.perf_pad.label").to_owned(),
            t("look.perf_pad.about").to_owned(),
            Vec::new(),
            vec![format!("\t{}", larp_core::i18n::format("controls.bind.now", &[&perf_pad_value(s)]))],
        ),
        Some(Item::Export) => (
            t("look.share.export.label").to_owned(),
            larp_core::i18n::format("look.share.export.about", &[&super::share::FILE_NAME]),
            Vec::new(),
            Vec::new(),
        ),
        Some(Item::Import) => (
            t("look.share.import.label").to_owned(),
            t("look.share.import.about").to_owned(),
            Vec::new(),
            Vec::new(),
        ),
        Some(Item::Profile) => (
            t("controls.profile.label").to_owned(),
            t("controls.profile.about").to_owned(),
            mouse::Profile::ALL.iter().map(|&p| (profile_name(p), p == mouse::profile())).collect(),
            Vec::new(),
        ),
        Some(&Item::Bind(i)) => (
            menu::bind_label(i),
            menu::bind_about(i),
            Vec::new(),
            vec![t("controls.bind.how").to_owned(), format!("\t{}", larp_core::i18n::format("controls.bind.now", &[&bind_value(s, i)]))],
        ),
        Some(Item::ResetBinds) => (
            t("controls.bind.reset.label").to_owned(),
            t("controls.bind.reset.about").to_owned(),
            Vec::new(),
            Vec::new(),
        ),
        Some(Item::KeyboardDriving) => (
            t("controls.keyboard_driving.label").to_owned(),
            t("controls.about.keyboard_driving").to_owned(),
            vec![
                (t("menu.choice.off").to_owned(), !mouse::keyboard_driving_wanted()),
                (t("menu.choice.on").to_owned(), mouse::keyboard_driving_wanted()),
            ],
            Vec::new(),
        ),
        Some(Item::Text) => (
            t("look.text.label").to_owned(),
            t("look.text.about").to_owned(),
            TEXTS.iter().map(|x| (t(x.1).to_owned(), x.0 == text_size(s).0)).collect(),
            Vec::new(),
        ),
        Some(Item::Heap) => {
            let read = super::extra::heap();
            let mut notes = vec![t("look.heap.admin").to_owned()];
            if read.is_none() {
                notes.push(t("look.heap.unknown").to_owned());
            }
            if let Some(a) = super::extra::asked() {
                notes.push(format!("\t{}", larp_core::i18n::format("look.heap.asked", &[&heap_name(Some(a))])));
            }
            (
                t("look.heap.label").to_owned(),
                t("look.heap.about").to_owned(),
                super::extra::HEAPS.iter().map(|&mb| (heap_name(Some(mb)), read == Some(Some(mb)))).collect(),
                notes,
            )
        }
        Some(&Item::Start(i)) => {
            let o = &super::extra::STARTS[i];
            let at = super::extra::current(s, i);
            let mut notes = Vec::new();
            if o.key != super::extra::PERF_OVERLAY {
                notes.push(t("look.console.next").to_owned());
            }
            if super::extra::fixed(i) {
                notes.push(larp_core::i18n::format("look.start.fixed_by", &[&o.first.unwrap_or("")]));
            }
            if o.key == super::extra::FG_QUEUE && let Some(dll) = larp_gpu::other_dxgi() {
                notes.push(larp_core::i18n::format("look.start.fg_present_queue.other_dxgi", &[&dll]));
            }
            if o.key == super::extra::MFG_UNLOCKER
                && (!super::extra::nvidia() || larp_core::mfg::NOT_FOR_CARD.load(std::sync::atomic::Ordering::Relaxed))
            {
                notes.push(t("look.start.mfg_unlocker.not_nvidia").to_owned());
            }
            (
                t(&format!("look.start.{}.label", o.key)).to_owned(),
                t(&format!("look.start.{}.about", o.key)).to_owned(),
                super::extra::listed(s, i).iter().map(|&j| (super::extra::name(o.values[j].1).to_owned(), j == at)).collect(),
                notes,
            )
        }
        Some(Item::See) => (
            t("look.see.label").to_owned(),
            t("look.see.about").to_owned(),
            menu::SEES.iter().map(|&v| (format!("{v} %"), v == menu::see(s))).collect(),
            Vec::new(),
        ),
        Some(Item::Console) => {
            let chosen = menu::series_s(s);
            let running = crate::console::current() == crate::console::Console::SeriesS;
            let mut notes = vec![t("look.console.next").to_owned()];
            if menu::console_fixed() {
                notes.push(t("look.console.cli").to_owned());
            }
            notes.push(format!("\t{}", larp_core::i18n::format("menu.status.this_run", &[&console_name(running)])));
            (
                t("look.console.label").to_owned(),
                t("look.console.about").to_owned(),
                vec![(console_words[0].clone(), !chosen), (console_words[1].clone(), chosen)],
                notes,
            )
        }
        Some(&(item @ (Item::Opt(o) | Item::Size(o)))) => {
            let opt = &s.opts[o];
            let size = item == Item::Size(o);
            let picks = picks(opt);
            let now = picked_of(opt, &picks);
            let options: Vec<(String, bool)> = picks
                .iter()
                .enumerate()
                .map(|(n, &p)| {
                    let text = with_size(s, opt, p, pick_text(opt, p)).replace(" × ", "×");
                    // Which one is the default, where it has no line of its own.
                    let own_line = p.is_none() && default_choice(opt).is_none();
                    let text = if own_line || !is_default(opt, p) { text } else { format!("{text} · {}", t("menu.value.default")) };
                    (text, n == now)
                })
                .collect();
            // A slider shows its own; a list of them all would fill the page.
            // (Nor is there anything to choose where a variable fixes it; the note below says its value.)
            let options = if size || is_slider(opt) || opt.env.is_some() { Vec::new() } else { options };
            let mut notes = Vec::new();
            if opt.def.target == Target::FrameGeneration && is_slider(opt) && !larp_gpu::dlssfg::makes_any_rate() && !larp_gpu::dlssfg::on_vulkan() {
                let kind = opt_of(s, "frame_generator").map_or("", |o| menu::setting_label(o.def));
                let targets = larp_gpu::dlssfg::makes_rate(30.0);
                let key = if targets { "look.slider.steps_need_mvfg" } else { "look.slider.needs_mvfg" };
                notes.push(larp_core::i18n::format(key, &[&kind]));
            }
            if super::small_card() {
                match opt.def.key {
                    "frame_generation" | "frame_generator" => notes.push(t("look.note.small_card.frame_generation").to_owned()),
                    "upscaler_mode" => notes.push(t("look.note.small_card.upscaler").to_owned()),
                    _ => {}
                }
            }
            if opt.env.is_none() && matches!(opt.def.key, "upscaler" | "upscaler_mode") {
                let (w, h) = output_size(s);
                notes.push(larp_core::i18n::format("look.res.output", &[&format!("{w} × {h}")]));
            }
            match (&opt.env, opt.def.env) {
                (Some((text, _)), Some(var)) => notes.push(larp_core::i18n::format("menu.effect.env", &[&var, text])),
                _ => {
                    let when = opt.when(s.live);
                    let soon = matches!(when, When::Now | When::Reset);
                    let running = if opt.wanted != opt.running && !soon {
                        larp_core::i18n::format("menu.status.this_run", &[&capital(&pick_text(opt, opt.running))])
                    } else {
                        super::ours_status(opt.def.target)
                    };
                    // A line after a tab: plain help under the note, in the text's colour.
                    // (Why only at the next start is for the log and the file.)
                    let effect = if soon { super::file::when_localized(when) } else { t("look.console.next").to_owned() };
                    notes.push(format!("{effect}\t{running}"));
                }
            }
            if s.manager.is_none() && opt.def.target.in_block() {
                notes.push(t("menu.status.no_hooks").to_owned());
            }
            let (label, about) = if size {
                (t("look.render_size.label"), t("look.render_size.about"))
            } else {
                (menu::setting_label(opt.def), menu::setting_about(opt.def))
            };
            (label.to_owned(), about.to_owned(), options, notes)
        }
        None => (String::new(), String::new(), Vec::new(), Vec::new()),
    };
    let impact = meter::of(s, &tabs[tab], at);
    if impact.unmeasured() && matches!(list.get(at), Some(&Item::Opt(o)) if s.opts[o].def.page == Page::Untested) {
        notes.push(format!("\t{}", t("menu.page.untested")));
    }
    for l in &mut lines {
        if let Line::Row { value, values, .. } = l {
            *value = capital(value);
            values.iter_mut().for_each(|v| *v = capital(v));
        }
    }
    let options = options.into_iter().map(|(o, now)| (capital(&o), now)).collect();
    let foot_note = match &s.menu.note {
        Some(note) => Some(note.clone()),
        None if pending_any => Some(t("look.pending_restart").to_owned()),
        None => None,
    };
    let place = Rows::new(&lines_of(&tabs[tab]));
    let mut scrolls = s.menu.look.scroll.borrow_mut();
    scrolls.resize(tabs.len(), 0.0);
    scrolls[tab] = place.keeping(scrolls[tab], picked, !s.menu.look.by_mouse);
    let scroll = scrolls[tab];
    drop(scrolls);
    let pressable = list.get(at).is_some_and(|i| values_of(s, i).is_some());
    View {
        impact,
        scroll,
        pressable,
        chinese,
        title: t("look.title").to_owned(),
        tabs: tabs.iter().map(|t_| upper(t(t_.name), chinese)).collect(),
        tab,
        lines,
        picked,
        help_title: upper(&help_title, chinese),
        help_text,
        options,
        choosing: s.menu.look.choosing,
        notes,
        foot_note,
        pad: s.menu.look.pad,
        ask_reset: s.menu.look.ask_reset,
        see: menu::see(s),
        text: text_size(s).2,
        words: Words {
            options: t("look.options").to_owned(),
            buttons: [
                (upper(t("look.foot.reset_all"), chinese), 'Y'),
                (upper(t("look.foot.reset_default"), chinese), 'X'),
                (upper(t("look.foot.switch_tab"), chinese), 'T'),
                (upper(t("look.foot.select"), chinese), 'A'),
                (upper(t("look.foot.back"), chinese), 'B'),
            ],
            reset_title: upper(t("look.reset.title"), chinese),
            reset_text: t("look.reset.text").to_owned(),
            yes: upper(t("look.reset.yes"), chinese),
            no: upper(t("look.reset.no"), chinese),
        },
    }
}

fn opt_of<'a>(s: &'a State, key: &str) -> Option<&'a super::Opt> {
    s.opts.iter().find(|o| o.def.key == key)
}

/// The value an option has in the file (the environment's first), if any.
fn value_of(opt: &super::Opt) -> Option<f64> {
    match &opt.env {
        Some((_, v)) => Some(*v),
        None => opt.wanted.map(|i| opt.def.choices[i].value),
    }
}

/// The output for this run. A pending resolution change leaves the back buffers as they are.
fn output_size(s: &State) -> (u32, u32) {
    match opt_of(s, "resolution").and_then(|o| o.written().or(o.title)) {
        Some(v) => larp_game::settings::size_of(v),
        None if crate::console::current() == crate::console::Console::SeriesS => (1920, 1080),
        None => (3840, 2160),
    }
}

/// Whether DLSS or FSR upscales (the default is the layer's DLSS or FSR).
fn upscaler_on(s: &State) -> bool {
    opt_of(s, "upscaler").and_then(value_of).is_none_or(|v| !larp_game::settings::titles_own_upscaler(v))
}

/// Whether a switch of the title's or of the layer's is on, where that is known.
fn is_on(s: &State, key: &str) -> Option<bool> {
    let opt = opt_of(s, key)?;
    let v = value_of(opt).or_else(|| match opt.def.target.layer_default() {
        Some(_) => default_choice(opt).map(|i| opt.def.choices[i].value),
        None => opt.title,
    })?;
    Some(v != 0.0)
}

/// Of an option that does nothing as another stands, and so has no row in this menu: that other's key.
fn waits_on(s: &State, opt: &super::Opt) -> Option<&'static str> {
    match opt.def.key {
        "upscaler_mode" | "upscaler_sharpening" if !upscaler_on(s) => Some("upscaler"),
        "frame_generator" if is_on(s, "frame_generation") == Some(false) => Some("frame_generation"),
        "motion_blur_scale" | "motion_blur_limit" if is_on(s, "motion_blur") == Some(false) => Some("motion_blur"),
        "sync_interval" if is_on(s, "frame_rate") == Some(true) => Some("frame_rate"),
        _ => None,
    }
}

/// Of a row that has nothing to do as another option stands: that option's key. This menu has no such row;
/// the title's page has it greyed ([`Place::whole`]).
fn idle_by(s: &State, item: &Item) -> Option<&'static str> {
    match *item {
        Item::Opt(o) | Item::Size(o) => waits_on(s, &s.opts[o]),
        Item::Start(i) if super::extra::STARTS[i].key == super::extra::FG_QUEUE && is_on(s, "frame_generation") == Some(false) => {
            Some("frame_generation")
        }
        _ => None,
    }
}

/// Why a row is idle, in words: the option it waits on and the value that has.
fn idle_said(s: &State, by: &str) -> String {
    let Some(opt) = opt_of(s, by) else { return String::new() };
    let value = match &opt.env {
        Some((text, _)) => text.clone(),
        None => {
            let picks = picks(opt);
            picks.get(picked_of(opt, &picks)).map_or_else(String::new, |&pick| pick_text(opt, pick))
        }
    };
    larp_core::i18n::format("look.note.idle", &[&menu::setting_label(opt.def), &value])
}

/// Whether the option has no row whatever the others are: nothing reads it, or it does nothing on this card.
fn never_shown(opt: &super::Opt) -> bool {
    const AMD: u32 = 0x1002;
    match opt.def.key {
        // (Shown too where a program beside the game, such as OptiScaler, makes the card pass
        // for NVIDIA's: it takes Reflex over.)
        "reflex" => larp_gpu::card_goes_as_nvidia() == Some(false),
        "antilag2" => larp_gpu::card_vendor().is_some_and(|v| v != AMD),
        "field_of_view" => crate::fov::left_out(),
        "managed_loading" => !super::few_processors(),
        key => without_row(key),
    }
}

/// Whether the option's values are off and on.
fn is_switch(opt: &super::Opt) -> bool {
    matches!(opt.def.choices, [off, on] if off.text == "off" && on.text == "on")
}

/// The choice the layer takes for one of its own options left at default, where it is one of them.
pub(super) fn default_choice(opt: &super::Opt) -> Option<usize> {
    let text = match super::layer_default(opt.def.target)? {
        "English" => "en",
        text => text.trim_end_matches(" EV"),
    };
    opt.def.choices.iter().position(|c| c.text == text)
}

/// The values a row offers, in order. One of the layer's options is at its default with the choice
/// that is the default; a switch of the title's has off and on once the title's own value is known;
/// for the others the first value is the default.
fn picks(opt: &super::Opt) -> Vec<super::Pick> {
    // (A saved 3x or 4x stays in the row until another is chosen: the row says what was asked for, the
    // note under it what runs and why, and it counts again with a generator that makes as many. So with a
    // saved generator that cannot run here: it is the choice again on a card, or with files, that it runs on.)
    let kept = |i| matches!(opt.def.target, Target::FrameGeneration | Target::FrameGenerator) && opt.wanted == Some(i);
    let all = (0..opt.def.choices.len()).filter(|&i| super::listed(opt, i) || kept(i));
    match default_choice(opt) {
        // (Its default hangs on the card: what the player picks is written by its name, and holds on any card.)
        _ if opt.def.target == Target::Lighting => all.map(Some).collect(),
        Some(d) => all.map(|i| (i != d).then_some(i)).collect(),
        None if is_switch(opt) && opt.title.is_some() => all.map(Some).collect(),
        None => std::iter::once(None).chain(all.map(Some)).collect(),
    }
}

/// The place in `picks` of the value the option has.
fn picked_of(opt: &super::Opt, picks: &[super::Pick]) -> usize {
    picks
        .iter()
        .position(|&p| p == opt.wanted)
        // The default chosen by its name, or a switch of the title's left as the title has it.
        .or_else(|| match opt.wanted {
            Some(_) => picks.iter().position(Option::is_none),
            None => picks.iter().position(|&p| is_default(opt, p)),
        })
        .unwrap_or(0)
}

/// Whether a value is what the option is at with nothing chosen.
fn is_default(opt: &super::Opt, pick: super::Pick) -> bool {
    match pick {
        None => true,
        Some(i) if opt.def.target == Target::Lighting => default_choice(opt) == Some(i),
        Some(i) => opt.def.target.layer_default().is_none() && opt.title == Some(opt.def.choices[i].value),
    }
}

/// A value of an option in plain words.
fn pick_text(opt: &super::Opt, pick: super::Pick) -> String {
    match pick.or_else(|| default_choice(opt)) {
        Some(i) => choice_text(opt, i),
        None => match opt.def.target {
            Target::Upscaler => t("look.value.dlss_or_fsr").to_owned(),
            Target::FrameGenerator => t("look.value.generator").to_owned(),
            Target::Borderless => t("look.value.window").to_owned(),
            _ if opt.def.key == "taa" && larp_gpu::dlss::external_active() && !super::keep_game_taa() => {
                format!("{} ({})", t("menu.choice.auto"), t("menu.choice.off"))
            }
            _ => match opt.title {
                Some(v) => {
                    let known = opt.def.choices.iter().position(|c| (c.value - v).abs() < 1e-4);
                    let text = known.map_or_else(|| opt.number(v), |i| choice_text(opt, i));
                    format!("{} ({text})", t("look.value.game"))
                }
                None => t("look.value.game").to_owned(),
            },
        },
    }
}

fn choice_text(opt: &super::Opt, i: usize) -> String {
    let c = &opt.def.choices[i];
    match (opt.def.key, c.text) {
        ("upscaler", "off") => t("look.value.own_upscaler").to_owned(),
        ("upscaler", larp_game::settings::TAA_NATIVE) => larp_game::settings::TAA_NATIVE_NAME.to_owned(),
        ("upscaler" | "frame_generator", "xess") => "XeSS".to_owned(),
        ("frame_generator", "helixsr") => super::display_choice(opt.def.target, c.text),
        ("upscaler" | "frame_generator", name) => name.to_uppercase(),
        ("upscaler_sharpening", text) if text != "off" => format!("{:.0}%", c.value * 100.0),
        ("taa", "0") => t("menu.choice.off").to_owned(),
        ("taa", "1") => t("menu.choice.on").to_owned(),
        ("resolution", text) => text.replace('x', " × "),
        ("frame_rate", text) => format!("{text} fps"),
        ("real_frame_cap", text) if text != "off" => format!("{text} fps"),
        ("exposure", text) => format!("{text} EV"),
        ("field_of_view", text) => format!("{text}°"),
        // (In percent on the slider under it.)
        ("upscaler_mode", _) if !larp_game::settings::is_mode(c) => t("menu.choice.custom").to_owned(),
        (_, text) => super::display_choice(opt.def.target, text),
    }
}

/// A value as a row or a list begins it: with a capital.
fn capital(text: &str) -> String {
    let mut rest = text.chars();
    match rest.next() {
        Some('i') if larp_core::i18n::language() == "tr" => format!("İ{}", rest.as_str()),
        Some(c) => c.to_uppercase().chain(rest).collect(),
        None => String::new(),
    }
}

/// The render size of the upscaler's mode, or of the title's own upscaler where none of the layer's is on,
/// after its name: "Off · 1280 × 720".
fn with_size(s: &State, opt: &super::Opt, pick: Option<usize>, text: String) -> String {
    let (w, h) = output_size(s);
    let size = match opt.def.key {
        "upscaler" => pick.and_then(|i| match opt.def.choices[i].text {
            "off" => Some((own_side(w), own_side(h))),
            larp_game::settings::TAA_NATIVE => Some((w, h)),
            _ => None,
        }),
        "upscaler_mode" => {
            let r = match &opt.env {
                Some((_, v)) => *v,
                None => pick.map_or(0.5, |i| opt.def.choices[i].value),
            };
            Some(larp_gpu::dlss::size_of_part(r, w, h))
        }
        _ => None,
    };
    match size {
        Some((a, b)) => format!("{text} · {a} × {b}"),
        None => text,
    }
}

/// One side of what the title's own upscaler renders for an output side `x`: two thirds, the fraction dropped
/// (title+0x7E9440), not on the grid.
fn own_side(x: u32) -> u32 {
    (x as f32 * (2.0 / 3.0)) as u32
}

/// Shows the menu as it stands in the new look, from the next present on.
/// False if it cannot be (the caller shows the classic panel).
pub(super) fn show(s: &State) -> bool {
    if s.opts.is_empty() {
        return false;
    }
    let v = view(s);
    // A first painting here, small, tells whether GDI paints at all.
    if paint(&v, 320, 180).is_none() {
        return false;
    }
    larp_gpu::overlay::show_painted(Arc::new(move |w, h| {
        let (picture, _, parts) = paint_with(&v, w, h, false)?;
        *HITS.lock().unwrap_or_else(|e| e.into_inner()) = Some(Hits { size: (w, h), parts });
        Some(picture)
    }));
    true
}

// ---------------------------------------------------------------- the title's own settings page

/// How a part of a row's help reads, which this menu says with a colour or a weight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    Plain,
    /// What is said beside: the meter's title, where a figure is from, a value the row does not have.
    Quiet,
    /// A head, the meter's word, the value the row has.
    Strong,
    /// The meter's bars that count, and those that do not.
    Accent,
    Off,
    /// Lighter on performance than the default, or than the value set.
    Lighter,
    /// Heavier.
    Heavier,
    /// A note: when a change is taken, what fixes the row.
    Note,
}

impl Tone {
    /// Its colour in this menu, where it is not the text's own, and whether it is heavy.
    pub(crate) fn look(self) -> (Option<Rgb>, bool) {
        match self {
            Tone::Plain => (None, false),
            Tone::Quiet => (Some(SUB), false),
            Tone::Strong => (None, true),
            Tone::Accent => (Some(ACCENT), true),
            Tone::Off => (Some(SWITCH_OFF), true),
            Tone::Lighter => (Some(meter::LIGHTER), false),
            Tone::Heavier | Tone::Note => (Some(NOTE), false),
        }
    }
}

/// A row of a tab in words, as [`view`] shows it: for the title's own settings page (`crate::pausepage`).
pub(crate) struct NativeRow {
    /// The row's item, as [`native_id`] numbers it: the same for as long as the title runs.
    pub(crate) id: u32,
    pub(crate) label: String,
    /// What the help at the right says of it, in lines of parts, each with how it reads: what it weighs on
    /// performance, the help, the values there are to choose from, the notes.
    pub(crate) about: Vec<Vec<(Tone, String)>>,
    /// Of a row that is `fixed`: the note that says why (the last one).
    pub(crate) why: String,
    /// The values in order; one alone for a row that is not changed here.
    pub(crate) values: Vec<String>,
    /// The value it has, an index into `values`.
    pub(crate) at: usize,
    /// It has two values, one of them on: a switch, also while it is not changed (`fixed`).
    pub(crate) switch: bool,
    /// Of a switch: the value it has is the one that is on.
    pub(crate) on: bool,
    /// Fixed by a variable or the command line, or not in use as things are: shown, not changed.
    pub(crate) fixed: bool,
}

pub(crate) struct NativeSection {
    pub(crate) title: String,
    pub(crate) rows: Vec<NativeRow>,
}

/// A tab's sections; its name is in [`native_names`].
pub(crate) struct NativeTab {
    pub(crate) sections: Vec<NativeSection>,
}

/// The number of an item that has a row in the title's page: the ones whose value is one of a list. What is
/// done with a press (a key listened for, a file chosen, two presses to restore) and what is about this menu's
/// own picture stay in this menu alone.
fn native_id(item: Item) -> Option<u32> {
    let small = |n: usize| u32::try_from(n).ok().filter(|&n| n < 0x1000);
    Some(match item {
        Item::Opt(o) => small(o)?,
        Item::Size(o) => 0x1000 | small(o)?,
        Item::Start(i) => 0x2000 | small(i)?,
        Item::Console => 0x3000,
        Item::KeyboardDriving => 0x3001,
        Item::Profile => 0x3002,
        _ => return None,
    })
}

fn native_item(s: &State, id: u32) -> Option<Item> {
    let n = (id & 0xfff) as usize;
    match id & !0xfff {
        0 => (n < s.opts.len()).then_some(Item::Opt(n)),
        0x1000 => (n < s.opts.len()).then_some(Item::Size(n)),
        0x2000 => (n < super::extra::STARTS.len()).then_some(Item::Start(n)),
        0x3000 => [Item::Console, Item::KeyboardDriving, Item::Profile].get(n).copied(),
        _ => None,
    }
}

/// The tabs that have a row for the title's page, by their keys, with their names.
pub(super) fn native_names(s: &State) -> Vec<(&'static str, String)> {
    if s.opts.is_empty() {
        return Vec::new();
    }
    let chinese = larp_core::i18n::language().starts_with("zh");
    tabs(s)
        .iter()
        .filter(|tab| rows(tab).into_iter().any(|item| native_id(item).is_some()))
        .map(|tab| (tab.name, upper(t(tab.name), chinese)))
        .collect()
}

/// The tab `name` as the title's page shows it: each row as [`view`] has it with the cursor on it, and with
/// them the rows that have nothing to do as another option stands, which are not changed there and say why
/// first ([`idle_by`]). The cursor and the list are left where they were.
pub(super) fn native_tab(s: &mut State, name: &str) -> Option<NativeTab> {
    if s.opts.is_empty() {
        return None;
    }
    s.menu.look.whole.set(true);
    let tab = native_whole_tab(s, name);
    s.menu.look.whole.set(false);
    tab
}

/// [`native_tab`], with [`Place::whole`] set.
fn native_whole_tab(s: &mut State, name: &str) -> Option<NativeTab> {
    let all = tabs(s);
    let tab = all.iter().position(|tab| tab.name == name)?;
    let chinese = larp_core::i18n::language().starts_with("zh");
    let kept = (s.menu.look.tab, s.menu.look.row.clone(), s.menu.look.scroll.borrow().clone(), s.menu.look.waits.get());
    if s.menu.look.row.len() < all.len() {
        s.menu.look.row.resize(all.len(), 0);
    }
    s.menu.look.tab = tab;
    let mut sections = Vec::new();
    let mut n = 0;
    for section in &all[tab].sections {
        let mut out = Vec::new();
        for item in &section.items {
            let row = n;
            n += 1;
            let Some(id) = native_id(*item) else { continue };
            s.menu.look.row[tab] = row;
            let v = view(s);
            let Some(Line::Row { label, value, values, control, dim, .. }) = v.lines.get(v.picked) else { continue };
            let chosen = values_of(s, item).filter(|&(count, _)| count == values.len() && count > 0);
            let (mut about, mut why) = native_about(&v);
            let idle = idle_by(s, item).map(|by| idle_said(s, by));
            let fixed = chosen.is_none() || *dim || idle.is_some();
            if let Some(idle) = idle {
                // (First, where it is read without scrolling the help.)
                about.insert(0, vec![(Tone::Note, idle.clone())]);
                why = idle;
            }
            out.push(NativeRow {
                id,
                label: label.clone(),
                about,
                why,
                values: if chosen.is_some() { values.clone() } else { vec![value.clone()] },
                at: chosen.map_or(0, |(count, at)| at.min(count - 1)),
                switch: chosen.is_some() && values.len() == 2 && matches!(control, Control::Switch(_)),
                on: matches!(control, Control::Switch(true)),
                fixed,
            });
        }
        if !out.is_empty() {
            sections.push(NativeSection { title: upper(t(section.title), chinese), rows: out });
        }
    }
    s.menu.look.tab = kept.0;
    s.menu.look.row = kept.1;
    *s.menu.look.scroll.borrow_mut() = kept.2;
    s.menu.look.waits.set(kept.3);
    (!sections.is_empty()).then_some(NativeTab { sections })
}

/// The help of the row picked in `v` as lines of text, in the order this menu draws them at the right (the
/// meter, the help, the values, the notes), and the last note alone.
fn native_about(v: &View) -> (Vec<Vec<(Tone, String)>>, String) {
    fn say(about: &mut Vec<Vec<(Tone, String)>>, tone: Tone, text: &str) {
        about.extend(text.lines().map(str::trim).filter(|line| !line.is_empty()).map(|line| vec![(tone, line.to_owned())]));
    }
    let mut about = v.impact.words();
    say(&mut about, Tone::Plain, &v.help_text);
    if !v.options.is_empty() {
        let mut head = vec![(Tone::Strong, v.words.options.clone())];
        head.extend(v.impact.figure_heads().map(|heads| (Tone::Quiet, format!("   {heads}"))));
        about.push(head);
        for (n, (text, now)) in v.options.iter().enumerate() {
            let mut line = vec![(if *now { Tone::Strong } else { Tone::Quiet }, format!("    {}", text.trim()))];
            for (n, (tone, figure)) in v.impact.figure_words(n).into_iter().enumerate() {
                line.push((tone, format!("{}{figure}", if n == 0 { "   " } else { " · " })));
            }
            about.push(line);
        }
    }
    // A note's start is said in its colour; what follows a tab is plain, on a line of its own.
    for note in &v.notes {
        let (first, rest) = note.split_once('\t').unwrap_or((note, ""));
        say(&mut about, Tone::Note, first);
        say(&mut about, Tone::Plain, &rest.replace('\t', " "));
    }
    // (A row with no note has its help's last line, as a row that is not changed has to say why.)
    let last = v.notes.last().map(String::as_str).or_else(|| v.help_text.lines().last()).unwrap_or("");
    let why = last.trim_start_matches('\t').replace('\t', " ").trim().to_owned();
    (about, why)
}

/// The row `id` given its value `to`, as a press in this menu gives it; a render size chosen is taken at once.
pub(super) fn native_set(s: &mut State, id: u32, to: usize) {
    let Some(item) = native_item(s, id) else { return };
    if idle_by(s, &item).is_none() && values_of(s, &item).is_some_and(|(count, _)| to < count) {
        set_to(s, item, to);
        leave(s);
    }
}

/// The row `id` back to its default, as a reset of its tab gives it.
pub(super) fn native_reset(s: &mut State, id: u32) {
    match native_item(s, id).filter(|item| idle_by(s, item).is_none()) {
        Some(Item::Opt(o) | Item::Size(o)) if s.opts[o].env.is_none() => {
            let default = s.default_pick(o);
            menu::change(s, o, default);
            leave(s);
        }
        Some(Item::Start(i)) if !super::extra::fixed(i) && !super::extra::is_default(s, i) => super::extra::set(s, i, 0),
        Some(Item::Console) if !menu::console_fixed() && menu::value(s, "console").is_some() => menu::set_value(s, "console", None),
        Some(Item::KeyboardDriving) if mouse::keyboard_driving_wanted() != mouse::keyboard_driving_default() => {
            menu::set_keyboard_driving(s, mouse::keyboard_driving_default());
        }
        _ => {}
    }
}

// ---------------------------------------------------------------- painting

pub(super) type Rgb = (u8, u8, u8);

// The launcher's palette (`ui_colors` in its ui.rs); the counts and the switch that is off a little lighter, as the game shows through.
/// The ground, from the top to the foot (between the launcher's card and page).
const GROUND_TOP: Rgb = (24, 21, 36);
const GROUND_FOOT: Rgb = (16, 14, 25);
/// The reset question's ground.
const CARD: Rgb = (28, 25, 41);
/// A key cap's ground.
const FIELD: Rgb = (43, 37, 58);
/// Names, headings, help; also, thinly laid over the ground, tabs not shown and row lines.
const TEXT: Rgb = (249, 247, 254);
/// What stands beside the text: the values not set, key cap edges, the scroll bar.
const SUB: Rgb = (184, 178, 200);
/// Rows that do nothing as things stand, and counts.
const DIM: Rgb = (160, 153, 178);
/// What is picked or on: the picked row's edge, a switch that is on, the line over the help.
const ACCENT: Rgb = (252, 57, 103);
/// The accent as a ground under text (the tab shown): deep enough for light letters.
const ACCENT_GROUND: Rgb = (212, 38, 88);
/// The picked row (and value), from the left to the right.
const PICKED_LEFT: Rgb = (134, 34, 76);
const PICKED_RIGHT: Rgb = (74, 42, 76);
/// Notes and changes that wait for a restart: warm, not the red of an error.
const NOTE: Rgb = (255, 176, 148);
/// A switch that is off.
const SWITCH_OFF: Rgb = (110, 103, 130);

const TITLE_FACE: &str = "Bahnschrift SemiBold Condensed";
const HEAD_FACE: &str = "Bahnschrift SemiBold Condensed";
const BODY_FACE: &str = "Verdana";
const CHINESE_FACE: &str = "Microsoft YaHei UI";

#[repr(C)]
struct BitmapInfoHeader {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bit_count: u16,
    compression: u32,
    size_image: u32,
    x_pels_per_meter: i32,
    y_pels_per_meter: i32,
    clr_used: u32,
    clr_important: u32,
}

#[repr(C)]
struct BitmapInfo {
    header: BitmapInfoHeader,
    colors: [u32; 1],
}

#[repr(C)]
struct GdiSize {
    cx: i32,
    cy: i32,
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
    fn DeleteDC(hdc: *mut c_void) -> i32;
    fn CreateDIBSection(
        hdc: *mut c_void,
        info: *const BitmapInfo,
        usage: u32,
        bits: *mut *mut c_void,
        section: *mut c_void,
        offset: u32,
    ) -> *mut c_void;
    fn SelectObject(hdc: *mut c_void, object: *mut c_void) -> *mut c_void;
    fn DeleteObject(object: *mut c_void) -> i32;
    #[allow(clippy::too_many_arguments)]
    fn CreateFontW(
        height: i32,
        width: i32,
        escapement: i32,
        orientation: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strikeout: u32,
        charset: u32,
        out_precision: u32,
        clip_precision: u32,
        quality: u32,
        pitch_and_family: u32,
        face: *const u16,
    ) -> *mut c_void;
    fn SetBkMode(hdc: *mut c_void, mode: i32) -> i32;
    fn SetTextColor(hdc: *mut c_void, color: u32) -> u32;
    fn TextOutW(hdc: *mut c_void, x: i32, y: i32, text: *const u16, count: i32) -> i32;
    fn GetTextExtentPoint32W(hdc: *mut c_void, text: *const u16, count: i32, size: *mut GdiSize) -> i32;
    fn GdiFlush() -> i32;
}

const TRANSPARENT: i32 = 1;
const ANTIALIASED_QUALITY: u32 = 4;
const DEFAULT_CHARSET: u32 = 1;

pub(super) type Font = (&'static str, u32, i32);

/// A DIB section to paint on: shapes into its pixels, text with GDI as it
/// comes (GDI leaves the alpha byte of the pixels it touched at 0, which
/// [`Canvas::finish`] makes solid).
pub(super) struct Canvas {
    dc: *mut c_void,
    bitmap: *mut c_void,
    old: *mut c_void,
    bits: *mut u8,
    w: i32,
    h: i32,
    fonts: HashMap<Font, *mut c_void>,
    chinese: bool,
    /// Where each text was put, when the layout is being measured: then nothing is drawn.
    audit: Option<Vec<Placed>>,
    /// The parts the mouse can press.
    parts: Vec<((f32, f32, f32, f32), Hit)>,
}

/// A text as laid out: its left and right edge, the middle of its line, its font's size and its words.
#[derive(Clone, Debug)]
struct Placed {
    x0: f32,
    x1: f32,
    mid: f32,
    px: f32,
    text: String,
}

impl Canvas {
    pub(super) fn new(w: u32, h: u32, chinese: bool) -> Option<Canvas> {
        let info = BitmapInfo {
            header: BitmapInfoHeader {
                size: size_of::<BitmapInfoHeader>() as u32,
                width: w as i32,
                height: -(h as i32),
                planes: 1,
                bit_count: 32,
                compression: 0,
                size_image: 0,
                x_pels_per_meter: 0,
                y_pels_per_meter: 0,
                clr_used: 0,
                clr_important: 0,
            },
            colors: [0],
        };
        // SAFETY: a DC and a DIB section of our own, released in `drop`.
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bitmap = CreateDIBSection(dc, &info, 0, &mut bits, std::ptr::null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bitmap);
            SetBkMode(dc, TRANSPARENT);
            Some(Canvas { dc, bitmap, old, bits: bits.cast(), w: w as i32, h: h as i32, fonts: HashMap::new(), chinese, audit: None, parts: Vec::new() })
        }
    }

    pub(super) fn px(&mut self) -> &mut [u8] {
        // SAFETY: the DIB section's pixels, 4 bytes each, ours while the canvas lives; GDI's
        // drawing so far is finished first.
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, (self.w * self.h * 4) as usize)
        }
    }

    fn font(&mut self, (face, px, weight): Font) -> *mut c_void {
        let face = if self.chinese { CHINESE_FACE } else { face };
        *self.fonts.entry((face, px, weight)).or_insert_with(|| {
            let name: Vec<u16> = face.encode_utf16().chain([0]).collect();
            // SAFETY: a font of our own, deleted in `drop`.
            unsafe { CreateFontW(-(px as i32), 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET, 0, 0, ANTIALIASED_QUALITY, 0, name.as_ptr()) }
        })
    }

    pub(super) fn width(&mut self, text: &str, font: Font) -> f32 {
        let f = self.font(font);
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut size = GdiSize { cx: 0, cy: 0 };
        // SAFETY: our DC and font; the text and size are ours.
        unsafe {
            SelectObject(self.dc, f);
            GetTextExtentPoint32W(self.dc, wide.as_ptr(), wide.len() as i32, &mut size);
        }
        size.cx as f32
    }

    /// Keep a single line within its column, shrinking only when necessary.
    fn fit_font(&mut self, text: &str, mut font: Font, room: f32) -> Font {
        while font.1 > 8 && self.width(text, font) > room {
            font.1 -= 1;
        }
        font
    }

    /// Text at `x` with its middle at `mid`.
    pub(super) fn text(&mut self, x: f32, mid: f32, text: &str, font: Font, (r, g, b): Rgb) {
        if self.audit.is_some() {
            let width = self.width(text, font);
            if let Some(a) = self.audit.as_mut() {
                a.push(Placed { x0: x, x1: x + width, mid, px: font.1 as f32, text: text.to_owned() });
            }
            return;
        }
        let f = self.font(font);
        let wide: Vec<u16> = text.encode_utf16().collect();
        let top = mid - font.1 as f32 * if font.0 == BODY_FACE { 0.70 } else { 0.62 };
        // SAFETY: our DC and font; the text is ours.
        unsafe {
            SelectObject(self.dc, f);
            SetTextColor(self.dc, u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16);
            TextOutW(self.dc, x.round() as i32, top.round() as i32, wide.as_ptr(), wide.len() as i32);
        }
    }

    fn text_right(&mut self, right: f32, mid: f32, text: &str, font: Font, rgb: Rgb) {
        let w = self.width(text, font);
        self.text(right - w, mid, text, font, rgb);
    }

    /// `text` cut with "…" to fit `room`.
    pub(super) fn fitted(&mut self, text: &str, font: Font, room: f32) -> String {
        if self.width(text, font) <= room {
            return text.to_owned();
        }
        let chars: Vec<char> = text.chars().collect();
        for n in (0..chars.len()).rev() {
            let cut = chars[..n].iter().collect::<String>().trim_end().to_owned() + "…";
            if self.width(&cut, font) <= room {
                return cut;
            }
        }
        String::new()
    }

    /// `text` broken into lines no wider than `room`.
    fn wrap(&mut self, text: &str, font: Font, room: f32) -> Vec<String> {
        let mut lines = Vec::new();
        let mut line = String::new();
        let cjk = text.chars().any(|c| larp_core::i18n::char_width(c) > 1);
        let pieces: Vec<String> = if cjk {
            // Keep names such as XeSS and percentages intact, and closing punctuation
            // with the preceding character rather than alone on the next line.
            let mut pieces = Vec::<String>::new();
            let mut latin = false;
            for ch in text.chars() {
                let word = ch.is_ascii_alphanumeric() || ".%+-−".contains(ch);
                if (word && latin || "，。、；：！？）」】 ".contains(ch)) && let Some(last) = pieces.last_mut() {
                    last.push(ch);
                } else {
                    pieces.push(ch.to_string());
                }
                latin = word;
            }
            pieces
        } else {
            text.split_whitespace().map(|w| format!("{w} ")).collect()
        };
        for p in pieces {
            let next = format!("{line}{p}");
            if !line.is_empty() && self.width(next.trim_end(), font) > room {
                lines.push(line.trim_end().to_owned());
                line = p;
            } else {
                line = next;
            }
        }
        if !line.trim().is_empty() {
            lines.push(line.trim_end().to_owned());
        }
        lines
    }

    /// `rgb` over pixel `(x, y)` by `a`; `solid`: the pixel becomes as solid as that much of it.
    fn put(px: &mut [u8], w: i32, h: i32, x: i32, y: i32, (r, g, b): Rgb, a: f32, solid: bool) {
        if x < 0 || y < 0 || x >= w || y >= h || a <= 0.0 {
            return;
        }
        let a = a.min(1.0);
        let i = (y * w + x) as usize * 4;
        let p = &mut px[i..i + 4];
        p[0] = mix(p[0], b, a);
        p[1] = mix(p[1], g, a);
        p[2] = mix(p[2], r, a);
        if solid {
            let old = if p[3] == 0 { 255.0 } else { f32::from(p[3]) };
            p[3] = (old + (255.0 - old) * a).round().clamp(1.0, 255.0) as u8;
        }
    }

    fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, rgb: Rgb, a: f32, solid: bool) {
        if self.audit.is_some() {
            return;
        }
        let (w, h) = (self.w, self.h);
        let px = self.px();
        for y in (y0.floor() as i32).max(0)..(y1.ceil() as i32).min(h) {
            let cy = (y1.min(y as f32 + 1.0) - y0.max(y as f32)).clamp(0.0, 1.0);
            for x in (x0.floor() as i32).max(0)..(x1.ceil() as i32).min(w) {
                let cx = (x1.min(x as f32 + 1.0) - x0.max(x as f32)).clamp(0.0, 1.0);
                Self::put(px, w, h, x, y, rgb, a * cx * cy, solid);
            }
        }
    }

    fn gradient(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, left: Rgb, right: Rgb) {
        if self.audit.is_some() {
            return;
        }
        let (w, h) = (self.w, self.h);
        let px = self.px();
        let span = (x1 - x0).max(1.0);
        for x in (x0.floor() as i32).max(0)..(x1.ceil() as i32).min(w) {
            let t = ((x as f32 + 0.5 - x0) / span).clamp(0.0, 1.0);
            let cx = (x1.min(x as f32 + 1.0) - x0.max(x as f32)).clamp(0.0, 1.0);
            let c = mix_rgb(left, right, t);
            for y in (y0.floor() as i32).max(0)..(y1.ceil() as i32).min(h) {
                let cy = (y1.min(y as f32 + 1.0) - y0.max(y as f32)).clamp(0.0, 1.0);
                Self::put(px, w, h, x, y, c, cx * cy, true);
            }
        }
    }

    fn outline(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, t: f32, rgb: Rgb, a: f32) {
        self.rect(x0, y0, x1, y0 + t, rgb, a, true);
        self.rect(x0, y1 - t, x1, y1, rgb, a, true);
        self.rect(x0, y0 + t, x0 + t, y1 - t, rgb, a, true);
        self.rect(x1 - t, y0 + t, x1, y1 - t, rgb, a, true);
    }

    /// A shape by its signed distance (negative inside) over its box, smoothed at the edge.
    fn shape(&mut self, (x0, y0, x1, y1): (f32, f32, f32, f32), rgb: Rgb, a: f32, solid: bool, d: impl Fn(f32, f32) -> f32) {
        if self.audit.is_some() {
            return;
        }
        let (w, h) = (self.w, self.h);
        let px = self.px();
        for y in (y0.floor() as i32 - 1).max(0)..(y1.ceil() as i32 + 1).min(h) {
            for x in (x0.floor() as i32 - 1).max(0)..(x1.ceil() as i32 + 1).min(w) {
                let cover = (0.5 - d(x as f32 + 0.5, y as f32 + 0.5)).clamp(0.0, 1.0);
                if cover > 0.0 {
                    Self::put(px, w, h, x, y, rgb, a * cover, solid);
                }
            }
        }
    }

    fn capsule(&mut self, x: f32, y: f32, w: f32, h: f32, rgb: Rgb) {
        let r = h / 2.0;
        let (ax, bx, cy) = (x + r, x + w - r, y + r);
        self.shape((x, y, x + w, y + h), rgb, 1.0, true, |px, py| {
            let qx = px.clamp(ax, bx);
            ((px - qx).powi(2) + (py - cy).powi(2)).sqrt() - r
        });
    }

    fn disc(&mut self, cx: f32, cy: f32, r: f32, rgb: Rgb) {
        self.shape((cx - r, cy - r, cx + r, cy + r), rgb, 1.0, true, |px, py| ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - r);
    }

    fn ring(&mut self, cx: f32, cy: f32, r: f32, t: f32, rgb: Rgb) {
        self.shape((cx - r - t, cy - r - t, cx + r + t, cy + r + t), rgb, 1.0, true, |px, py| {
            (((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - r).abs() - t / 2.0
        });
    }

    fn line(&mut self, (ax, ay): (f32, f32), (bx, by): (f32, f32), t: f32, rgb: Rgb) {
        let (dx, dy) = (bx - ax, by - ay);
        let len2 = (dx * dx + dy * dy).max(1e-6);
        let r = t / 2.0;
        let b = (ax.min(bx) - r, ay.min(by) - r, ax.max(bx) + r, ay.max(by) + r);
        self.shape(b, rgb, 1.0, true, |px, py| {
            let s = (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0);
            ((px - ax - s * dx).powi(2) + (py - ay - s * dy).powi(2)).sqrt() - r
        });
    }

    /// A chevron pointing left or right, its middle at `(x, y)`, `h` high.
    fn chevron(&mut self, x: f32, y: f32, h: f32, right: bool, rgb: Rgb) {
        let w = h * 0.45 * if right { 1.0 } else { -1.0 };
        let t = (h * 0.13).max(1.4);
        self.line((x - w / 2.0, y - h / 2.0), (x + w / 2.0, y), t, rgb);
        self.line((x + w / 2.0, y), (x - w / 2.0, y + h / 2.0), t, rgb);
    }

    /// The picture as RGBA: GDI's letters (alpha left at 0) made solid.
    fn finish(mut self) -> Vec<[u8; 4]> {
        self.px().chunks_exact(4).map(|p| [p[2], p[1], p[0], if p[3] == 0 { 255 } else { p[3] }]).collect()
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: objects created by `new` and `font`, deselected before deletion.
        unsafe {
            SelectObject(self.dc, self.old);
            for &f in self.fonts.values() {
                DeleteObject(f);
            }
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

fn mix(a: u8, b: u8, t: f32) -> u8 {
    (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round().clamp(0.0, 255.0) as u8
}

fn mix_rgb(a: Rgb, b: Rgb, t: f32) -> Rgb {
    (mix(a.0, b.0, t), mix(a.1, b.1, t), mix(a.2, b.2, t))
}

/// The reference's measures scaled into the picture: `k` reference pixels to one, and the
/// 16:9 area's corner.
#[derive(Clone, Copy)]
struct Geo {
    k: f32,
    ox: f32,
    oy: f32,
    /// The text's own scale ([`TEXTS`]).
    text: f32,
}

impl Geo {
    fn x(&self, v: f32) -> f32 {
        self.ox + v * self.k
    }
    fn y(&self, v: f32) -> f32 {
        self.oy + v * self.k
    }
    fn s(&self, v: f32) -> f32 {
        v * self.k
    }
    fn px(&self, v: f32) -> u32 {
        (v * self.k * self.text).round().max(8.0) as u32
    }
    /// A size in the header (title, tabs), whose bands do not grow with the text: the text's
    /// scale only up to 1.1.
    fn px_head(&self, v: f32) -> u32 {
        (v * self.k * self.text.min(1.1)).round().max(8.0) as u32
    }
}

/// A pad's button in the middle of its box: the sign that is on it, else its name.
fn draw_button(c: &mut Canvas, geo: Geo, name: &str, cx: f32, cy: f32) {
    let (r, t) = (geo.s(11.0), geo.s(2.6).max(1.4));
    let at = |x: f32, y: f32| (cx + x * r, cy + y * r);
    let strokes: &[[(f32, f32); 2]] = match name {
        "Circle" => return c.ring(cx, cy, r, t, TEXT),
        "Cross" => &[[(-0.9, -0.9), (0.9, 0.9)], [(-0.9, 0.9), (0.9, -0.9)]],
        "Square" => &[[(-0.9, -0.9), (0.9, -0.9)], [(0.9, -0.9), (0.9, 0.9)], [(0.9, 0.9), (-0.9, 0.9)], [(-0.9, 0.9), (-0.9, -0.9)]],
        "Triangle" => &[[(0.0, -1.1), (1.1, 0.8)], [(1.1, 0.8), (-1.1, 0.8)], [(-1.1, 0.8), (0.0, -1.1)]],
        "Up" => &[[(0.0, 1.0), (0.0, -1.0)], [(-0.7, -0.3), (0.0, -1.0)], [(0.7, -0.3), (0.0, -1.0)]],
        "Down" => &[[(0.0, -1.0), (0.0, 1.0)], [(-0.7, 0.3), (0.0, 1.0)], [(0.7, 0.3), (0.0, 1.0)]],
        "Left" => &[[(1.0, 0.0), (-1.0, 0.0)], [(-0.3, -0.7), (-1.0, 0.0)], [(-0.3, 0.7), (-1.0, 0.0)]],
        "Right" => &[[(-1.0, 0.0), (1.0, 0.0)], [(0.3, -0.7), (1.0, 0.0)], [(0.3, 0.7), (1.0, 0.0)]],
        _ => {
            let font = c.fit_font(name, (HEAD_FACE, geo.px(24.0), 400), geo.s(CAP.0 - 8.0));
            let w = c.width(name, font);
            return c.text(cx - w / 2.0, cy, name, font, TEXT);
        }
    };
    for &[(ax, ay), (bx, by)] in strokes {
        c.line(at(ax, ay), at(bx, by), t, TEXT);
    }
}

/// A row's control at the right of the list, its middle at `mid`.
#[allow(clippy::too_many_arguments)]
fn draw_control(
    c: &mut Canvas,
    geo: Geo,
    control: &Control,
    value: &str,
    values: &[String],
    mid: f32,
    arrow_right: f32,
    picked: bool,
    dim: bool,
    font: Font,
    label_end: f32,
    yes_no: (&str, &str),
) {
    let ink = if dim && !picked { DIM } else { TEXT };
    let chevron_h = geo.s(17.0);
    match control {
        &Control::Switch(on) => {
            // The word, then the switch at the right.
            let (x, wd, ht) = (geo.x(875.0), geo.s(61.0), geo.s(28.0));
            let track = if on { ACCENT } else { SWITCH_OFF };
            c.capsule(x, mid - ht / 2.0, wd, ht, track);
            let r = ht / 2.0 - geo.s(3.0);
            let cx = if on { x + wd - ht / 2.0 } else { x + ht / 2.0 };
            c.disc(cx, mid, r, if on { TEXT } else { SUB });
            c.text_right(geo.x(855.0), mid, if on { yes_no.0 } else { yes_no.1 }, font, ink);
        }
        Control::Choice => {
            // The value, then both arrows at the right.
            let left = geo.x(arrow_right - 36.0);
            let right = geo.x(arrow_right);
            let end = geo.x(855.0);
            let room = (end - label_end - geo.s(40.0)).max(geo.s(60.0));
            let shown = c.fitted(value, font, room);
            c.text_right(end, mid, &shown, font, ink);
            if values.len() > 1 {
                c.chevron(left, mid, chevron_h, false, ink);
                c.chevron(right, mid, chevron_h, true, ink);
            }
        }
        Control::Caps { names, listening } => {
            let half = geo.s(CAP.0) / 2.0;
            for n in 0..combo::MOST {
                let cx = geo.x(cap_from(n)) + half;
                let name = names.get(n);
                let edge = if *listening { ACCENT } else { SUB };
                c.rect(cx - half, mid - half, cx + half, mid + half, FIELD, if name.is_some() { 1.0 } else { 0.5 }, true);
                c.outline(cx - half, mid - half, cx + half, mid + half, geo.s(2.0).max(1.0), edge, if name.is_some() || *listening { 1.0 } else { 0.4 });
                if let Some(name) = name {
                    draw_button(c, geo, name, cx, mid);
                }
            }
        }
        Control::Slider { at, marks } => {
            // The value, the track filled up to the knob, then both arrows; an arrow that leads no further is dim.
            let (x0, x1) = (geo.x(TRACK.0), geo.x(TRACK.1));
            let end = x0 - geo.s(26.0);
            let shown = c.fitted(value, font, (end - label_end - geo.s(20.0)).max(geo.s(60.0)));
            c.text_right(end, mid, &shown, font, ink);
            let stops = stops(values.len(), marks);
            let place = |n: usize| x0 + (x1 - x0) * stops.get(n).copied().unwrap_or(0.0);
            let (knob, thick) = (place(*at), geo.s(8.0));
            let r = thick / 2.0;
            c.capsule(x0 - r, mid - r, x1 - x0 + thick, thick, SWITCH_OFF);
            if *at > 0 {
                c.capsule(x0 - r, mid - r, knob - x0 + thick, thick, ACCENT);
            }
            // The marks under the track.
            for &m in marks {
                let (x, half) = (place(m), geo.s(1.5).max(0.75));
                let ink = if m == *at { TEXT } else { SUB };
                c.rect(x - half, mid + geo.s(15.0), x + half, mid + geo.s(21.0), ink, if m == *at { 1.0 } else { 0.6 }, true);
            }
            c.disc(knob, mid, geo.s(12.0), if *at > 0 { ACCENT } else { SUB });
            c.disc(knob, mid, geo.s(9.0), TEXT);
            let last = values.len().saturating_sub(1);
            c.chevron(geo.x(arrow_right - 36.0), mid, chevron_h, false, if *at == 0 { SWITCH_OFF } else { ink });
            c.chevron(geo.x(arrow_right), mid, chevron_h, true, if *at == last { SWITCH_OFF } else { ink });
        }
    }
}

/// A button's word and its key at the foot, ending at `right`. Where it begins.
#[allow(clippy::too_many_arguments)]
fn foot_button(c: &mut Canvas, geo: Geo, right: f32, mid: f32, word: &str, key: char, pad: bool, px: u32) -> f32 {
    let r = geo.s(17.0) * geo.text;
    let gap = geo.s(14.0) * geo.text;
    let key_font = (HEAD_FACE, geo.px(19.0), 400);
    let boxed = |c: &mut Canvas, k: &str| {
        let kw = c.width(k, key_font);
        let key_w = kw + geo.s(22.0);
        c.outline(right - key_w, mid - r, right, mid + r, geo.s(2.0).max(1.0), SUB, 1.0);
        c.text(right - key_w + geo.s(11.0), mid, k, key_font, TEXT);
        key_w
    };
    let key_w = if key == 'T' {
        boxed(c, if pad { "LB / RB" } else { "Q / E" })
    } else if pad {
        let cx = right - r;
        c.ring(cx, mid, r - geo.s(1.0), geo.s(2.2), SUB);
        let k = key.to_string();
        let kf = (HEAD_FACE, geo.px(22.0), 400);
        let kw = c.width(&k, kf);
        c.text(cx - kw / 2.0, mid, &k, kf, TEXT);
        2.0 * r
    } else {
        boxed(
            c,
            match key {
                'A' => "ENTER",
                'X' => "SPACE",
                'Y' => "F",
                _ => "ESC",
            },
        )
    };
    let font = (HEAD_FACE, px, 400);
    let ww = c.width(word, font);
    let x = right - key_w - gap - ww;
    c.text(x, mid, word, font, TEXT);
    c.parts.push(((x - geo.s(10.0), mid - geo.s(30.0), right + geo.s(10.0), mid + geo.s(30.0)), Hit::Foot(key)));
    x
}

/// The picture of `v` for an output `w` x `h`.
fn paint(v: &View, w: u32, h: u32) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    paint_with(v, w, h, false).map(|p| p.0)
}

/// [`paint`], or with `audit` only the places of the texts, nothing drawn (and no picture).
#[allow(clippy::type_complexity)]
fn paint_with(
    v: &View,
    w: u32,
    h: u32,
    audit: bool,
) -> Option<((u32, u32, Vec<[u8; 4]>), Vec<Placed>, Vec<((f32, f32, f32, f32), Hit)>)> {
    if w < 64 || h < 36 {
        return None;
    }
    let mut c = Canvas::new(if audit { 1 } else { w }, if audit { 1 } else { h }, v.chinese)?;
    if audit {
        c.audit = Some(Vec::new());
    }
    let k = (w as f32 / 1920.0).min(h as f32 / 1080.0);
    // On a small output the letters grow a little (to 1.25 at the most) so that they stay legible;
    // a larger size the player chose is not made larger.
    let boost = (0.75 / k).clamp(1.0, 1.25);
    let text = (v.text * boost).min(v.text.max(1.25));
    let geo = Geo { k, ox: (w as f32 - 1920.0 * k) / 2.0, oy: (h as f32 - 1080.0 * k) / 2.0, text };
    // The background: dark, a little lighter at the top, see-through.
    if !audit {
        let alpha = (255.0 * (1.0 - f32::from(v.see) / 100.0)).round() as u8;
        let fh = (h.max(2) - 1) as f32;
        let px = c.px();
        for y in 0..h as usize {
            let col = mix_rgb(GROUND_TOP, GROUND_FOOT, y as f32 / fh);
            for x in 0..w as usize {
                let i = (y * w as usize + x) * 4;
                px[i..i + 4].copy_from_slice(&[col.2, col.1, col.0, alpha]);
            }
        }
    }
    let line_t = geo.s(1.5).max(1.0);
    let tab_font = (TITLE_FACE, geo.px_head(27.0), 400);
    let heading_font = (HEAD_FACE, geo.px(35.0), 400);
    let label_font = (BODY_FACE, geo.px(24.0), 400);
    let help_font = (BODY_FACE, geo.px(25.0), 400);

    // The title and the tabs.
    c.text(geo.x(33.0), geo.y(45.0), &v.title, (TITLE_FACE, geo.px_head(37.0), 400), TEXT);
    // As Darner's tab bar: a narrow strip over the list's width, each tab a light see-through
    // block as wide as its name, slanted at both sides, the tab shown solid in the accent.
    // What does not fit is hidden, faded out where it begins; the strip slides so the tab shown
    // is in sight. The keys that turn the tabs at both ends.
    let (ty0, ty1) = (geo.y(77.0), geo.y(112.0));
    let tmid = (ty0 + ty1) / 2.0;
    let (key_l, key_r) = if v.pad { ("LB", "RB") } else { ("Q", "E") };
    let (room0, room1) = (geo.x(76.0), geo.x(985.0));
    let (pad_x, gap, slant, fade) = (geo.s(15.0), geo.s(6.0), geo.s(6.0), geo.s(56.0));
    let widths: Vec<f32> = v.tabs.iter().map(|n| c.width(n, tab_font) + 2.0 * pad_x).collect();
    let mut starts = Vec::with_capacity(widths.len());
    let mut x = 0.0;
    for wd in &widths {
        starts.push(x);
        x += wd + gap;
    }
    let row_len = x - gap;
    let room = room1 - room0;
    let shown_end = starts[v.tab] + widths[v.tab] + if v.tab + 1 < widths.len() { fade } else { 0.0 };
    let shift = (shown_end - room).max(0.0).min((row_len - room).max(0.0));
    // The strip's ground before the tabs: what hidden parts and the fade go back to.
    let (sx0, sx1) = (0u32, ((room1 + slant * 2.0 + geo.s(400.0)) as u32).min(w));
    let (sy0, sy1) = ((ty0.floor() as u32).saturating_sub(1), (ty1.ceil() as u32 + 1).min(h));
    let ground: Vec<[u8; 4]> = if audit {
        Vec::new()
    } else {
        let bits = c.px();
        (sy0..sy1)
            .flat_map(|y| (sx0..sx1).map(move |x| (x, y)))
            .map(|(x, y)| {
                let i = ((y * w + x) * 4) as usize;
                [bits[i], bits[i + 1], bits[i + 2], bits[i + 3]]
            })
            .collect()
    };
    for (i, name) in v.tabs.iter().enumerate() {
        let x0 = room0 + starts[i] - shift;
        let x1 = x0 + widths[i];
        if x1 <= room0 - slant || x0 >= room1 + slant {
            continue;
        }
        let active = i == v.tab;
        let (hh, s) = (ty1 - ty0, slant);
        // Both sides lean as "/": the bottom further left than the top.
        let (rgb, a) = if active { (ACCENT_GROUND, 1.0) } else { (TEXT, 0.12) };
        c.shape((x0 - s, ty0, x1 + s, ty1), rgb, a, true, |px, py| {
            let off = s * ((py - ty0) / hh - 0.5);
            (x0 - off - px).max(px - (x1 - off)).max(ty0 - py).max(py - ty1)
        });
        let tw = c.width(name, tab_font);
        c.text(x0 + (widths[i] - tw) / 2.0, tmid, name, tab_font, TEXT);
        c.parts.push(((x0.max(room0), ty0, x1.min(room1), ty1), Hit::Tab(i)));
    }
    // Past the ends: the ground again; just inside an end with more hidden past it, a fade to it.
    let (hidden_l, hidden_r) = (shift > 0.5, row_len - shift > room + 0.5);
    if !audit {
        let out = c.px();
        for y in sy0..sy1 {
            for x in sx0..sx1 {
                let fx = x as f32 + 0.5;
                let back = if fx < room0 || fx > room1 {
                    1.0
                } else if hidden_r && fx > room1 - fade {
                    (fx - (room1 - fade)) / fade
                } else if hidden_l && fx < room0 + fade {
                    ((room0 + fade) - fx) / fade
                } else {
                    0.0
                };
                if back > 0.0 {
                    let g = ground[((y - sy0) * (sx1 - sx0) + (x - sx0)) as usize];
                    let (i, k) = (((y * w + x) * 4) as usize, back.min(1.0));
                    for b in 0..3 {
                        out[i + b] = (f32::from(out[i + b]) * (1.0 - k) + f32::from(g[b]) * k).round() as u8;
                    }
                    // GDI's letters leave the alpha at 0, which is solid.
                    let solid = if out[i + 3] == 0 { 255 } else { out[i + 3] };
                    out[i + 3] = mix(solid, g[3], k);
                }
            }
        }
    }
    let right_key = (room0 + row_len.min(room) + geo.s(35.0)).min(room1 + geo.s(35.0));
    for (next, (kname, kx)) in [(key_l, geo.x(48.0)), (key_r, right_key)].into_iter().enumerate() {
        let kf = (HEAD_FACE, geo.px_head(19.0), 700);
        let kw = c.width(kname, kf);
        let (bw, bh) = ((kw + geo.s(12.0)).max(geo.s(30.0)), geo.s(22.0));
        c.rect(kx - bw / 2.0, tmid - bh / 2.0, kx + bw / 2.0, tmid + bh / 2.0, FIELD, 1.0, true);
        c.outline(kx - bw / 2.0, tmid - bh / 2.0, kx + bw / 2.0, tmid + bh / 2.0, line_t, SUB, 1.0);
        c.text(kx - kw / 2.0, tmid, kname, kf, TEXT);
        c.parts.push(((kx - bw / 2.0, ty0, kx + bw / 2.0, ty1), Hit::Turn(next == 1)));
    }

    // The list: rows always 68 high (the list scrolls), a heading 68 high with 30 before it.
    let (top, bottom) = LIST;
    let place = Rows::new(&v.lines.iter().map(|l| matches!(l, Line::Heading(_))).collect::<Vec<_>>());
    let ys: Vec<(f32, f32)> = place.lines.iter().map(|l| (l.0, l.1)).collect();
    let content_end = place.end();
    let scroll = place.keeping(v.scroll, v.picked, false);
    c.parts.push(((geo.x(0.0), geo.y(top), geo.x(1000.0), geo.y(bottom)), Hit::List));
    let (lx0, lx1): (f32, f32) = (33.0, 970.0);
    let arrow_right = 925.0;
    let yes_no = (capital(t("menu.choice.on")), capital(t("menu.choice.off")));
    let mut counter = (0, 0);
    for (i, (l, &(y0, y1))) in v.lines.iter().zip(&ys).enumerate() {
        if matches!(l, Line::Row { .. }) {
            counter.1 += 1;
            if i == v.picked {
                counter.0 = counter.1;
            }
        }
        let (y0, y1) = (y0 - scroll, y1 - scroll);
        if y0 < top - 0.5 || y1 > bottom + 0.5 {
            continue;
        }
        // A heading is not left at the foot without its first row.
        if matches!(l, Line::Heading(_)) && ys.get(i + 1).is_some_and(|&(_, next)| next - scroll > bottom + 0.5) {
            continue;
        }
        let mid = geo.y((y0 + y1) / 2.0);
        match l {
            Line::Heading(title) => c.text(geo.x(lx0), geo.y(y0 + 35.0), title, heading_font, TEXT),
            Line::Row { label, value, values, control, dim, pending } => {
                let picked = i == v.picked;
                let ink = if *dim && !picked { DIM } else { TEXT };
                if picked {
                    c.gradient(geo.x(lx0), geo.y(y0 + 2.0), geo.x(lx1), geo.y(y1 - 2.0), PICKED_LEFT, PICKED_RIGHT);
                    c.rect(geo.x(lx0), geo.y(y0 + 2.0), geo.x(lx0 + 3.0), geo.y(y1 - 2.0), ACCENT, 1.0, true);
                } else {
                    c.rect(geo.x(lx0), geo.y(y1) - line_t, geo.x(950.0), geo.y(y1), TEXT, 0.14, false);
                }
                if *pending {
                    c.disc(geo.x(lx0 + 7.0), mid, geo.s(3.5), NOTE);
                }
                // The label leaves the value room, at least 300 of it.
                let label_room = match control {
                    Control::Choice => {
                        // A row that only acts has the one word for its value: it keeps it whole.
                        let value_room = c.width(value, label_font).min(geo.s(if values.len() > 1 { 300.0 } else { 260.0 }));
                        let free = geo.x(855.0) - value_room - geo.s(40.0) - geo.x(lx0 + 16.0);
                        free.clamp(geo.s(120.0), geo.s(520.0))
                    }
                    Control::Switch(_) => geo.s(520.0),
                    Control::Caps { .. } => geo.x(cap_from(0) - 30.0) - geo.x(lx0 + 16.0),
                    // As wide as the widest value takes, so that nothing moves as the knob does.
                    Control::Slider { .. } => {
                        let widest = values.iter().map(|v| c.width(v, label_font)).fold(0.0, f32::max);
                        (geo.x(TRACK.0 - 26.0) - widest - geo.s(20.0) - geo.x(lx0 + 16.0)).max(geo.s(120.0))
                    }
                };
                let label = c.fitted(label, label_font, label_room);
                c.text(geo.x(lx0 + 16.0), mid, &label, label_font, ink);
                let label_end = geo.x(lx0 + 16.0) + c.width(&label, label_font);
                // What it weighs, where the value leaves room for the mark.
                let value_from = match control {
                    Control::Slider { .. } => geo.x(TRACK.0 - 26.0) - values.iter().map(|v| c.width(v, label_font)).fold(0.0, f32::max),
                    Control::Caps { .. } => geo.x(cap_from(0)),
                    _ => geo.x(855.0) - c.width(value, label_font),
                };
                let label_end = v.impact.draw_mark(&mut c, geo, i, label_end, mid, value_from - geo.s(40.0));
                draw_control(&mut c, geo, control, value, values, mid, arrow_right, picked, *dim, label_font, label_end, (&yes_no.0, &yes_no.1));
                let (n, ya, yb) = (counter.1 - 1, geo.y(y0), geo.y(y1));
                c.parts.push(((geo.x(lx0), ya, geo.x(lx1), yb), Hit::Row(n)));
                if let Control::Slider { marks, .. } = control {
                    // Each value takes the track halfway to those beside it.
                    let (x0, x1) = (geo.x(TRACK.0), geo.x(TRACK.1));
                    let at: Vec<f32> = stops(values.len(), marks).iter().map(|s| x0 + (x1 - x0) * s).collect();
                    for (k, &x) in at.iter().enumerate() {
                        let from = if k == 0 { x - geo.s(16.0) } else { (at[k - 1] + x) / 2.0 };
                        let to = at.get(k + 1).map_or(x + geo.s(16.0), |next| (x + next) / 2.0);
                        c.parts.push(((from, ya, to, yb), Hit::Set(n, k)));
                    }
                } else {
                    // The value from past the name on: a switch turns, a list opens, an action acts.
                    c.parts.push(((label_end + geo.s(20.0), ya, geo.x(lx1), yb), Hit::Act(n)));
                }
                if matches!(control, Control::Choice | Control::Slider { .. }) && values.len() > 1 {
                    c.parts.push(((geo.x(arrow_right - 58.0), ya, geo.x(arrow_right - 18.0), yb), Hit::Step(n, false)));
                    c.parts.push(((geo.x(arrow_right - 18.0), ya, geo.x(lx1), yb), Hit::Step(n, true)));
                }
            }
        }
    }
    // Where the row picked is in the list, under it at the left: "17 / 24".
    if counter.0 > 0 {
        let (cf, cy) = ((BODY_FACE, geo.px(23.0), 400), geo.y(879.0));
        let here = counter.0.to_string();
        let rest = format!("  /  {}", counter.1);
        c.text(geo.x(lx0), cy, &here, cf, TEXT);
        let hw = c.width(&here, cf);
        c.text(geo.x(lx0) + hw, cy, &rest, cf, DIM);
    }
    // More above or below: a thin light bar at the list's right, as long as the part shown.
    let total = content_end - top;
    if total > bottom - top + 0.5 {
        let (bx0, bx1) = (geo.x(978.0), geo.x(985.0));
        let shown = (bottom - top) / total;
        let t0 = top + (bottom - top) * (scroll / total);
        let t1 = (t0 + (bottom - top) * shown).min(bottom);
        c.rect(bx0, geo.y(t0), bx1, geo.y(t1), SUB, 0.5, true);
    }

    // The help on the right: the title level with the first heading, an accent line under it,
    // then the text 39 a line.
    let (hx0, hx1): (f32, f32) = (1182.0, 1869.0);
    let mut hy = top;
    let width = geo.s(hx1 - hx0);
    let title_font = c.fit_font(&v.help_title, heading_font, width);
    c.text(geo.x(hx0), geo.y(hy + 35.0), &v.help_title, title_font, TEXT);
    c.rect(geo.x(hx0), geo.y(hy + 63.0), geo.x(hx1), geo.y(hy + 63.0) + line_t, ACCENT, 0.9, true);
    hy += 109.0;
    hy += v.impact.draw_meter(&mut c, geo, (hx0, hx1), hy, v.choosing);
    // Reserve space for every value and note before drawing. Tighten leading first, then
    // reduce the body font only if long translations would push lines below the panel.
    let mut body = help_font;
    let values = if v.options.len() > 1 { v.options.len() + 1 } else { 0 };
    let (help, notes, step) = loop {
        let help = c.wrap(&v.help_text, body, width);
        let mut notes = Vec::new();
        let warn_font = (BODY_FACE, geo.px(23.0).min(body.1), 400);
        for note in &v.notes {
            let (warn, plain) = note.split_once('\t').unwrap_or((note.as_str(), ""));
            for (part, ink, f) in [(warn, NOTE, warn_font), (plain, TEXT, body)] {
                notes.extend(c.wrap(part, f, width).into_iter().map(|line| (line, ink, f)));
            }
        }
        let gaps = (help.len() + values + notes.len()).saturating_sub(1).max(1);
        let step = ((976.0 - hy - 36.0) / gaps as f32).min(39.0);
        if step * k >= body.1 as f32 * 1.08 || body.1 <= 8 {
            break (help, notes, step);
        }
        body.1 -= 1;
    };
    for l in help {
        c.text(geo.x(hx0), geo.y(hy), &l, body, TEXT);
        hy += step;
    }
    if values > 0 {
        let strong = (BODY_FACE, body.1, 600);
        hy += 18.0;
        let columns = v.impact.columns(&mut c, geo, body.1);
        let room = geo.s(hx1 - hx0 - 26.0) - columns.draw_heads(&mut c, geo, hx1, geo.y(hy));
        let heading = c.fit_font(&v.words.options, strong, room);
        c.text(geo.x(hx0), geo.y(hy), &v.words.options, heading, TEXT);
        // A long label can use the empty space on its own line. Never shrink every
        // option just to fit one default tag alongside the widest pair of figures.
        let labels = geo.s(hx1 - hx0 - 26.0);
        let size = v.options.iter().enumerate().map(|(n, (o, current))| {
            let font = (BODY_FACE, body.1, if *current { 600 } else { 400 });
            let available = labels - v.impact.figure_width(&mut c, geo, n, columns);
            c.fit_font(o, font, available).1
        }).min().unwrap_or(body.1);
        hy += step;
        let gap = step.min(38.0);
        let half = gap / 2.0;
        for (n, (o, current)) in v.options.iter().enumerate() {
            if v.choosing == Some(n) {
                c.gradient(geo.x(hx0), geo.y(hy - half), geo.x(hx1), geo.y(hy + half), PICKED_LEFT, PICKED_RIGHT);
                c.rect(geo.x(hx0), geo.y(hy - half), geo.x(hx0 + 6.0), geo.y(hy + half), ACCENT, 1.0, true);
            }
            v.impact.draw_value(&mut c, geo, n, geo.x(hx0 + 13.0), geo.y(hy));
            let (f, ink) = if *current { ((BODY_FACE, size, 600), TEXT) } else { ((BODY_FACE, size, 400), if v.choosing == Some(n) { TEXT } else { SUB }) };
            let from = hy - half;
            v.impact.draw_figure(&mut c, geo, n, hx1, geo.y(hy), columns);
            c.text(geo.x(hx0 + 26.0), geo.y(hy), o, f, ink);
            hy += gap;
            if v.pressable {
                c.parts.push(((geo.x(hx0), geo.y(from), geo.x(hx1), geo.y(hy - half)), Hit::Value(n)));
            }
        }
    }
    hy += 18.0;
    for (line, ink, f) in notes {
        c.text(geo.x(hx0), geo.y(hy), &line, f, ink);
        hy += step;
    }

    #[cfg(test)]
    if audit && v.impact.has_meter() {
        assert!(hy - step <= 996.0, "help runs past the panel: {}", v.help_title);
    }

    // The foot: what the menu says, and the buttons.
    let foot_mid = geo.y(1036.0);
    let foot_px = geo.px(30.0);
    let mut right = geo.x(1884.0);
    for (word, key) in v.words.buttons.iter().rev() {
        right = foot_button(&mut c, geo, right, foot_mid, word, *key, v.pad, foot_px);
        right -= geo.s(36.0);
    }
    if let Some(note) = &v.foot_note {
        let f = (BODY_FACE, geo.px(24.0), 400);
        let beside = right - geo.x(33.0);
        let (mid, room) = if c.width(note, f) <= beside { (foot_mid, beside) } else { (geo.y(990.0), geo.s(1851.0)) };
        let note = c.fitted(note, f, room);
        c.text(geo.x(33.0), mid, &note, f, NOTE);
    }

    // Reset the tab? Over all of it.
    if v.ask_reset {
        // It covers all that was laid out before.
        if let Some(a) = c.audit.as_mut() {
            a.clear();
        }
        c.parts.clear();
        c.rect(0.0, 0.0, w as f32, h as f32, CARD, 1.0, true);
        let big = (HEAD_FACE, geo.px(80.0), 400);
        let mut yy = 448.0;
        // The lines follow the title's size.
        let step = 86.0 * v.text.max(1.0);
        for l in c.wrap(&v.words.reset_title, big, geo.s(900.0)) {
            c.text(geo.x(480.0), geo.y(yy), &l, big, TEXT);
            yy += step;
        }
        let ly = yy - step + 53.0 * v.text.max(1.0);
        c.gradient(geo.x(480.0), geo.y(ly), geo.x(1130.0), geo.y(ly) + geo.s(2.0).max(1.0), ACCENT, mix_rgb(ACCENT, CARD, 0.8));
        let mut ty = ly + 45.0;
        for l in c.wrap(&v.words.reset_text, help_font, geo.s(620.0)) {
            c.text(geo.x(480.0), geo.y(ty), &l, help_font, TEXT);
            ty += 39.0;
        }
        let mut right = geo.x(1884.0);
        right = foot_button(&mut c, geo, right, foot_mid, &v.words.no, 'B', v.pad, foot_px);
        right -= geo.s(36.0);
        foot_button(&mut c, geo, right, foot_mid, &v.words.yes, 'A', v.pad, foot_px);
    }
    let placed = c.audit.take().unwrap_or_default();
    let parts = std::mem::take(&mut c.parts);
    Some(((w, h, if audit { Vec::new() } else { c.finish() }), placed, parts))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every part the mouse can press at every size: on the picture, the arrows and the value over
    /// their row, and the row under the mouse the one whose name is there.
    #[test]
    fn the_mouse_finds_what_is_drawn() {
        let mut s = crate::settings::test_state();
        s.menu.values = Some(Default::default());
        for (w, h) in [(1024, 768), (1280, 720), (1920, 1080), (3440, 1440), (3840, 2160)] {
            for tab in 0..5 {
                s.menu.look.tab = tab;
                s.menu.look.row = vec![0; 5];
                let v = view(&s);
                let (_, placed, parts) = paint_with(&v, w, h, true).expect("a layout");
                let hits = Hits { size: (w, h), parts };
                let find = |x: f32, y: f32| hits.at(x / w as f32, y / h as f32);
                for ((x0, y0, x1, y1), hit) in &hits.parts {
                    assert!(*x0 >= -0.5 && *y0 >= -0.5 && *x1 <= w as f32 + 0.5 && *y1 <= h as f32 + 0.5, "{hit:?} at {w}x{h}");
                }
                let mut n = 0;
                for l in &v.lines {
                    let Line::Row { label, .. } = l else { continue };
                    if let Some(p) = placed.iter().find(|p| p.text == *label && p.x0 < w as f32 / 2.0) {
                        assert_eq!(find(p.x0 + 2.0, p.mid), Some(Hit::Row(n)), "{label} at {w}x{h}");
                    }
                    n += 1;
                }
                for (i, name) in v.tabs.iter().enumerate() {
                    let p = placed.iter().find(|p| p.text == *name).expect("each tab is named");
                    assert_eq!(find((p.x0 + p.x1) / 2.0, p.mid), Some(Hit::Tab(i)), "{name} at {w}x{h}");
                }
                for (word, key) in &v.words.buttons {
                    let p = placed.iter().find(|p| p.text == *word && p.mid > h as f32 * 0.6).expect("each button is named");
                    assert_eq!(find((p.x0 + p.x1) / 2.0, p.mid), Some(Hit::Foot(*key)), "{word} at {w}x{h}");
                }
            }
        }
    }

    #[test]
    fn the_mouse_picks_turns_and_leaves() {
        let mut s = crate::settings::test_state();
        s.menu.values = Some(Default::default());
        s.menu.look.pad = true;
        s.menu.look.row = vec![0; 5];
        // Over a row: it is picked, once, and the keys at the foot are the keyboard's again.
        assert!(point(&mut s, Some(Hit::Row(1)), Pointer::Moved));
        assert!(!s.menu.look.pad && s.menu.look.row[0] == 1);
        assert!(!point(&mut s, Some(Hit::Row(1)), Pointer::Moved), "nothing new to show");
        assert!(!point(&mut s, None, Pointer::Moved));
        // A tab, the arrows beside them.
        assert!(point(&mut s, Some(Hit::Tab(2)), Pointer::Pressed));
        assert_eq!(s.menu.look.tab, 2);
        assert!(point(&mut s, Some(Hit::Turn(false)), Pointer::Pressed));
        assert_eq!(s.menu.look.tab, 1);
        // The list of values: opened, gone over, left by a press beside it, which does nothing else.
        let tabs_ = tabs(&s);
        let list = rows(&tabs_[1]);
        let many = list.iter().position(|i| values_of(&s, i).is_some_and(|(n, _)| n > 2)).expect("a row of several values");
        assert!(point(&mut s, Some(Hit::Act(many)), Pointer::Pressed));
        assert!(s.menu.look.choosing.is_some());
        assert!(point(&mut s, Some(Hit::Value(2)), Pointer::Moved) && s.menu.look.choosing == Some(2));
        assert!(!point(&mut s, Some(Hit::Row(0)), Pointer::Moved) && s.menu.look.row[1] == many);
        assert!(point(&mut s, Some(Hit::Tab(0)), Pointer::Pressed));
        assert_eq!((s.menu.look.choosing, s.menu.look.tab), (None, 1));
        // The reset question takes its own buttons only.
        assert!(point(&mut s, Some(Hit::Foot('Y')), Pointer::Pressed) && s.menu.look.ask_reset);
        assert!(!point(&mut s, Some(Hit::Tab(0)), Pointer::Pressed) && s.menu.look.ask_reset);
        assert!(point(&mut s, Some(Hit::Foot('B')), Pointer::Pressed) && !s.menu.look.ask_reset);
    }

    /// Frame generation's slider: with MVFG every step from 1.1x and the targets, held and dragged by the
    /// mouse, a step at a time by the arrows up to its ends, and from mark to mark by Enter.
    #[test]
    fn frame_generation_is_a_slider() {
        let dir = std::env::temp_dir().join(format!("larp-fg-slider-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let mut s = crate::settings::test_state();
        s.path = dir.join("settings.ini");
        s.menu.values = Some(Default::default());
        let _one = RATES.lock().unwrap_or_else(|e| e.into_inner());
        let o = at(&s, "frame_generation");
        assert_eq!(picks(&s.opts[o]).len(), 4, "off and the whole ones where the generator makes no others");
        larp_gpu::dlssfg::ask_generator(Some(3));
        let (tab, row) = tabs(&s).iter().enumerate().find_map(|(i, t)| Some((i, rows(t).iter().position(|r| *r == Item::Opt(o))?))).unwrap();
        s.menu.look.row = vec![0; tabs(&s).len()];
        (s.menu.look.tab, s.menu.look.row[tab]) = (tab, row);
        let text = |s: &State| s.opts[o].text(s.opts[o].wanted).to_owned();
        let count = picks(&s.opts[o]).len();
        assert_eq!(count, s.opts[o].def.choices.len());
        // Every value has its own place, in order, and the arrows theirs.
        let (_, _, parts) = paint_with(&view(&s), 1920, 1080, true).unwrap();
        let hits = Hits { size: (1920, 1080), parts };
        let places: Vec<_> = hits.parts.iter().filter(|p| matches!(p.1, Hit::Set(r, _) if r == row)).copied().collect();
        assert_eq!(places.len(), count);
        for (k, ((x0, y0, x1, y1), hit)) in places.iter().enumerate() {
            assert!(x1 - x0 >= 6.0, "{k} is {} wide", x1 - x0);
            assert_eq!((hits.at((x0 + x1) / 2.0 / 1920.0, (y0 + y1) / 2.0 / 1080.0), *hit), (Some(Hit::Set(row, k)), Hit::Set(row, k)));
        }
        // Held: it follows the mouse past its ends, and no longer once let go.
        assert!(!point(&mut s, Some(Hit::Set(row, 3)), Pointer::Dragged), "not held");
        assert!(point(&mut s, Some(Hit::Set(row, 1)), Pointer::Pressed));
        assert_eq!((text(&s).as_str(), s.menu.look.choosing), ("auto 30", None));
        assert!(point(&mut s, hits.along(row, 1.0), Pointer::Dragged));
        assert_eq!(text(&s), "4x");
        assert!(!point(&mut s, hits.along(row, 1.0), Pointer::Dragged), "nothing new to show");
        assert!(point(&mut s, hits.along(row, 0.0), Pointer::Dragged));
        assert_eq!(s.opts[o].wanted, None);
        point(&mut s, None, Pointer::Moved);
        assert!(!point(&mut s, Some(Hit::Set(row, 3)), Pointer::Dragged));
        // The arrows: to the end and no further.
        act_on(&mut s, LEFT);
        assert_eq!(s.opts[o].wanted, None);
        for want in ["auto 30", "auto 40", "auto 60", "1.1x", "1.2x"] {
            act_on(&mut s, RIGHT);
            assert_eq!(text(&s), want);
        }
        for want in ["2x", "3x", "4x"] {
            act_on(&mut s, CONFIRM);
            assert_eq!(text(&s), want);
        }
        act_on(&mut s, RIGHT);
        assert_eq!(text(&s), "4x");
        act_on(&mut s, LEFT);
        assert_eq!(text(&s), "3.9x");
        // Another generator: the rate chosen stays where it is, the others are gone.
        larp_gpu::dlssfg::ask_generator(None);
        let left = picks(&s.opts[o]);
        assert_eq!((left.len(), picked_of(&s.opts[o], &left)), (5, 3));
        larp_gpu::dlssfg::ask_rate(0.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The real frame cap's slider: every rate from 15 to 60 by the arrows, which repeat while held, far steps by
    /// Enter, any by the mouse; each reaches the frame clock and the file.
    #[test]
    fn the_real_frame_cap_is_a_slider() {
        let dir = std::env::temp_dir().join(format!("larp-real-cap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let mut s = crate::settings::test_state();
        s.path = dir.join("settings.ini");
        s.menu.values = Some(Default::default());
        let o = at(&s, "real_frame_cap");
        let (tab, row) = tabs(&s).iter().enumerate().find_map(|(i, t)| Some((i, rows(t).iter().position(|r| *r == Item::Opt(o))?))).unwrap();
        s.menu.look.row = vec![0; tabs(&s).len()];
        (s.menu.look.tab, s.menu.look.row[tab]) = (tab, row);
        let text = |s: &State| s.opts[o].text(s.opts[o].wanted).to_owned();
        assert_eq!((s.opts[o].wanted, picks(&s.opts[o]).len()), (None, 47));
        for fps in 15..=60 {
            act_on(&mut s, RIGHT);
            assert_eq!(text(&s), fps.to_string());
            let saved = std::fs::read_to_string(&s.path).expect("saved");
            let file = crate::settings::file::File::parse(&saved);
            assert_eq!(file.entries().filter(|e| e.key == "real_frame_cap").last().map(|e| e.value.to_owned()), Some(fps.to_string()));
        }
        act_on(&mut s, RIGHT);
        assert_eq!(text(&s), "60", "its end");
        for fps in (15..60).rev() {
            act_on(&mut s, LEFT);
            assert_eq!(text(&s), fps.to_string());
        }
        act_on(&mut s, LEFT);
        act_on(&mut s, LEFT);
        assert_eq!(s.opts[o].wanted, None);
        for want in ["15", "20", "25", "30", "40", "50", "60"] {
            act_on(&mut s, CONFIRM);
            assert_eq!(text(&s), want);
        }
        act_on(&mut s, CONFIRM);
        assert_eq!(s.opts[o].wanted, None, "round");
        // Each has its own place under the mouse.
        let (_, _, parts) = paint_with(&view(&s), 1920, 1080, true).unwrap();
        let hits = Hits { size: (1920, 1080), parts };
        for (k, fps) in (0..47).zip(std::iter::once(0).chain(15..=60)) {
            let ((x0, y0, x1, y1), _) = *hits.parts.iter().find(|p| p.1 == Hit::Set(row, k)).expect("a place");
            assert!(x1 - x0 >= 5.0, "{k} is {} wide", x1 - x0);
            point(&mut s, hits.at((x0 + x1) / 2.0 / 1920.0, (y0 + y1) / 2.0 / 1080.0), Pointer::Pressed);
            assert_eq!(s.opts[o].wanted.map_or(0, |i| s.opts[o].def.choices[i].value as u32), fps);
            point(&mut s, None, Pointer::Moved);
        }
        larp_gpu::frame::real::set(0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The width of the view is a slider from 70 to 105 degrees in steps of 5; the game's own, 80, is the default.
    #[test]
    fn the_field_of_view_is_a_slider() {
        let dir = std::env::temp_dir().join(format!("larp-view-width-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let mut s = crate::settings::test_state();
        s.path = dir.join("settings.ini");
        s.menu.values = Some(Default::default());
        let o = at(&s, "field_of_view");
        let (tab, row) = tabs(&s).iter().enumerate().find_map(|(i, t)| Some((i, rows(t).iter().position(|r| *r == Item::Opt(o))?))).unwrap();
        s.menu.look.row = vec![0; tabs(&s).len()];
        (s.menu.look.tab, s.menu.look.row[tab]) = (tab, row);
        assert!(is_slider(&s.opts[o]));
        let shown = |s: &State| pick_text(&s.opts[o], s.opts[o].wanted);
        assert_eq!((s.opts[o].wanted, shown(&s)), (None, "80°".to_owned()));
        for want in ["75°", "70°", "70°"] {
            act_on(&mut s, LEFT);
            assert_eq!(shown(&s), want);
        }
        for want in ["75°", "80°", "85°", "90°", "95°", "100°", "105°", "105°"] {
            act_on(&mut s, RIGHT);
            assert_eq!(shown(&s), want);
        }
        let saved = std::fs::read_to_string(&s.path).expect("saved");
        let file = crate::settings::file::File::parse(&saved);
        assert_eq!(file.entries().filter(|e| e.key == "field_of_view").last().map(|e| e.value.to_owned()), Some("105".to_owned()));
        crate::fov::set(None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The upscaler's mode and its render size are one value in two rows: a mode moves the slider, a percentage of no
    /// mode's makes the mode's row read custom, and from there it goes on to the next mode on either side.
    #[test]
    fn the_mode_and_the_render_size_are_one_value() {
        let dir = std::env::temp_dir().join(format!("larp-render-size-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let mut s = crate::settings::test_state();
        s.path = dir.join("settings.ini");
        s.menu.values = Some(Default::default());
        let o = at(&s, "upscaler_mode");
        let list = rows(&tabs(&s)[0]);
        let mode = list.iter().position(|r| *r == Item::Opt(o)).expect("the mode's row");
        assert_eq!(list[mode + 1], Item::Size(o), "under it");
        s.menu.look.row = vec![0; tabs(&s).len()];
        let text = |s: &State| s.opts[o].text(s.opts[o].wanted).to_owned();
        let shown = |s: &State| {
            let v = view(s);
            let mut values = v.lines.iter().filter_map(|l| if let Line::Row { value, .. } = l { Some(value.split(" · ").next().unwrap().to_owned()) } else { None });
            (values.nth(mode).unwrap(), values.next().unwrap())
        };
        let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(shown(&s), pair("Performance", "50%"));
        // A mode by its row moves the slider; the slider by a step leaves the mode, and comes back to it.
        s.menu.look.row[0] = mode;
        act_on(&mut s, LEFT);
        assert_eq!((text(&s).as_str(), shown(&s)), ("balanced", pair("Balanced", "58%")));
        s.menu.look.row[0] = mode + 1;
        for want in ["59%", "60%"] {
            act_on(&mut s, RIGHT);
            assert_eq!((text(&s).as_str(), shown(&s)), (want, pair("Custom", want)));
            let saved = std::fs::read_to_string(&s.path).expect("saved");
            let file = crate::settings::file::File::parse(&saved);
            assert_eq!(file.entries().filter(|e| e.key == "upscaler_mode").last().map(|e| e.value.to_owned()).as_deref(), Some(want));
        }
        // Enter takes it, and changes nothing.
        act_on(&mut s, CONFIRM);
        assert_eq!((text(&s).as_str(), s.menu.look.choosing), ("60%", None));
        // From custom to the mode on either side; custom is in the list only while it is the value.
        for (key, want) in [(LEFT, "quality"), (RIGHT, "balanced")] {
            s.opts[o].wanted = larp_game::settings::render_choice(60);
            assert_eq!(picks(&s.opts[o]).len(), 6);
            s.menu.look.row[0] = mode;
            act_on(&mut s, key);
            assert_eq!(text(&s), want);
            assert_eq!(picks(&s.opts[o]).len(), 5);
        }
        s.menu.look.row[0] = mode + 1;
        act_on(&mut s, LEFT);
        act_on(&mut s, RIGHT);
        assert_eq!(text(&s), "balanced", "a mode again on its percentage");
        // The default by its name in the file is the default.
        s.opts[o].wanted = larp_game::settings::render_choice(50);
        assert_eq!(shown(&s), pair("Performance", "50%"));
        // The mouse: every percentage has its place; held, the change waits, and let go it is due.
        let (_, _, parts) = paint_with(&view(&s), 1920, 1080, true).unwrap();
        let hits = Hits { size: (1920, 1080), parts };
        for (k, n) in larp_game::settings::RENDER_PERCENTS.enumerate() {
            let ((x0, y0, x1, y1), _) = *hits.parts.iter().find(|p| p.1 == Hit::Set(mode + 1, k)).expect("a place");
            assert!(x1 - x0 >= 4.0, "{n} is {} wide", x1 - x0);
            point(&mut s, hits.at((x0 + x1) / 2.0 / 1920.0, (y0 + y1) / 2.0 / 1080.0), Pointer::Pressed);
            assert_eq!(size_at(&s.opts[o]), k);
            assert!(larp_gpu::dlss::reset_waits());
            assert_eq!(s.menu.look.dragging, Some(mode + 1));
            point(&mut s, None, Pointer::Released);
            assert!(!larp_gpu::dlss::reset_waits() && s.menu.look.dragging.is_none());
        }
        // A mode from the list by a press of the mouse is due at once too, as by Enter; a step by its arrow waits.
        point(&mut s, Some(Hit::Act(mode)), Pointer::Pressed);
        assert!(s.menu.look.choosing.is_some());
        point(&mut s, Some(Hit::Value(2)), Pointer::Pressed);
        assert_eq!((text(&s).as_str(), s.menu.look.unsettled), ("balanced", false));
        point(&mut s, Some(Hit::Step(mode, false)), Pointer::Pressed);
        assert_eq!((text(&s).as_str(), s.menu.look.unsettled), ("quality", true));
        act_on(&mut s, DOWN);
        assert!(s.menu.look.unsettled, "the slider's row is of the same value");
        act_on(&mut s, DOWN);
        assert!(!s.menu.look.unsettled, "left");
        s.menu.look.row[0] = mode + 1;
        s.opts[o].wanted = larp_game::settings::render_choice(100);
        // The slider's ends, and its reset.
        assert_eq!(text(&s), "native");
        act_on(&mut s, RIGHT);
        assert_eq!(text(&s), "native");
        act_on(&mut s, RESET);
        assert_eq!(s.opts[o].wanted, None);
        // Not there with the upscaler off.
        let up = at(&s, "upscaler");
        s.opts[up].wanted = Some(0);
        assert!(!rows(&tabs(&s)[0]).contains(&Item::Size(o)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The size in the row is the one the title is given, for every percentage and at every output.
    #[test]
    fn the_render_size_shown_is_the_one_used() {
        let mut s = crate::settings::test_state();
        let (o, res) = (at(&s, "upscaler_mode"), at(&s, "resolution"));
        for i in 0..s.opts[res].def.choices.len() {
            s.opts[res].wanted = Some(i);
            let (w, h) = output_size(&s);
            for n in sizes() {
                let (a, b) = larp_gpu::dlss::size_of_part(s.opts[o].def.choices[n].value, w, h);
                assert_eq!(with_size(&s, &s.opts[o], Some(n), String::new()), format!(" · {a} × {b}"));
            }
        }
        // (A tie in the choice's own number, just under it in the card side's.)
        assert_eq!(larp_gpu::dlss::size_of_part(0.7, 3840, 2160), (2688, 1504));
    }

    /// Frame generation turned on with the upscaler off brings the upscaler back, and the menu says so.
    #[test]
    fn frame_generation_turned_on_brings_the_upscaler_back() {
        let dir = std::env::temp_dir().join(format!("larp-fg-upscaler-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let mut s = crate::settings::test_state();
        s.path = dir.join("settings.ini");
        s.menu.values = Some(Default::default());
        let _one = RATES.lock().unwrap_or_else(|e| e.into_inner());
        let (fg, up) = (at(&s, "frame_generation"), at(&s, "upscaler"));
        let choice = |s: &State, o: usize, text: &str| s.opts[o].def.choices.iter().position(|c| c.text == text);
        let (off, fsr, twice) = (choice(&s, up, "off"), choice(&s, up, "fsr"), choice(&s, fg, "2x"));
        let native = choice(&s, up, larp_game::settings::TAA_NATIVE);
        // The one there was before; the default where the menu has seen none.
        for (first, back) in [(Some(fsr), fsr), (None, None)] {
            if let Some(first) = first {
                menu::change(&mut s, up, first);
                menu::change(&mut s, up, off);
            } else {
                s.opts[up].wanted = off;
            }
            menu::change(&mut s, fg, twice);
            assert_eq!(s.opts[up].wanted, back);
            assert_eq!(s.menu.note.take().as_deref(), Some(t("look.note.upscaler_back")));
            // Off and on again with an upscaler there: nothing else is touched.
            menu::change(&mut s, fg, None);
            menu::change(&mut s, fg, twice);
            assert_eq!((s.opts[up].wanted, s.menu.note.take()), (back, None));
            menu::change(&mut s, fg, None);
        }
        // The same from the title's own at full size, stepped to past off.
        menu::change(&mut s, up, fsr);
        menu::change(&mut s, up, off);
        menu::change(&mut s, up, native);
        menu::change(&mut s, fg, twice);
        assert_eq!(s.opts[up].wanted, fsr);
        assert_eq!(s.menu.note.take().as_deref(), Some(t("look.note.upscaler_back")));
        // Turning it off leaves the upscaler off.
        menu::change(&mut s, up, off);
        menu::change(&mut s, fg, None);
        assert_eq!(s.opts[up].wanted, off);
        larp_gpu::dlssfg::ask_rate(0.0);
        larp_gpu::dlss::ask_upscaler(None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Held by the tests that choose the frame generator, of which there is one for all.
    pub(super) static RATES: Mutex<()> = Mutex::new(());

    #[test]
    fn the_wheel_scrolls_and_the_row_picked_stays_in_sight() {
        let mut s = crate::settings::test_state();
        s.menu.values = Some(Default::default());
        s.menu.look.tab = 3;
        s.menu.look.row = vec![0; 5];
        let _ = view(&s);
        assert!(!point(&mut s, Some(Hit::List), Pointer::Wheel(1)), "at the top already");
        for _ in 0..200 {
            if !point(&mut s, Some(Hit::List), Pointer::Wheel(-1)) {
                break;
            }
            let v = view(&s);
            let place = Rows::new(&v.lines.iter().map(|l| matches!(l, Line::Heading(_))).collect::<Vec<_>>());
            let scroll = s.menu.look.scroll.borrow()[3];
            assert_eq!(v.scroll, scroll, "showing it does not scroll it back");
            assert!(place.lines[v.picked].0 - scroll >= LIST.0 - 0.5 && place.lines[v.picked].1 - scroll <= LIST.1 + 0.5);
        }
        // To the end, and the last row can be picked there.
        let tabs_ = tabs(&s);
        let place = Rows::new(&lines_of(&tabs_[3]));
        assert_eq!(s.menu.look.scroll.borrow()[3], place.clamped(f32::MAX));
        // The keys from there scroll as little as they must.
        let (row, scroll) = (s.menu.look.row[3], s.menu.look.scroll.borrow()[3]);
        s.menu.look.by_mouse = false;
        act_on(&mut s, DOWN);
        assert_eq!((s.menu.look.row[3], view(&s).scroll), (row + 1, scroll));
        // Back to the first row by the keys: its heading is shown again.
        s.menu.look.row[3] = 0;
        assert_eq!(view(&s).scroll, 0.0);
    }

    #[test]
    fn untested_tabs() {
        assert_eq!(untested_tab("shadow_soft_shadows"), 1);
        assert_eq!(untested_tab("rt_local_shadows"), 1);
        assert_eq!(untested_tab("water_quality"), 3);
        assert_eq!(untested_tab("texture_distance_hd_models"), 2);
        assert_eq!(untested_tab("object_detail_distance"), 2);
        assert_eq!(untested_tab("lighting_quality"), 0);
    }

    #[test]
    fn performance_tab_includes_draw_and_density_sliders() {
        let perf = LAYOUT.iter().find(|(tab, _)| *tab == "look.tab.performance").expect("performance tab");
        for key in ["draw_scale", "crowd_density", "traffic_density"] {
            assert!(perf.1.iter().any(|(_, items)| items.contains(&key)), "{key}");
        }
    }

    fn at(s: &crate::settings::State, key: &str) -> usize {
        s.opts.iter().position(|o| o.def.key == key).expect(key)
    }

    fn shown(s: &crate::settings::State, key: &str) -> bool {
        tabs(s).iter().any(|t| rows(t).contains(&Item::Opt(at(s, key))))
    }

    /// A row that does nothing as the others stand is not there, and comes back when it does.
    /// Resetting a tab puts back every row of it, those taken at the next start too, to the
    /// launcher's default where it has one.
    #[test]
    fn a_tab_reset_covers_the_start_rows() {
        let dir = std::env::temp_dir().join(format!("larp-tab-reset-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let mut s = crate::settings::test_state();
        s.path = dir.join("settings.ini");
        s.defaults = crate::settings::defaults("frame_rate=60");
        for key in ["stream_budget", "card_budget", "stretch"] {
            let start = crate::settings::extra::start(key).expect("a start option");
            crate::settings::extra::set(&mut s, start, 1);
        }
        let at = |s: &State, key: &str| s.opts.iter().position(|o| o.def.key == key).expect(key);
        let (rate, scale) = (at(&s, "frame_rate"), at(&s, "draw_scale"));
        menu::change(&mut s, rate, Some(0));
        menu::change(&mut s, scale, Some(0));
        s.menu.look.tab = all_tabs(&s).iter().position(|t| t.name == "look.tab.performance").expect("the tab");
        s.menu.look.ask_reset = true;
        act_on(&mut s, CONFIRM);
        let kept = crate::settings::menu_values(&s.path);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(s.opts[rate].text(s.opts[rate].wanted), "60");
        assert_eq!(s.opts[scale].wanted, None);
        assert_eq!(kept.keys().collect::<Vec<_>>(), ["stretch"], "of another tab");
    }

    /// With the upscaler off the size told is the one the title draws in this run, whatever its render scale says, and that
    /// option has no row in either menu.
    #[test]
    fn the_titles_own_size_is_told_beside_off() {
        let mut s = crate::settings::test_state();
        let (upscaler, resolution, scale) = (at(&s, "upscaler"), at(&s, "resolution"), at(&s, "scaling_mode"));
        let size = |s: &State, text: &str| {
            let i = s.opts[resolution].def.choices.iter().position(|c| c.text == text);
            assert!(i.is_some(), "{text}");
            i
        };
        for (output, told) in [("1920x1080", "Off · 1280 × 720"), ("2560x1440", "Off · 1706 × 960"), ("3840x2160", "Off · 2560 × 1440")] {
            (s.opts[resolution].wanted, s.opts[resolution].running) = (size(&s, output), size(&s, output));
            for picked in [None, Some(0), Some(1)] {
                s.opts[scale].wanted = picked;
                assert_eq!(with_size(&s, &s.opts[upscaler], Some(0), "Off".to_owned()), told);
            }
        }
        let of = |text: &str| s.opts[upscaler].def.choices.iter().position(|c| c.text == text);
        assert_eq!(with_size(&s, &s.opts[upscaler], of("fsr"), "FSR".to_owned()), "FSR");
        let native = of(larp_game::settings::TAA_NATIVE);
        assert_eq!(with_size(&s, &s.opts[upscaler], native, pick_text(&s.opts[upscaler], native)), "TAA (Native) · 3840 × 2160");
        assert_eq!(with_size(&s, &s.opts[upscaler], None, "DLSS or FSR".to_owned()), "DLSS or FSR");
        assert!((0..4).all(|page| !menu::on_page(&s, page).contains(&scale)));
    }

    #[test]
    fn rows_that_do_nothing_are_not_shown() {
        let mut s = crate::settings::test_state();
        for key in WITHOUT_READER {
            assert!(!shown(&s, key), "{key}");
        }
        // DLSS or FSR upscales by default, no frames are generated.
        assert!(shown(&s, "upscaler_mode") && shown(&s, "upscaler_sharpening") && !shown(&s, "scaling_mode"));
        assert!(!shown(&s, "frame_generator"));
        let (upscaler, generation, blur, rate) = (at(&s, "upscaler"), at(&s, "frame_generation"), at(&s, "motion_blur"), at(&s, "frame_rate"));
        s.opts[generation].wanted = Some(1);
        // (The title's own, at either size.)
        for own in [0, 1] {
            s.opts[upscaler].wanted = Some(own);
            assert!(!shown(&s, "upscaler_mode") && !shown(&s, "upscaler_sharpening") && !shown(&s, "scaling_mode"));
        }
        assert!(shown(&s, "frame_generator"));
        // Not known yet what the title has: shown.
        assert!(shown(&s, "motion_blur_scale") && shown(&s, "sync_interval"));
        s.opts[blur].title = Some(0.0);
        s.opts[rate].title = Some(60.0);
        assert!(!shown(&s, "motion_blur_scale") && !shown(&s, "sync_interval"));
        s.opts[blur].wanted = Some(1);
        assert!(shown(&s, "motion_blur_scale"));
    }

    /// The shader heap's row, by a key or pad and by the list, with the settings' lock held as
    /// its callers hold it: Windows' question stands on another thread, where the window's
    /// procedure finds the lock free once the press is done, and the answer is told of after.
    #[test]
    fn the_shader_heap_is_asked_for_with_no_lock_held() {
        use super::super::extra;
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::time::Duration;
        static CALLS: AtomicU32 = AtomicU32::new(0);
        fn question() -> bool {
            // What a message handled inside ShellExecuteW comes to.
            menu::pointer(0.5, 0.5, Pointer::Released);
            // Refused, then given.
            CALLS.fetch_add(1, Ordering::SeqCst) == 1
        }
        *extra::STAND_IN.lock().unwrap() = Some(question);
        // On a thread, so that the old fault fails here and does not stand for good.
        let (done, wait) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            extra::HEAP_READ.set(Some(None));
            let mut s = crate::settings::test_state();
            s.menu.look.row.resize(tabs(&s).len(), 0);
            let (tab, row) = tabs(&s).iter().enumerate().find_map(|(n, t)| Some((n, rows(t).iter().position(|r| *r == Item::Heap)?))).expect("its row");
            (s.menu.look.tab, s.menu.look.row[tab]) = (tab, row);
            for (round, refused) in [(0, true), (1, false)] {
                let held = crate::settings::state();
                if round == 0 {
                    act_on(&mut s, RIGHT);
                } else {
                    set_to(&mut s, Item::Heap, 1);
                }
                // The question is open for as long as the lock is held: no other beside it.
                assert!(s.menu.note.take().is_some());
                assert!(extra::heap_waits(&s) && !heap_answered(&mut s));
                set_to(&mut s, Item::Heap, 1);
                assert!(s.menu.note.take().is_some());
                drop(held);
                while !heap_answered(&mut s) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert_eq!(CALLS.load(Ordering::SeqCst), round + 1);
                // (In whatever language: another test changes it.) Given, it names the size.
                assert_eq!(s.menu.note.as_deref().map(|n| n.contains("2048")), Some(!refused));
                assert_eq!(extra::asked(), (!refused).then_some(2048));
                assert!(!extra::heap_waits(&s));
            }
            let _ = done.send(());
        });
        wait.recv_timeout(Duration::from_secs(20)).expect("the menu stood in Windows' question");
    }

    #[test]
    fn smoother_frame_generation_is_offered_with_frame_generation_only_and_warns() {
        let dir = std::env::temp_dir().join(format!("larp-fg-queue-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let mut s = crate::settings::test_state();
        s.path = dir.join("settings.ini");
        let i = crate::settings::extra::start("fg_present_queue").expect("a start option");
        let row = |s: &State| tabs(s).iter().enumerate().find_map(|(tab, t)| Some((tab, rows(t).iter().position(|r| *r == Item::Start(i))?)));
        assert_eq!(row(&s), None, "no frames are generated by default");
        let generation = at(&s, "frame_generation");
        s.opts[generation].wanted = Some(1);
        let (tab, at) = row(&s).expect("its row");
        assert_eq!(rows(&tabs(&s)[tab])[at - 1], Item::Opt(self::tests::at(&s, "frame_generator")));
        s.menu.look.row.resize(tabs(&s).len(), 0);
        (s.menu.look.tab, s.menu.look.row[tab]) = (tab, at);
        // Off, with the warning in the help beside it, and that it is for the next start.
        let v = view(&s);
        assert_eq!(crate::settings::extra::current(&s, i), 0);
        // (In whatever language: another test changes it.)
        assert!(v.help_text.contains("OptiScaler") && !v.notes.is_empty());
        act_on(&mut s, RIGHT);
        assert!(s.menu.note.is_some());
        assert_eq!(crate::settings::menu_value(&s.path, "fg_present_queue").as_deref(), Some("1"));
        // Off again: nothing kept, nothing said; so with the tab's reset and the built-in defaults.
        act_on(&mut s, RIGHT);
        assert_eq!((s.menu.note.as_deref(), crate::settings::menu_value(&s.path, "fg_present_queue")), (None, None));
        set_to(&mut s, Item::Start(i), 1);
        assert!(s.menu.note.is_some());
        s.menu.look.ask_reset = true;
        act_on(&mut s, CONFIRM);
        assert_eq!(crate::settings::menu_value(&s.path, "fg_present_queue"), None);
        set_to(&mut s, Item::Start(i), 1);
        crate::settings::restore::run(&mut s, crate::settings::restore::Kind::Builtin);
        assert_eq!(crate::settings::menu_value(&s.path, "fg_present_queue"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// DLSS's frame generation has no place in the menu of another maker's card, but a saved one is shown as saved.
    /// An NVIDIA card keeps it: what is missing there can be put right.
    #[test]
    fn dlss_frame_generation_is_offered_unless_it_is_known_not_to_run() {
        let mut s = crate::settings::test_state();
        let o = at(&s, "frame_generator");
        let named = |s: &State, name: &str| s.opts[o].def.choices.iter().position(|c| c.text == name);
        let (dlss, fsr) = (named(&s, "dlss"), named(&s, "fsr"));
        assert!(picks(&s.opts[o]).contains(&dlss), "not known yet");
        crate::settings::DLSS_GENERATION_NOT_HERE.set(true);
        assert!(picks(&s.opts[o]).contains(&dlss), "an NVIDIA card");
        super::super::extra::NVIDIA.set(false);
        assert!(!picks(&s.opts[o]).contains(&dlss));
        s.opts[o].wanted = dlss;
        let all = picks(&s.opts[o]);
        assert_eq!(all[picked_of(&s.opts[o], &all)], dlss);
        s.opts[o].wanted = fsr;
        assert!(!picks(&s.opts[o]).contains(&dlss), "gone once another is chosen");
    }

    /// Loading managed while it is late: a row in both menus on few processors alone, off until it is chosen, kept in
    /// the file, at once and not at the next start; the variable holds it.
    #[test]
    fn managed_loading_is_offered_on_few_processors_only_and_kept() {
        let dir = std::env::temp_dir().join(format!("larp-managed-row-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = crate::settings::test_state();
        s.path = dir.join("settings.ini");
        let o = at(&s, "managed_loading");
        let there = |s: &State| {
            let new = tabs(s).iter().any(|t| rows(t).contains(&Item::Opt(o)));
            assert_eq!(new, menu::has_row(s, o), "in both or in none");
            new
        };
        let kept = |s: &State| {
            let file = crate::settings::file::File::parse(&std::fs::read_to_string(&s.path).unwrap());
            file.entries().filter(|e| e.key == "managed_loading").last().map(|e| e.value.to_owned())
        };
        assert!(there(&s));
        assert_eq!((is_on(&s, "managed_loading"), s.opts[o].written(), s.opts[o].when(false)), (Some(false), None, When::Now));
        set_to(&mut s, Item::Opt(o), 1);
        assert_eq!((is_on(&s, "managed_loading"), s.opts[o].written(), kept(&s).as_deref()), (Some(true), Some(1.0), Some("on")));
        // On another processor the saved choice stays in the file, out of sight, and does nothing there.
        crate::settings::FEW_PROCESSORS.set(false);
        assert!(!there(&s));
        crate::settings::FEW_PROCESSORS.set(true);
        assert!(there(&s));
        set_to(&mut s, Item::Opt(o), 0);
        assert_eq!((is_on(&s, "managed_loading"), kept(&s).as_deref()), (Some(false), Some("default")));
        // The variable goes before the choice, and the row does not change it.
        s.opts[o].env = Some(("0".to_owned(), 0.0));
        s.opts[o].wanted = Some(1);
        s.opts[o].running = Some(1);
        assert_eq!((s.opts[o].written(), values_of(&s, &Item::Opt(o))), (Some(0.0), None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// NVIDIA's unlocker has a row on NVIDIA's cards, and elsewhere only while a saved one is on.
    #[test]
    fn the_mfg_unlocker_is_offered_on_nvidia_cards_only() {
        let dir = std::env::temp_dir().join(format!("larp-mfg-row-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = crate::settings::test_state();
        s.path = dir.join("settings.ini");
        let i = crate::settings::extra::start("mfg_unlocker").expect("the row");
        let there = |s: &State| tabs(s).iter().any(|t| rows(t).contains(&Item::Start(i)));
        assert!(there(&s));
        crate::settings::extra::NVIDIA.set(false);
        assert!(!there(&s));
        set_to(&mut s, Item::Start(i), 1);
        assert!(there(&s), "on: it can be turned off");
        set_to(&mut s, Item::Start(i), 0);
        assert!(!there(&s));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// HelixSR's frame generation has no place in either menu where it is not there, but a saved one is
    /// read and shown as saved.
    #[test]
    fn helixsr_frame_generation_is_not_offered_without_its_dll() {
        let mut s = crate::settings::test_state();
        let o = at(&s, "frame_generator");
        let def = s.opts[o].def;
        let helix = def.choices.iter().position(|c| c.text == "helixsr").expect("the choice");
        assert_eq!(crate::settings::parse(def, "helixsr"), Some(Some(helix)));
        assert!(!picks(&s.opts[o]).contains(&Some(helix)) && picks(&s.opts[o]).len() == def.choices.len());
        s.opts[o].wanted = Some(helix);
        let picks = picks(&s.opts[o]);
        assert_eq!(picks[picked_of(&s.opts[o], &picks)], Some(helix));
    }

    /// What frame generation and Native take of a small card's memory stands with their rows there, and
    /// nowhere else; no choice changes for it.
    #[test]
    fn a_small_cards_memory_is_told_of_beside_the_choices() {
        let _one = RATES.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = crate::settings::test_state();
        let generation = at(&s, "frame_generation");
        s.opts[generation].wanted = Some(1);
        let notes = |s: &mut State, key: &str| {
            let o = at(s, key);
            let (tab, row) = tabs(s).iter().enumerate().find_map(|(i, t)| Some((i, rows(t).iter().position(|r| *r == Item::Opt(o))?))).unwrap();
            s.menu.look.row = vec![0; tabs(s).len()];
            (s.menu.look.tab, s.menu.look.row[tab]) = (tab, row);
            view(s).notes.join("\n")
        };
        let (fg, native) = (t("look.note.small_card.frame_generation"), t("look.note.small_card.upscaler"));
        let wanted: Vec<_> = s.opts.iter().map(|o| o.wanted).collect();
        for small in [false, true] {
            crate::settings::SMALL_CARD.set(small);
            assert_eq!(notes(&mut s, "frame_generation").contains(fg), small);
            assert_eq!(notes(&mut s, "frame_generator").contains(fg), small);
            assert_eq!(notes(&mut s, "upscaler_mode").contains(native), small);
            assert!(!notes(&mut s, "texture_detail").contains("7 GB"));
        }
        crate::settings::SMALL_CARD.set(false);
        assert_eq!(s.opts.iter().map(|o| o.wanted).collect::<Vec<_>>(), wanted);
    }

    /// FSR makes one frame to each of the game's: no 3x or 4x to choose, but a saved one is not shown as another.
    #[test]
    fn the_factors_are_those_the_generator_makes() {
        let _one = RATES.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = crate::settings::test_state();
        let o = at(&s, "frame_generation");
        let texts = |s: &State| picks(&s.opts[o]).iter().map(|&p| pick_text(&s.opts[o], p)).collect::<Vec<_>>()[1..].to_vec();
        assert_eq!(texts(&s), ["2x", "3x", "4x"]);
        crate::settings::MOST_GENERATED.set(1);
        assert_eq!(texts(&s), ["2x"]);
        let four = s.opts[o].def.choices.iter().position(|c| c.text == "4x");
        s.opts[o].wanted = four;
        assert_eq!(texts(&s), ["2x", "4x"]);
        let picks = picks(&s.opts[o]);
        assert_eq!(picks[picked_of(&s.opts[o], &picks)], four);
    }

    /// The light picked is written by its name, whatever the card and whatever was chosen before: on a card with little memory
    /// `default` would be the simple one again at the next start.
    #[test]
    fn a_light_picked_is_written_by_its_name() {
        for small in [false, true] {
            crate::settings::LIGHT_BY_CARD.set(small);
            for before in [None, Some(0), Some(1)] {
                let mut s = crate::settings::test_state();
                let o = at(&s, "lighting");
                s.opts[o].wanted = before;
                let now = before.unwrap_or(usize::from(small));
                assert_eq!(values_of(&s, &Item::Opt(o)), Some((2, now)), "small {small}, {before:?}");
                set_to(&mut s, Item::Opt(o), 1 - now);
                let written = s.file.entries().filter(|e| e.key == "lighting").last().map(|e| e.value.to_owned());
                assert_eq!(written.as_deref(), Some(["normal", "simple"][1 - now]), "small {small}, {before:?}");
            }
        }
        crate::settings::LIGHT_BY_CARD.set(false);
    }

    /// Each value of each option once, by a name of its own, and the one it has found again.
    #[test]
    fn the_values_of_a_row_are_what_can_be_chosen() {
        let _one = RATES.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = crate::settings::test_state();
        for title in [None, Some(0.0), Some(1.0)] {
            for o in 0..s.opts.len() {
                if s.opts[o].def.target.layer_default().is_none() {
                    s.opts[o].title = title;
                }
                let picks = picks(&s.opts[o]);
                let key = s.opts[o].def.key;
                let names: std::collections::HashSet<String> = picks.iter().map(|&p| pick_text(&s.opts[o], p)).collect();
                assert_eq!(names.len(), picks.len(), "{key}: {names:?}");
                for (n, &p) in picks.iter().enumerate() {
                    s.opts[o].wanted = p;
                    assert_eq!(values_of(&s, &Item::Opt(o)), Some((picks.len(), n)), "{key}");
                }
                // The default written out by its name in the file is the default's row.
                if let Some(d) = default_choice(&s.opts[o]) {
                    s.opts[o].wanted = Some(d);
                    let named = key == "lighting";
                    assert_eq!(picks[picked_of(&s.opts[o], &picks)], named.then_some(d), "{key}");
                }
                s.opts[o].wanted = None;
                assert!(is_default(&s.opts[o], picks[picked_of(&s.opts[o], &picks)]) || s.opts[o].title.is_none(), "{key}");
            }
        }
        // The layer's options but these three say what their default is by one of their values.
        let open: Vec<&str> =
            s.opts.iter().filter(|o| o.def.target.layer_default().is_some() && default_choice(o).is_none()).map(|o| o.def.key).collect();
        assert_eq!(open, ["upscaler", "borderless", "frame_generator"]);
    }

    /// An option that is not offered has no row in either style of the menu.
    #[test]
    fn a_hidden_option_has_no_row() {
        let mut s = crate::settings::test_state();
        for chosen in [None, Some(1)] {
            for &key in larp_game::settings::HIDDEN {
                let at = s.opts.iter().position(|o| o.def.key == key).expect(key);
                s.opts[at].wanted = chosen;
                assert!(!tabs(&s).iter().flat_map(rows).any(|i| i == Item::Opt(at)), "{key}");
                assert!(!menu::has_row(&s, at), "{key} in the classic panel");
            }
            for key in ["texture_detail", "upscaler"] {
                let at = s.opts.iter().position(|o| o.def.key == key).expect(key);
                assert!(tabs(&s).iter().flat_map(rows).any(|i| i == Item::Opt(at)) && menu::has_row(&s, at), "{key}");
            }
        }
    }

    /// Quitting takes two presses, and the performance panel waits for no restart.
    #[test]
    fn quit_asks_first_and_the_performance_panel_is_not_marked_as_waiting() {
        let mut s = crate::settings::test_state();
        s.menu.values = Some(Default::default());
        let find = |s: &State, item: Item| tabs(s).iter().enumerate().find_map(|(tab, t)| Some((tab, rows(t).iter().position(|r| *r == item)?))).unwrap();
        let panel = Item::Start(super::super::extra::start("perf_overlay").unwrap());
        let (tab, row) = find(&s, panel);
        let (_, quit) = find(&s, Item::Quit);
        s.menu.look.row.resize(tabs(&s).len(), 0);
        s.menu.look.tab = tab;
        s.menu.look.row[tab] = row;
        s.menu.values = Some([("perf_overlay".to_owned(), "compact".to_owned())].into());
        let v = view(&s);
        assert!(v.lines.iter().all(|l| !matches!(l, Line::Row { pending: true, .. })) && v.foot_note.is_none());
        s.menu.look.row[tab] = quit;
        press(&mut s, CONFIRM);
        assert_eq!(s.menu.note.as_deref(), Some(t("look.quit.again")));
    }

    /// Every option and every start option is in exactly one section, the
    /// untested tab comes before the last one, and the last holds the ways
    /// back.
    #[test]
    fn every_option_is_in_exactly_one_section() {
        let s = crate::settings::test_state();
        let tabs = all_tabs(&s);
        let mut opts = vec![0usize; s.opts.len()];
        let mut starts = vec![0usize; super::super::extra::STARTS.len()];
        let (mut launch, mut builtin) = (0, 0);
        for item in tabs.iter().flat_map(|t| t.sections.iter()).flat_map(|sec| sec.items.iter()) {
            match *item {
                Item::Opt(o) => opts[o] += 1,
                Item::Start(i) => starts[i] += 1,
                Item::RestoreLaunch => launch += 1,
                Item::RestoreBuiltin => builtin += 1,
                _ => {}
            }
        }
        for (o, n) in opts.iter().enumerate() {
            assert_eq!(*n, 1, "option {} is in {n} sections", s.opts[o].def.key);
        }
        for (i, n) in starts.iter().enumerate() {
            assert_eq!(*n, 1, "start option {} is in {n} sections", super::super::extra::STARTS[i].key);
        }
        assert_eq!((launch, builtin), (1, 1));
        let names: Vec<&str> = tabs.iter().map(|t| t.name).collect();
        assert_eq!(names.last(), Some(&"look.tab.more"));
        let untested = names.iter().position(|n| *n == "look.tab.untested");
        assert_eq!(untested, Some(names.len() - 2));
        assert!(names.len() <= 6, "{names:?}");
    }

    #[test]
    fn controls_tab_includes_keyboard_driving_toggle() {
        let controls = LAYOUT
            .iter()
            .find(|(tab, _)| *tab == "look.tab.controls")
            .expect("controls tab");
        assert!(
            controls
                .1
                .iter()
                .any(|(_, items)| items.contains(&"*keyboard_driving"))
        );
    }

    fn sample(ask_reset: bool) -> View {
        let row = |label: &str, control| Line::Row {
            label: label.into(),
            value: "b".into(),
            values: vec!["a".into(), "b".into()],
            control,
            dim: false,
            pending: true,
        };
        View {
            impact: Default::default(),
            scroll: 0.0,
            pressable: true,
            chinese: false,
            title: "LumeGX SETTINGS".into(),
            tabs: (0..7).map(|i| format!("TAB NUMBER {i}")).collect(),
            tab: 5,
            lines: vec![Line::Heading("H".into()), row("one", Control::Choice), row("two", Control::Switch(true))],
            picked: 1,
            help_title: "T".into(),
            help_text: "some help text that wraps".into(),
            options: vec![("a".into(), true), ("b".into(), false)],
            choosing: None,
            notes: vec!["note\tplain".into()],
            foot_note: Some("pending".into()),
            pad: false,
            ask_reset,
            see: 20,
            text: 1.0,
            words: Words {
                options: "Options".into(),
                buttons: [('Y', "RESET ALL"), ('X', "RESET"), ('T', "TAB"), ('A', "SELECT"), ('B', "BACK")].map(|(k, w)| (w.to_owned(), k)),
                reset_title: "RESET?".into(),
                reset_text: "text".into(),
                yes: "YES".into(),
                no: "NO".into(),
            },
        }
    }

    #[test]
    fn paints() {
        for ask in [false, true] {
            let (w, h, px) = paint(&sample(ask), 1280, 720).expect("painted");
            assert_eq!(px.len(), (w * h) as usize);
            assert!(px.iter().any(|p| p[3] == 255));
        }
        // The background is see-through.
        let (_, _, px) = paint(&sample(false), 1280, 720).unwrap();
        assert!(px.iter().any(|p| p[3] == 204));
    }

    /// The colours stay legible: text at 4.5:1 on its ground, dim text at 3:1, also
    /// with a white scene behind the ground at the see-through it starts with.
    #[test]
    fn text_stands_out_from_its_ground() {
        let light = |c: Rgb| {
            let l = |v: u8| {
                let v = f32::from(v) / 255.0;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * l(c.0) + 0.7152 * l(c.1) + 0.0722 * l(c.2)
        };
        let contrast = |a: Rgb, b: Rgb| {
            let (a, b) = (light(a), light(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        let white = (255, 255, 255);
        let see = f32::from(crate::settings::menu::SEE_DEFAULT) / 100.0;
        let mut grounds = Vec::new();
        for g in [GROUND_TOP, GROUND_FOOT] {
            grounds.extend([g, mix_rgb(g, white, see)]);
        }
        let mut pairs = vec![(TEXT, CARD, 4.5), (TEXT, FIELD, 4.5), (TEXT, ACCENT_GROUND, 4.5), (TEXT, PICKED_LEFT, 4.5), (TEXT, PICKED_RIGHT, 4.5)];
        for g in grounds {
            // A tab not shown is the text's colour laid thinly over the ground.
            pairs.extend([(TEXT, g, 4.5), (TEXT, mix_rgb(g, TEXT, 0.12), 4.5), (SUB, g, 4.5), (NOTE, g, 4.5), (DIM, g, 3.0)]);
        }
        for (ink, ground, least) in pairs {
            let c = contrast(ink, ground);
            println!("{ink:?} on {ground:?}: {c:.1}");
            assert!(c >= least, "{ink:?} on {ground:?}: {c:.2}, not {least}");
        }
    }

    /// The pictures of each tab of the menu as it is now, as .ppm files in the folder `LARP_MENU_TABS`.
    #[test]
    #[ignore = "writes pictures; run with LARP_MENU_TABS"]
    fn tab_pictures() {
        let Some(dir) = std::env::var_os("LARP_MENU_TABS") else { return };
        let mut s = crate::settings::test_state();
        // `LARP_MENU_RATE`: frame generation's slider at this value, with the generator that has them all.
        if let Ok(rate) = std::env::var("LARP_MENU_RATE") {
            larp_gpu::dlssfg::ask_generator(Some(3));
            let o = at(&s, "frame_generation");
            s.opts[o].wanted = s.opts[o].def.choices.iter().position(|c| c.text == rate);
            let row = tabs(&s).iter().find_map(|t| rows(t).iter().position(|r| *r == Item::Opt(o))).unwrap();
            s.menu.look.row = vec![row; tabs(&s).len()];
        }
        for tab in 0..tabs(&s).len() {
            s.menu.look.tab = tab;
            s.menu.look.row.resize(tabs(&s).len(), 0);
            let (w, h, px) = paint(&view(&s), 1920, 1080).unwrap();
            let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
            for p in px {
                ppm.extend_from_slice(&p[..3]);
            }
            std::fs::write(std::path::Path::new(&dir).join(format!("tab{tab}.ppm")), ppm).unwrap();
        }
    }

    /// The outputs the menu must hold up at: small, 16:10, 21:9, 4K and 4:3.
    const OUTPUTS: [(u32, u32); 9] =
        [(1280, 720), (1280, 800), (1366, 768), (1920, 1080), (2560, 1080), (3440, 1440), (2560, 1440), (3840, 2160), (1024, 768)];

    /// What is wrong with the layout of `v` at `w` x `h`: a text past the edge of the screen or of
    /// the 16:9 area the menu is laid out in, past its column, or over another text.
    pub(super) fn layout_faults(v: &View, w: u32, h: u32) -> Vec<String> {
        let (_, placed, _) = paint_with(v, w, h, true).expect("laid out");
        let k = (w as f32 / 1920.0).min(h as f32 / 1080.0);
        let (ox, oy) = ((w as f32 - 1920.0 * k) / 2.0, (h as f32 - 1080.0 * k) / 2.0);
        let mut faults = Vec::new();
        // The tab strip slides and hides what does not fit on purpose.
        let strip = |p: &Placed| ((p.mid - oy) / k) < 125.0;
        let boxes: Vec<&Placed> = placed.iter().filter(|p| !p.text.is_empty() && !strip(p)).collect();
        for p in &boxes {
            let (xr0, xr1) = ((p.x0 - ox) / k, (p.x1 - ox) / k);
            let yr = (p.mid - oy) / k;
            let half = p.px / 2.0;
            if p.x0 < -0.5 || p.x1 > w as f32 + 0.5 || p.mid - half < -0.5 || p.mid + half > h as f32 + 0.5 {
                faults.push(format!("off the screen: {:?}", p.text));
            } else if xr0 < -0.5 || xr1 > 1920.5 || yr > 1080.0 {
                faults.push(format!("off the menu's area: {:?}", p.text));
            }
            // The list's column, and the help's (the reset question has its own place).
            if !v.ask_reset && (171.0..960.0).contains(&yr) {
                if xr0 < 1100.0 && xr1 > 985.0 {
                    faults.push(format!("past the list's column: {:?} ({xr1:.0})", p.text));
                }
                if xr0 >= 1100.0 && xr1 > 1870.0 {
                    faults.push(format!("past the help's column: {:?} ({xr1:.0})", p.text));
                }
            }
        }
        for (i, a) in boxes.iter().enumerate() {
            for b in &boxes[i + 1..] {
                let apart_y = (a.mid - b.mid).abs() >= 0.4 * (a.px + b.px);
                let apart_x = a.x1 <= b.x0 + 1.0 || b.x1 <= a.x0 + 1.0;
                if !apart_y && !apart_x {
                    faults.push(format!("over each other: {:?} and {:?}", a.text, b.text));
                }
            }
        }
        faults
    }

    /// Every tab, at every output, text size and language, with the first and the last row picked
    /// (and the list of a row opened, and the reset question): no text past an edge or its column,
    /// and none over another.
    #[test]
    fn the_layout_holds_at_every_size_text_size_and_language() {
        let _one = RATES.lock().unwrap_or_else(|e| e.into_inner());
        // The generator with every rate: frame generation's slider is then at its longest. And the notes of a
        // small card, which make its help longer.
        larp_gpu::dlssfg::ask_generator(Some(3));
        crate::settings::SMALL_CARD.set(true);
        let mut faults: Vec<String> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for lang in ["en", "de", "es", "fr", "pl", "pt-BR", "tr", "zh-CN", "zh-TW"] {
            larp_core::i18n::initialize(Some(lang));
            for text in ["small", "xlarge"] {
                let mut s = crate::settings::test_state();
                s.menu.values = Some([("text".to_owned(), text.to_owned())].into());
                let generation = at(&s, "frame_generation");
                s.opts[generation].wanted = Some(1);
                let count = tabs(&s).len();
                for tab in 0..count {
                    s.menu.look.tab = tab;
                    let list = rows(&tabs(&s)[tab]);
                    let n = list.len();
                    // And the row with the longest help.
                    let long = crate::settings::extra::start(crate::settings::extra::FG_QUEUE).map(Item::Start);
                    let long = list.iter().position(|i| Some(*i) == long);
                    let slider = list.iter().position(|i| *i == Item::Opt(generation));
                    // And the one with the values and a small card's note.
                    let mode = at(&s, "upscaler_mode");
                    let mode = list.iter().position(|i| *i == Item::Opt(mode));
                    let size = list.iter().position(|i| matches!(i, Item::Size(_)));
                    for at in [0, n - 1].into_iter().chain(long).chain(slider).chain(mode).chain(size) {
                        s.menu.look.row = vec![at; count];
                        let mut v = view(&s);
                        for (w, h) in OUTPUTS {
                            for (open, ask) in [(None, false), (Some(0), false), (None, true)] {
                                v.choosing = open;
                                v.ask_reset = ask;
                                for f in layout_faults(&v, w, h) {
                                    // Each fault once, with where it was first met.
                                    if seen.insert(f.clone()) {
                                        faults.push(format!("{lang} {text} {w}x{h} tab {tab} row {at} open {open:?} ask {ask}: {f}"));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        larp_core::i18n::initialize(Some("en"));
        larp_gpu::dlssfg::ask_generator(None);
        crate::settings::SMALL_CARD.set(false);
        assert!(faults.is_empty(), "{} faults, first: {:#?}", faults.len(), &faults[..faults.len().min(25)]);
    }

    /// Every tab at the sizes, text sizes and languages the menu must hold up at, as .ppm files in
    /// the folder `LARP_MENU_SHEETS` (the row picked is the first, or with `LARP_MENU_LAST` the last of each tab).
    #[test]
    #[ignore = "writes pictures; run with LARP_MENU_SHEETS"]
    fn size_sheets() {
        let Some(dir) = std::env::var_os("LARP_MENU_SHEETS") else { return };
        let last = std::env::var_os("LARP_MENU_LAST").is_some();
        let sizes = [(1280, 720), (1280, 800), (1366, 768), (1920, 1080), (2560, 1080), (3440, 1440), (2560, 1440), (3840, 2160), (1024, 768)];
        for lang in ["en", "de", "zh-CN"] {
            larp_core::i18n::initialize(Some(lang));
            for text in ["small", "xlarge"] {
                let mut s = crate::settings::test_state();
                s.menu.values = Some([("text".to_owned(), text.to_owned())].into());
                let count = tabs(&s).len();
                for tab in 0..count {
                    s.menu.look.tab = tab;
                    let n = rows(&tabs(&s)[tab]).len();
                    s.menu.look.row = vec![if last { n - 1 } else { 0 }; count];
                    let v = view(&s);
                    for (w, h) in sizes {
                        let (w, h, px) = paint(&v, w, h).unwrap();
                        let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
                        for p in px {
                            ppm.extend_from_slice(&p[..3]);
                        }
                        let name = format!("{lang}-{text}-{w}x{h}-t{tab}{}.ppm", if last { "L" } else { "" });
                        std::fs::write(std::path::Path::new(&dir).join(name), ppm).unwrap();
                    }
                }
            }
        }
    }

    /// A picture of the look in `LARP_MENU_SHOT` (a .ppm file), to compare with Darner's.
    #[test]
    #[ignore = "writes a picture; run with LARP_MENU_SHOT"]
    fn look_picture() {
        let Some(path) = std::env::var_os("LARP_MENU_SHOT") else { return };
        let (w, h, px) = paint(&sample(false), 1920, 1080).unwrap();
        let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
        for p in px {
            ppm.extend_from_slice(&p[..3]);
        }
        std::fs::write(path, ppm).unwrap();
    }

    /// The title's own settings page: every tab named has rows, each with its value among its values and a
    /// number that leads back to it; the menu's cursor stays where it was; a row set is the option changed and
    /// written, and a reset puts it back.
    #[test]
    fn the_titles_page_shows_the_rows_and_sets_them() {
        let dir = std::env::temp_dir().join(format!("larp-native-page-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let mut s = crate::settings::test_state();
        s.path = dir.join("settings.ini");
        s.menu.values = Some(Default::default());
        s.menu.look.row = vec![0; tabs(&s).len()];
        (s.menu.look.tab, s.menu.look.row[1]) = (1, 2);
        let before = (s.menu.look.tab, s.menu.look.row.clone());
        let names = native_names(&s);
        assert!(names.len() > 1);
        let o = at(&s, "real_frame_cap");
        let id = native_id(Item::Opt(o)).expect("an option has a row");
        let (mut seen, mut home) = (0, None);
        for (key, name) in &names {
            assert!(!name.is_empty());
            let tab = native_tab(&mut s, key).expect("a tab named has rows");
            for row in tab.sections.iter().flat_map(|section| &section.rows) {
                assert!(row.at < row.values.len(), "{}", row.label);
                assert!(!row.switch || row.values.len() == 2, "{}", row.label);
                assert!(!row.label.trim().is_empty());
                assert!(row.about.iter().all(|line| line.iter().any(|part| !part.1.trim().is_empty())), "{}", row.label);
                assert!(!row.fixed || !row.why.is_empty(), "{}", row.label);
                assert!(!row.why.contains(['\t', '\n']), "{}", row.label);
                assert_eq!(native_item(&s, row.id).and_then(native_id), Some(row.id), "{}", row.label);
                if row.id == id {
                    assert!(!row.fixed && !row.switch);
                    assert_eq!((row.values.len(), row.at), (47, 0));
                    home = Some(*key);
                }
                seen += 1;
            }
        }
        assert!(seen > 10, "{seen} rows");
        assert_eq!((s.menu.look.tab, s.menu.look.row.clone()), before, "the cursor is where it was");
        let home = home.expect("the real frame cap is on a tab");
        let shown = |s: &mut State| {
            let tab = native_tab(s, home).unwrap();
            let row = tab.sections.into_iter().flat_map(|section| section.rows).find(|row| row.id == id).unwrap();
            (row.at, row.values[row.at].clone())
        };
        native_set(&mut s, id, 6);
        assert_eq!(s.opts[o].text(s.opts[o].wanted), "20");
        assert_eq!(shown(&mut s).0, 6);
        assert!(std::fs::read_to_string(&s.path).expect("saved").contains("real_frame_cap"));
        // A value that is none of the row's is no change, and neither is a number that is no row's.
        native_set(&mut s, id, 47);
        native_set(&mut s, 0x7000, 1);
        assert_eq!(shown(&mut s).0, 6);
        native_reset(&mut s, id);
        assert_eq!((s.opts[o].wanted, shown(&mut s).0), (None, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A row that waits on another option stays on the title's page, not changed and saying why, so that a tab
    /// there is made of the same rows whatever is chosen (one of other rows is filled again, and the focus is
    /// back on its first row); this menu leaves the row out as before.
    #[test]
    fn the_titles_page_keeps_a_row_that_waits_on_another() {
        let dir = std::env::temp_dir().join(format!("larp-native-idle-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let mut s = crate::settings::test_state();
        s.path = dir.join("settings.ini");
        s.menu.values = Some(Default::default());
        s.menu.look.row = vec![0; tabs(&s).len()];
        let ids = |s: &mut State| -> Vec<Vec<u32>> {
            let names = native_names(s);
            names.iter().map(|(key, _)| native_tab(s, key).unwrap().sections.iter().flat_map(|part| &part.rows).map(|row| row.id).collect()).collect()
        };
        let row = |s: &mut State, id: u32| {
            let names = native_names(s);
            names.iter().flat_map(|(key, _)| native_tab(s, key).unwrap().sections).flat_map(|part| part.rows).find(|row| row.id == id).unwrap()
        };
        let in_menu = |s: &State, o: usize| tabs(s).iter().any(|tab| rows(tab).contains(&Item::Opt(o)));
        let (blur, scale) = (at(&s, "motion_blur"), at(&s, "motion_blur_scale"));
        let choice = |s: &State, text: &str| s.opts[blur].def.choices.iter().position(|c| c.text == text);
        let (off, on) = (choice(&s, "off"), choice(&s, "on"));
        assert!(off.is_some() && on.is_some());
        let id = native_id(Item::Opt(scale)).expect("an option has a row");
        menu::change(&mut s, blur, on);
        let before = ids(&mut s);
        assert!(in_menu(&s, scale) && !row(&mut s, id).fixed);

        menu::change(&mut s, blur, off);
        assert!(!in_menu(&s, scale), "this menu has no row for it");
        assert_eq!(ids(&mut s), before, "the page's tabs are made of the same rows");
        let idle = row(&mut s, id);
        assert!(idle.fixed && idle.why.contains(menu::setting_label(s.opts[blur].def)), "{}", idle.why);
        assert_eq!(idle.about.first().map(|line| line[0].1.as_str()), Some(idle.why.as_str()));
        let wanted = s.opts[scale].wanted;
        native_set(&mut s, id, 1);
        native_reset(&mut s, id);
        assert_eq!(s.opts[scale].wanted, wanted, "not changed while it waits");
        assert!(!s.menu.look.whole.get() && !in_menu(&s, scale));

        menu::change(&mut s, blur, on);
        assert_eq!(ids(&mut s), before);
        assert!(!row(&mut s, id).fixed);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
