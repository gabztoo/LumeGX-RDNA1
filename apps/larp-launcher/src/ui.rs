//! The window: the header (name, version, status, language), the pages on the left (Game,
//! Display, Quality, Controls, Advanced, Tools), the footer (hide on play, PLAY), as
//! `launcher.ps1` drew them, and the work behind them (the update check, the downloads, the
//! update) on threads of their own so that the window is never held.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

use eframe::egui::{self, Align, Align2, Color32, CornerRadius, FontFamily, FontId, Layout, Rect, RichText, Sense, Stroke, StrokeKind, pos2, vec2};

use crate::paths::{self, Ask, GameExe, Kind, Root};
use crate::settings::Settings;
use crate::drivers;
use crate::system::{self, Hardware, RES_SIZES};
use crate::texts::{Lang, fmt, text};
use crate::update::{self, Progress, Release};
use crate::{deps, lab, play, profiles, rdnative, services, settings_check, support};

mod ui_colors {
    use eframe::egui::Color32;
    pub const BASE: Color32 = Color32::from_rgb(16,14,25);

    pub const PAGE: Color32 = Color32::from_rgb(16,14,25);
    pub const CARD: Color32 = Color32::from_rgb(28,25,41);
    pub const CARD_LINE: Color32 = Color32::from_rgb(49,42,62);
    pub const FIELD: Color32 = Color32::from_rgb(43,37,58);
    pub const FIELD_HOVER: Color32 = Color32::from_rgb(66,52,77);
    pub const FIELD_DOWN: Color32 = Color32::from_rgb(56,38,58);
    pub const FIELD_LINE: Color32 = Color32::from_rgb(74,64,91);
    pub const FIELD_OFF: Color32 = Color32::from_rgb(28, 28, 42);
    pub const TEXT: Color32 = Color32::from_rgb(249,247,254);
    pub const SUB: Color32 = Color32::from_rgb(184,178,200);
    pub const DIM: Color32 = Color32::from_rgb(140,134,157);
    pub const WHITE: Color32 = Color32::from_rgb(255, 255, 255);
    pub const LINE: Color32 = Color32::from_rgb(51,41,63);
    pub const ACCENT: Color32 = Color32::from_rgb(252,57,103);
    pub const ACCENT_HOVER: Color32 = Color32::from_rgb(255,99,127);
    pub const ACCENT_DOWN: Color32 = Color32::from_rgb(222,42,92);
    pub const OFF: Color32 = Color32::from_rgb(52, 52, 74);
    pub const FOCUS: Color32 = Color32::from_rgb(255,132,102);
    pub const GOOD: Color32 = Color32::from_rgb(86,224,176);
    pub const WARN: Color32 = Color32::from_rgb(255, 190, 70);
    pub const BAD: Color32 = Color32::from_rgb(255, 92, 122);
    pub const BANNER_TEXT: Color32 = Color32::from_rgb(208, 206, 228);
}
use ui_colors as c;

/// Point sizes of `launcher.ps1` as pixels at 96 DPI (egui scales by the screen's own).
fn pt(points: f32) -> f32 {
    points * 96.0 / 72.0
}
fn body() -> FontId {
    FontId::new(14.0, FontFamily::Proportional)
}
fn desc() -> FontId {
    FontId::new(12.7, FontFamily::Proportional)
}
fn small() -> FontId {
    FontId::new(pt(8.25), FontFamily::Proportional)
}
fn strong() -> FontId {
    FontId::new(pt(9.0), FontFamily::Name("semibold".into()))
}
fn cond(points: f32) -> FontId {
    FontId::new(pt(points), FontFamily::Name("cond".into()))
}
fn head_font(points: f32) -> FontId {
    FontId::new(pt(points), FontFamily::Name("head".into()))
}
fn icon(points: f32) -> FontId {
    FontId::new(pt(points), FontFamily::Name("icons".into()))
}



/// The system fonts the launcher draws with (Segoe UI, its bold and black, Segoe's icons), egui's own
/// where one is missing.
pub fn fonts(ctx: &egui::Context) {
    ctx.set_fonts(faces(&std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())).join("Fonts")));
}

/// [`fonts`] with those `dir` has. egui stops the program over a face that names a font it was not given, so none does:
/// Wine and some cut-down systems have not one of them.
fn faces(dir: &std::path::Path) -> egui::FontDefinitions {
    let mut defs = egui::FontDefinitions::default();
    let mut load = |name: &str, files: &[&str]| -> bool {
        for f in files {
            if let Ok(bytes) = std::fs::read(dir.join(f)) {
                defs.font_data.insert(name.to_owned(), Arc::new(egui::FontData::from_owned(bytes)));
                return true;
            }
        }
        false
    };
    let ui = load("segoe", &["segoeui.ttf"]);
    let semi = load("segoe-semibold", &["seguisb.ttf"]);
    let bold = load("segoe-bold", &["segoeuib.ttf"]);
    let black = load("segoe-black", &["seguibl.ttf"]);
    let impact=load("impact",&["impact.ttf","seguibl.ttf"]);
    let italic=load("italic",&["seguibli.ttf","segoeuiz.ttf"]);
    let icons = load("icons", &["SegoeIcons.ttf", "segmdl2.ttf"]);
    let fallback: Vec<String> = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let there: std::collections::BTreeSet<String> = defs.font_data.keys().cloned().collect();
    let with = |first: &[&str]| -> Vec<String> {
        first.iter().filter(|s| there.contains(**s)).map(|s| (*s).to_owned()).chain(fallback.iter().cloned()).collect()
    };
    if ui {
        defs.families.insert(FontFamily::Proportional, with(&["segoe"]));
    }
    let semibold = if semi { with(&["segoe-semibold", "segoe"]) } else { with(&["segoe"]) };
    defs.families.insert(FontFamily::Name("semibold".into()), semibold.clone());
    let heavy = if black { with(&["segoe-black", "segoe"]) } else if bold { with(&["segoe-bold", "segoe"]) } else { semibold.clone() };
    defs.families.insert(FontFamily::Name("cond".into()), heavy);
    defs.families.insert(FontFamily::Name("head".into()), if bold { with(&["segoe-bold", "segoe"]) } else { semibold });
    defs.families.insert(FontFamily::Name("icons".into()), if icons { with(&["icons"]) } else { fallback.clone() });
    defs.families.insert(FontFamily::Name("poster".into()), if impact{with(&["impact"])}else{with(&["segoe-bold"])});
    defs.families.insert(FontFamily::Name("italic".into()), if italic{with(&["italic"])}else{with(&["segoe-bold"])});
    defs
}

/// Windows' Chinese font, behind every face the window uses: Microsoft YaHei for the simplified
/// characters, JhengHei for the traditional, whichever is there. False when none is.
pub fn chinese_font(ctx: &egui::Context, traditional: bool) -> bool {
    use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
    let dir = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())).join("Fonts");
    let files: &[&str] = if traditional { &["msjh.ttc", "msjh.ttf", "msyh.ttc", "mingliu.ttc"] } else { &["msyh.ttc", "msyh.ttf", "msjh.ttc", "simsun.ttc"] };
    let Some(bytes) = files.iter().find_map(|f| std::fs::read(dir.join(f)).ok()) else { return false };
    let families = [FontFamily::Proportional, FontFamily::Name("semibold".into()), FontFamily::Name("cond".into()), FontFamily::Name("head".into()), FontFamily::Name("poster".into()), FontFamily::Name("italic".into())]
        .into_iter()
        .map(|family| InsertFontFamily { family, priority: FontPriority::Lowest })
        .collect();
    ctx.add_font(FontInsert::new("chinese", egui::FontData::from_owned(bytes), families));
    true
}

/// The dark style: the window's colours on egui's widgets (text fields, lists, scroll bars).
pub fn style(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        let v = &mut s.visuals;
        *v=egui::Visuals::dark();
        v.dark_mode=true;
        v.widgets.open.fg_stroke=Stroke::new(1.0,c::WHITE);

        v.panel_fill = c::PAGE;
        v.window_fill = c::CARD;
        v.extreme_bg_color = c::FIELD;
        v.override_text_color = Some(c::TEXT);
        v.selection.bg_fill = c::ACCENT;
        v.selection.stroke = Stroke::new(1.0, c::WHITE);
        v.widgets.inactive.weak_bg_fill = c::FIELD;
        v.widgets.inactive.bg_fill = c::FIELD;
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, c::FIELD_LINE);
        v.widgets.inactive.corner_radius = CornerRadius::same(10);
        v.widgets.hovered.weak_bg_fill = c::FIELD_HOVER;
        v.widgets.hovered.bg_fill = c::FIELD_HOVER;
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, c::FIELD_LINE);
        v.widgets.hovered.corner_radius = CornerRadius::same(10);
        v.widgets.active.weak_bg_fill = c::FIELD_DOWN;
        v.widgets.active.bg_fill = c::FIELD_DOWN;
        v.widgets.active.bg_stroke = Stroke::new(1.0, c::FOCUS);
        v.widgets.active.corner_radius = CornerRadius::same(10);
        v.widgets.open.weak_bg_fill = c::FIELD;
        v.widgets.open.bg_stroke = Stroke::new(1.0, c::FOCUS);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, c::CARD_LINE);
        s.spacing.item_spacing = vec2(8.0, 5.0);
        s.spacing.button_padding = vec2(12.0, 6.0);
        s.spacing.interact_size = vec2(40.0, 32.0);
        s.text_styles.insert(egui::TextStyle::Body, body());
        s.text_styles.insert(egui::TextStyle::Button, body());
        s.text_styles.insert(egui::TextStyle::Small, small());
    });
}

/// The window's title bar dark, its caption the header's colour (Windows 10 20H1 and later).
fn dark_title_bar() {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, IsWindowVisible};
    unsafe extern "system" fn each(hwnd: HWND, _: LPARAM) -> windows_sys::core::BOOL {
        // SAFETY: a window of this thread; attributes of four bytes.
        unsafe {
            if IsWindowVisible(hwnd) != 0 {
                let on: u32 = 1;
                if DwmSetWindowAttribute(hwnd, 20, (&raw const on).cast(), 4) != 0 {
                    DwmSetWindowAttribute(hwnd, 19, (&raw const on).cast(), 4);
                }
                let caption: u32 = 0x000E_0E0E;
                DwmSetWindowAttribute(hwnd, 35, (&raw const caption).cast(), 4);
            }
        }
        1
    }
    // SAFETY: the windows of this thread, each given to `each`.
    unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(each), 0) };
}

/// Whether Windows animates this window as it is minimized and brought back.
fn animated(on: bool) {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::EnumThreadWindows;
    unsafe extern "system" fn each(hwnd: HWND, off: LPARAM) -> windows_sys::core::BOOL {
        let off = off as u32;
        // SAFETY: a window of this thread; an attribute of four bytes.
        unsafe { DwmSetWindowAttribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED as u32, (&raw const off).cast(), 4) };
        1
    }
    // SAFETY: the windows of this thread, each given to `each`.
    unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(each), isize::from(!on)) };
}

/// The launcher's argument as an update opens it again.
pub const UPDATED: &str = "--updated";

enum Check {
    Idle,
    Checking(Receiver<Lookup>),
    Latest,
    New(Release),
    Failed(String),
    Dev,
}

enum Work {
    Deps(Vec<deps::Set>),
    Update(Release),
    /// The shader cache deleted (half a minute or more for a full one).
    ClearCache,
    /// Of it, the translations of older versions alone.
    ClearOld,
}

struct Task {
    work: Work,
    progress: Progress,
    done: Receiver<Result<Vec<String>, String>>,
}

/// What an answer leads to.
enum Then {
    LabProgress(Box<lab::progress::Plan>),
    ShowCenter(Vec<Release>),
    Profile16,
    Nothing,
    /// The DLLs of a new folder.
    Deps(Vec<deps::Set>),
    /// The saves of a folder beside, copied in (`Some`) or declined.
    Saves(Option<PathBuf>),
    /// The logs sent this once, while the log on the disk is still this session's (`support::session`, as the
    /// question was asked); or now and after every session.
    SendOnce(String),
    SendAlways,
    /// The suggestion's changes, applied.
    Reco(Vec<(&'static str, String)>),
    /// A page opened in the browser.
    Page(&'static str),
    /// Never told of this version of the graphics driver again.
    DriverNever(String),
    /// PLAY again from its check number `n` (see [`App::play`]).
    Play(u8),
    /// The start with files of two releases in the folder all the same.
    MixedAnyway,
    /// This folder's game left running (`pids`), ended; then PLAY goes on.
    EndGame(Vec<u32>),
    /// NVIDIA's shader heap: set (true) or declined; then PLAY goes on.
    NvHeap(bool),
    Update(Release),
    ClearCache,
    /// Only the shaders of older versions; and the question whether to delete all of them.
    ClearOld,
    AskClear,
    Reset,
    /// The separate queue for frame generation on, its warning read.
    FgQueue,
    /// The settings files cleaned (or reset), and the unknown variables out of the launcher's list.
    CheckFix(bool, Vec<String>),
    /// The findings left as they are: their hash is remembered.
    /// The start with the archives found bad all the same ([`crate::gamefiles::mark`]).
    FilesAnyway(String),
    CheckLeave(String),
    /// The new launcher opened, this one closed (after an update).
    Relaunch,
    /// The game put in the player's Steam library, taken out of it, or Steam opened for it.
    Steam(SteamWork),
    /// The window closed though DLLs are being installed.
    CloseAnyway,
    /// The experimental driver extension's caution accepted: it is checked, and on if it can be used.
    ExtensionOn,
    ExtensionRemove,
}

/// What a tick in a dialog does, beside its answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ticked {
    /// No crash is asked about again.
    NeverAsk,
    /// The experimental driver extension is off from the next start.
    ExtensionOff,
}

/// The damaged files a crash message names, a line each: five at most, then how many more (`more`).
fn named_files(files: &[String], more: &str) -> String {
    const NAMED: usize = 5;
    let mut said = files.iter().take(NAMED).cloned().collect::<Vec<_>>().join("\n");
    if files.len() > NAMED {
        said.push('\n');
        said.push_str(&fmt(more, &[&(files.len() - NAMED).to_string()]));
    }
    said
}

/// Whether a log of `when` that says the card was full is told of with the upscaler at `now`, after
/// `told` (`time|choice`): not the same log again, nor the same choice.
fn tells_full(told: &str, when: i64, now: &str) -> bool {
    told.split_once('|').is_none_or(|(t, choice)| choice != now && t.parse::<i64>().unwrap_or(0) < when)
}

/// A question or a note, shown in the launcher's own window. Not Windows' message box:
/// called inside a frame, its box never showed (it waits for an idle queue the window's paint
/// never leaves) while it held the window, so that nothing took a click.
struct Dialog {
    text: String,
    kind: Kind,
    ask: Ask,
    yes: Then,
    no: Then,
    /// A third answer, between the two: the labels (yes, middle, no) and what the middle leads to.
    three: Option<([String; 3], Then)>,
    /// Boxes to tick above the buttons: they count with an answer, not with Escape.
    ticks: Vec<(String, Ticked, bool)>,
}

/// [`support::send`].
type SendLogs = fn(&paths::Layer, &str, &str, support::Reason, &support::About, &std::sync::atomic::AtomicBool) -> anyhow::Result<()>;

type SharedSettingsResult = Option<(PathBuf, Result<String, Option<String>>)>;
pub struct App {
    highlights: Highlights,
    hub: Hub,
    news: News,
    trophies: Trophies,
    /// Started by Steam's shortcut, and something was in the way of the game: PLAY is pressed
    /// once the window is there, so that it says what.
    pub play_first: bool,
    gallery: Option<egui::TextureHandle>,
    console_icons: Option<egui::TextureHandle>,
    /// Home's coast art, alive (palms, clouds, water, birds): made at Home's first paint.
    /// None with `hero_tried` set: its art did not load, and the still picture is shown.
    hero: Option<lumegx_hero::HeroScene>,
    hero_tried: bool,
    /// The opening: when it began (set at the first frame), and whether it is over.
    intro: Option<f64>,
    /// A Chinese font of Windows' has been added to the window's fonts (only when asked for:
    /// it is some 20 MB).
    cjk: bool,
    intro_done: bool,
    /// The window's scale from `LumeVista.zoom` has been put back (at the first frame).
    zoom_ready: bool,
    /// The intro's sound and the menu songs, started with the intro.
    audio: Option<crate::launcher_audio::LauncherAudio>,
    /// A change of scale under way: from and to scale, from and to window size (none when
    /// the window keeps its size), and when it began.
    zoom_anim: Option<(f32, f32, Option<(egui::Vec2, egui::Vec2)>, f64)>,
    /// The window's size at 100 %, kept while at 125 % so that going back ends where it began.
    zoom_base: Option<egui::Vec2>,
    /// The first open's suggestion, offered in a strip above the footer: the PC, the changes
    /// as one line, and the changes themselves.
    reco_offer: Option<(String, String, Vec<(&'static str, String)>)>,
    root: Root,
    lang: Lang,
    /// Picker choices by key, made once per language/host state instead of
    /// every frame (they probe the filesystem for which upscalers are
    /// there): key, language, RTX, Intel-or-not once known, when made
    /// (refreshed after a few seconds so a runtime installed while the
    /// launcher is open appears), and the choices. Interior mutability:
    /// labels are read while drawing (`&self`).
    choices_cache: std::cell::RefCell<Vec<(String, Lang, bool, Option<bool>, std::time::Instant, std::rc::Rc<(Vec<String>, Vec<String>)>)>>,
    s: Settings,
    saved: Settings,
    /// `launcher.ini` as this window last read or wrote it: what differs there now is another
    /// window's.
    on_disk: Settings,
    /// The last try to save the choices failed, and the player was told.
    unsaved: bool,
    /// What the player agreed to for the start under way; asked anew at the next PLAY.
    go: play::Go,
    focused: bool,
    has_nvidia: bool,
    /// One of them has DLSS (an RTX); elsewhere HelixSR's is offered.
    has_rtx: bool,
    hw: Option<Hardware>,
    hw_rx: Option<Receiver<Hardware>>,
    /// The graphics driver is to be looked at once the player has nothing else before them.
    driver_waits: bool,
    page: usize,
    frames: u32,
    check: Check,
    task: Option<Task>,
    /// What the shader cache holds, about (Status): found by a look at some of its folders on a thread
    /// of its own. All of them take a minute to add up, and the window stood still for it once.
    cache: Option<services::CacheLook>,
    cache_rx: Option<Receiver<Option<services::CacheLook>>>,
    /// Ends the look, or the removal of old shaders, when the window closes or the player says so.
    cache_stop: Arc<std::sync::atomic::AtomicBool>,
    /// What Status tells of ReBAR (none under Wine), and the variables and card that was judged by;
    /// looked at again when the window comes back to the front.
    rebar: Option<(Option<system::Rebar>, String)>,
    /// DLLs in place that are not the build the launcher fetches (Status), and their check while
    /// it runs on a thread of its own.
    swaps: Vec<(deps::Set, deps::Swap)>,
    swaps_rx: Option<Receiver<Vec<(deps::Set, deps::Swap)>>>,
    reco_pending_first: bool,
    /// PLAY goes on though the folder holds files of two releases: the player said so.
    mixed_ok: bool,
    /// The questions and notes waiting, the first one shown.
    dialogs: VecDeque<Dialog>,
    /// The folder picker's answer, while it is open (on a thread of its own).
    folder_rx: Option<Receiver<Option<PathBuf>>>,
    /// F10's settings exported (`true`) or imported from here, while its file dialog and
    /// `larp.exe` run (on a thread of their own): the file and how it went, none if cancelled.
    share_rx: Option<(bool, Receiver<SharedSettingsResult>)>,
    /// The check of the title's settings files, on a thread of its own: whether the player asked
    /// for it (it then says when all is in order), and what it found (none: stay silent).
    check_rx: Option<(bool, Receiver<Option<settings_check::Report>>)>,
    /// The clean-up or reset of those files, on a thread of its own, with the variables to take
    /// out of the launcher's list once it worked.
    check_fix_rx: Option<(Vec<String>, Receiver<Result<(), String>>)>,
    /// The check ran once at this launcher start.
    check_started: bool,
    /// Whether the game ran at the last look ([`App::poll`]), and when that was: when it ends
    /// while the launcher is open, what its F10 menu changed is taken back.
    game_was_running: bool,
    game_checked: Option<std::time::Instant>,
    /// A logs upload on its thread: the `play.log` time sent, or whether the log had become another session's.
    logs_rx: Option<Receiver<Result<i64, bool>>>,
    /// The session it sends (`support::session`), and what sends it: nothing leaves the PC from a test.
    logs_session: String,
    logs_send: SendLogs,
    /// Set to end that upload at once: PLAY sets it, so that nothing is sent while the game runs.
    logs_stop: Arc<std::sync::atomic::AtomicBool>,
    /// The card that asks the player about automated logs, while it is shown: at each open of a
    /// build that can send them, until it is answered. Nothing is sent before a yes.
    notice: bool,
    /// The game the launcher started, while it runs: a thread waits on its process and says
    /// when it ends (see [`App::watch_game`]). Meanwhile nothing else is looked at.
    /// Its exit code, if it has one.
    game_rx: Option<Receiver<Option<i32>>>,
    /// When that game was started, and whether the window hides once it stays up ([`STAYS_UP`]).
    game_started: Option<std::time::Instant>,
    /// Another game runs in the place of the one started here (a restart): its end is looked for.
    game_took_over: bool,
    hide_when_up: bool,
    /// The launcher minimized the window for the game: it comes back when the game is over.
    hidden: bool,
    /// The window closes whatever is under way: the player said so.
    leaving: bool,
    /// The logs' zip (none: no logs), while it is made.
    zip_rx: Option<Receiver<Option<PathBuf>>>,
    /// NVIDIA's shader heap being set: its size after, in MiB.
    nv_rx: Option<Receiver<Option<u32>>>,
    /// The experimental driver extension being checked on a thread of its own, and what for.
    extension_rx: Option<(rdnative::Ask, Receiver<Result<rdnative::Checked, rdnative::Stop>>)>,
    /// Its latest release being looked up; true: quietly, for the page's hint.
    extension_look: Option<(bool, Receiver<Result<String, String>>)>,
    /// The download under way is its first here: then the player is asked whether to turn it on.
    extension_new: bool,
    /// Another folder's saves being copied: robocopy's code, and that folder.
    saves_rx: Option<(PathBuf, Receiver<i32>)>,
    /// LumeGX on the player's Discord profile while this window is open (`App::on_discord`).
    discord: larp_net::discord::Presence,
}

/// How often the launcher looks for a game it did not start itself (one started from
/// elsewhere, or running when the launcher opened). A game it started tells it when it ends.
const GAME_LOOK: std::time::Duration = std::time::Duration::from_secs(15);

/// A game that ends sooner than this did not start, and is said so: with "hide on play" the
/// window waits for it before it hides.
const STAYS_UP: std::time::Duration = std::time::Duration::from_secs(6);

impl App {
    pub fn new(root: Root, lang_arg: Option<String>, page_arg: Option<usize>) -> App {
        let first_open = !root.ini().is_file();
        let loaded = play::load_settings(&root.ini(), root.layer.as_ref());
        // Asked in a build that sends logs, until the player answers.
        let notice = support::URL.is_some() && !support::answered(&loaded);
        // Reflect in-game choices without writing the INI until the user edits or starts.
        let mut s = loaded.clone();
        // An earlier build's "on" that no one answered: the Tools switch shows what is so.
        if !support::answered(&s) {
            s.set("share_logs", "off");
        }
        play::sync_from_game(&mut s, root.layer.as_ref());
        // The one step in it that is made once is kept at once: made again after F10 chose the
        // automatic texture limit, it would undo that.
        let mut saved = s.clone();
        if !first_open {
            saved.set("texture_step", loaded.get("texture_step"));
        }
        let lang = Self::lang_of(&lang_arg.unwrap_or_else(|| Self::saved_lang(&root)));
        let page = if page_arg == Some(8) { 7 } else { page_arg.filter(|&p| p <= 7 || p == TROPHIES).unwrap_or(6) };
        let layer = root.layer.clone();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(system::hardware(layer.as_ref()));
        });
        let check = if !root.packaged { Check::Dev } else { Check::Idle };
        App {
            highlights: Highlights::load(&root.dir, first_open),
            hub: Hub::new(&root),
            news: News::default(),
            trophies: Trophies::default(),
            play_first: false,
            driver_waits: true,
            gallery: None,
            console_icons: None,
            hero: None,
            hero_tried: false,
            intro: None,
            cjk: false,
            intro_done: false,
            zoom_ready: false,
            audio: None,
            zoom_anim: None,
            zoom_base: None,
            reco_offer: None,
            saved,
            on_disk: loaded,
            unsaved: false,
            go: play::Go::default(),
            focused: true,
            game_was_running: false,
            game_checked: None,
            logs_rx: None,
            logs_session: String::new(),
            logs_send: if cfg!(test) { |_, _, _, _, _, _| anyhow::bail!("not from a test") } else { support::send },
            logs_stop: Arc::default(),
            notice,
            game_rx: None,
            game_started: None,
            game_took_over: false,
            hide_when_up: false,
            hidden: false,
            leaving: false,
            zip_rx: None,
            nv_rx: None,
            extension_rx: None,
            extension_look: None,
            extension_new: false,
            saves_rx: None,
            discord: Default::default(),
            s,
            lang,
            choices_cache: std::cell::RefCell::new(Vec::new()),
            has_nvidia: system::has_nvidia(),
            has_rtx: system::has_rtx(),
            hw: None,
            hw_rx: Some(rx),
            page,
            frames: 0,
            check,
            task: None,
            cache: None,
            cache_rx: None,
            cache_stop: Arc::default(),
            rebar: None,
            swaps: Vec::new(),
            swaps_rx: Self::check_swaps(&root),
            reco_pending_first: first_open,
            mixed_ok: false,
            dialogs: VecDeque::new(),
            folder_rx: None,
            share_rx: None,
            check_rx: None,
            check_fix_rx: None,
            check_started: false,
            root,
        }
    }

    /// Hashes the fetched DLLs in place on a thread of its own (a few hundred MB at most).
    fn check_swaps(root: &Root) -> Option<Receiver<Vec<(deps::Set, deps::Swap)>>> {
        let bin = root.layer.as_ref()?.bin.clone();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(deps::all_swapped(&bin));
        });
        Some(rx)
    }

    /// The language chosen in the window (its code), empty where none was.
    pub fn saved_lang(root: &Root) -> String {
        std::fs::read_to_string(root.dir.join("LumeVista.lang")).unwrap_or_default().trim().to_owned()
    }

    pub fn lang_of(code: &str) -> Lang {
        Lang::from_code(code).unwrap_or_else(|| {
            use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
            // SAFETY: a plain query.
            let id = unsafe { GetUserDefaultUILanguage() };
            match id & 0x3ff {
                0x16 => Lang::Pt,
                0x0a => Lang::Es,
                0x0c => Lang::Fr,
                0x15 => Lang::Pl,
                0x19 => Lang::Ru,
                0x07 => Lang::De,
                0x1f => Lang::Tr,
                // Chinese: Taiwan, Hong Kong and Macao write the traditional characters.
                0x04 => if matches!(id, 0x0404 | 0x0c04 | 0x1404) { Lang::ZhTw } else { Lang::ZhCn },
                _ => Lang::En,
            }
        })
    }

    fn t(&self, key: &str) -> &'static str {
        text(self.lang, key)
    }

    /// A note (OK) shown after the ones before it.
    fn say(&mut self, text: impl Into<String>, kind: Kind) {
        self.say_then(text, kind, Then::Nothing);
    }

    fn say_then(&mut self, text: impl Into<String>, kind: Kind, then: Then) {
        self.dialogs.push_back(Dialog { text: text.into(), kind, ask: Ask::Ok, yes: then, no: Then::Nothing, three: None, ticks: Vec::new() });
    }

    /// A question: `yes` follows a Yes, nothing a No.
    fn ask(&mut self, text: impl Into<String>, kind: Kind, yes: Then) {
        self.ask_or(text, kind, yes, Then::Nothing);
    }

    fn ask_or(&mut self, text: impl Into<String>, kind: Kind, yes: Then, no: Then) {
        self.dialogs.push_back(Dialog { text: text.into(), kind, ask: Ask::YesNo, yes, no, three: None, ticks: Vec::new() });
    }

    /// Three answers: the first (Enter) and the second are actions, the last leaves things as
    /// they are (Escape).
    fn ask_three(&mut self, text: impl Into<String>, kind: Kind, labels: [String; 3], yes: Then, mid: Then, no: Then) {
        self.dialogs.push_back(Dialog { text: text.into(), kind, ask: Ask::YesNo, yes, no, three: Some((labels, mid)), ticks: Vec::new() });
    }

    /// The first dialog waiting, over the window (which takes nothing else meanwhile); what
    /// its answer leads to once answered. Enter is Yes (OK), Escape No, as Windows' box had.
    fn show_dialog(&mut self, ctx: &egui::Context) -> Option<Then> {
        let d = self.dialogs.front()?;
        let notice = matches!(d.yes, Then::ShowCenter(_));
        let (yes_label, no_label) = if notice {
            (self.tr("Ver cambios", "Ver mudanças", "View changes"),
             Some(self.tr("Más tarde", "Mais tarde", "Later")))
        } else {
            match d.ask {
                Ask::Ok => (self.t("b_ok"), None),
                Ask::YesNo => (self.t("b_yes"), Some(self.t("b_no"))),
            }
        };
        let mut selected = None;
        let mut skip = false;
        let mut ticks: Vec<bool> = d.ticks.iter().map(|t| t.2).collect();
        // Nothing leaves the PC by a hasty answer: none of its buttons stands out.
        let sends = matches!(d.yes, Then::SendOnce(_));
        let (mark, color) = match d.kind {
            Kind::Info => ("i", c::SUB),
            Kind::Question => ("?", c::SUB),
            Kind::Warning => ("!", Color32::from_rgb(232, 170, 60)),
            Kind::Error => ("!", c::ACCENT),
        };
        let mut answer: Option<u8> = None;
        let three = d.three.as_ref().map(|(l, _)| l.clone());
        let frame = egui::Frame::new().fill(c::CARD).stroke(Stroke::new(1.0, c::CARD_LINE)).corner_radius(CornerRadius::same(8)).inner_margin(egui::Margin::same(20));
        let shown = egui::Modal::new(egui::Id::unique("dialog")).frame(frame).backdrop_color(Color32::from_black_alpha(150)).show(ctx, |ui| {
            let w = (ctx.content_rect().width() - 120.0).clamp(280.0, 560.0);
            ui.set_width(w);
            if notice {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("\u{e895}").font(icon(19.)).color(c::ACCENT));
                    ui.add_space(4.);
                    ui.label(RichText::new(&d.text).font(head_font(15.)).color(c::WHITE));
                });
            } else {
                ui.horizontal_top(|ui| {
                    ui.label(RichText::new(mark).font(head_font(22.0)).color(color));
                    ui.add_space(10.0);
                    ui.add(egui::Label::new(RichText::new(&d.text).font(body()).color(c::TEXT)).wrap());
                });
            }
            ui.add_space(16.0);
            if let Then::ShowCenter(releases) = &d.yes {
                selected = self.update_choices(ui, releases);
                ui.label(RichText::new(self.tr(
                    "La versión anterior queda en Vista-backups. El lanzador se vuelve a abrir solo.",
                    "A versão anterior fica em Vista-backups. O launcher abre de novo sozinho.",
                    "The previous version stays in Vista-backups. The launcher opens again by itself.",
                )).font(desc()).color(c::SUB));
                ui.add_space(12.);
            }
            for ((label, ..), on) in d.ticks.iter().zip(&mut ticks) {
                ui.checkbox(on, RichText::new(label).font(body()).color(c::TEXT));
                ui.add_space(6.);
            }
            // As tall as the buttons (a layout of its own would take the height left).
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), |ui| {
                if let Some([yes3, mid3, no3]) = &three {
                    // Equal buttons sharing the box's width, their texts shrunk to them.
                    let each = ((ui.available_width() - 16.0) / 3.0).floor().max(80.0);
                    if button(ui, yes3, !sends, each, 32.0).clicked() {
                        answer = Some(1);
                    }
                    ui.add_space(8.0);
                    if button(ui, mid3, false, each, 32.0).clicked() {
                        answer = Some(2);
                    }
                    ui.add_space(8.0);
                    if button(ui, no3, false, each, 32.0).clicked() {
                        answer = Some(0);
                    }
                    return;
                }
                if let Some(no) = no_label
                    && button(ui, no, false, 96.0, 32.0).clicked()
                {
                    answer = Some(0);
                }
                ui.add_space(8.0);
                if button(ui, yes_label, !notice, 96.0, 32.0).clicked() {
                    answer = Some(1);
                }
                if notice {
                    ui.add_space(8.0);
                    skip = ui.link(RichText::new(self.tr("Omitir esta versión", "Pular esta versão", "Skip this version")).font(desc()).color(c::SUB)).clicked();
                }
            });
        });
        if skip {
            if let Some(Dialog { yes: Then::ShowCenter(releases), .. }) = self.dialogs.pop_front() {
                self.skip_versions(&releases);
            }
            return None;
        }
        if let Some(release) = selected {
            self.dialogs.pop_front();
            return Some(Then::Update(release));
        }
        let mut escaped = false;
        if answer.is_none() {
            // What cannot be taken back is answered by its button only.
            let by_button = matches!(d.yes, Then::Update(_) | Then::LabProgress(_) | Then::EndGame(_) | Then::Reset | Then::FgQueue | Then::ClearCache | Then::ClearOld | Then::CloseAnyway | Then::ExtensionOn | Then::ExtensionRemove | Then::SendOnce(_))
                // (It comes up some time after the window: that Enter was meant for PLAY.)
                || matches!(d.three, Some((_, Then::DriverNever(_))));
            let enter = ctx.input_mut(take_enter) && !by_button;
            if enter {
                answer = Some(1);
            } else if shown.should_close() && !shown.backdrop_response.clicked() {
                // Escape (a click beside the box does not answer it).
                answer = Some(u8::from(d.ask == Ask::Ok));
                escaped = true;
            }
        }
        for (tick, on) in self.dialogs.front_mut()?.ticks.iter_mut().zip(ticks) {
            tick.2 = on;
        }
        let answer = answer?;
        let d = self.dialogs.pop_front()?;
        for (_, what, _) in d.ticks.iter().filter(|t| t.2 && !escaped) {
            self.ticked(*what);
        }
        Some(match (answer, d.three) {
            (2, Some((_, mid))) => mid,
            (1, _) => d.yes,
            _ => d.no,
        })
    }

    fn ticked(&mut self, what: Ticked) {
        match what {
            Ticked::NeverAsk => self.s.set("crash_ask", "off"),
            Ticked::ExtensionOff => self.s.set("rdnative", "off"),
        }
    }

    /// What an answer leads to.
    fn run(&mut self, then: Then, ctx: &egui::Context) {
        match then {
            Then::LabProgress(plan) => self.apply_progress(&plan),
            Then::ShowCenter(_) => {self.page=5;self.hub.jump=true;}
            Then::Nothing => {}
            Then::Steam(work) => self.start_steam(work),
            Then::CloseAnyway => {
                // It moves files by now: it ends in a moment, and opens the launcher again.
                if self.updating() && !crate::recovery::cancel() {
                    return;
                }
                self.leaving = true;
                deps::stop();
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Then::Deps(sets) => self.start_task(Work::Deps(sets)),
            Then::ExtensionOn => {
                self.s.set("rdnative_agreed", "on");
                self.turn_extension_on();
            }
            Then::ExtensionRemove => self.remove_extension(),
            Then::Saves(None) => self.s.set("saves_import", "declined"),
            Then::Saves(Some(folder)) => self.import_saves(&folder),
            Then::SendOnce(session) => {
                if self.root.layer.as_ref().and_then(support::session).as_ref() == Some(&session) {
                    self.s.set("logs_once", session);
                    self.send_logs();
                } else {
                    self.say(self.t("m_send_gone"), Kind::Info);
                }
            }
            Then::SendAlways => {
                self.answer_logs(true);
                self.send_logs();
            }
            Then::Reco(changes) => {
                let before = self.s.get("title_options").to_owned();
                for (k, v) in changes {
                    self.s.set(k, v);
                }
                let now = profiles::decode(self.s.get("title_options"));
                let gone: Vec<String> = profiles::decode(&before).into_iter().map(|(k, _)| k).filter(|k| !now.iter().any(|(n, _)| n == k)).collect();
                self.write_title_options(&gone);
            }
            Then::Page(url) => paths::open(url),
            Then::DriverNever(version) => self.s.set("driver_told", format!("{version}|never")),
            Then::Play(n) => self.play(ctx, n),
            Then::EndGame(pids) => {
                let left = paths::end_processes(&pids);
                if let Some(logs) = self.root.layer.as_ref().map(|l| l.home.join("logs")) {
                    pids.iter().filter(|p| !left.contains(p)).for_each(|&p| larp_core::runlog::ended_by_launcher(&logs, p));
                }
                if left.is_empty() {
                    self.play(ctx, 4);
                } else {
                    self.say(self.t("m_running_stuck").to_owned(), Kind::Error);
                }
            }
            Then::NvHeap(true) => {
                let Some(layer) = self.root.layer.clone() else { return };
                let (tx, rx) = channel();
                std::thread::spawn(move || {
                    let _ = tx.send(services::set_nv_heap(&layer));
                });
                self.nv_rx = Some(rx);
            }
            Then::NvHeap(false) => {
                self.s.set("nv_heap", "declined");
                self.play(ctx, 5);
            }
            Then::Update(rel) => self.begin_update(rel, false),
            Then::ClearCache => self.start_task(Work::ClearCache),
            Then::ClearOld => self.start_task(Work::ClearOld),
            Then::AskClear => self.ask(self.t("m_clear"), Kind::Question, Then::ClearCache),
            Then::Profile16 => self.s.apply_16gb(play::dlss_runs(self.root.layer.as_ref())),
            Then::MixedAnyway => {
                self.mixed_ok = true;
                self.play(ctx, 0);
            }
            Then::FilesAnyway(mark) => {
                self.s.set("files_seen", mark);
                self.s.set("files_stop", services::stopped_for_a_file(self.root.layer.as_ref()).to_string());
                self.play(ctx, 1);
            }
            Then::CheckLeave(hash) => self.s.set("check_seen", &hash),
            Then::CheckFix(reset, vars) => self.start_check_fix(reset, vars),
            Then::FgQueue => self.s.set("fg_queue", "on"),
            Then::Reset => {
                // (Started since the question.)
                if paths::game_running() {
                    self.say(self.t("m_close_game"), Kind::Warning);
                    return;
                }
                match play::reset(&mut self.s, self.root.layer.as_ref()) {
                    Ok(0) => {}
                    Ok(_) => self.say(self.t("chk_done"), Kind::Info),
                    Err(e) => self.say(fmt(self.t("m_share_failed"), &[&e]), Kind::Warning),
                }
            }
            Then::Relaunch => {
                // The new one reads them.
                let _ = self.keep();
                let mut next = std::process::Command::new(std::env::current_exe().unwrap_or_else(|_| self.root.dir.join(paths::LAUNCHER_EXE)));
                next.current_dir(&self.root.dir).arg(UPDATED);
                // Where the update was asked for; one that came by itself opens as ever.
                if !self.hub.by_itself {
                    next.args(["--page", "5"]);
                }
                match next.spawn() {
                    Ok(_) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                    Err(e) => {
                        let text = self.tr(
                            "La actualización está instalada, pero el lanzador no se abrió solo. Ciérralo y ábrelo de nuevo.",
                            "A atualização foi instalada, mas o launcher não abriu sozinho. Feche e abra de novo.",
                            "The update is installed, but the launcher did not open by itself. Close it and open it again.",
                        );
                        self.say(format!("{text}\n\n{e}"), Kind::Warning);
                    }
                }
            }
        }
    }

    fn num(&self, v: &str) -> String {
        if self.lang != Lang::En && !self.lang.chinese() { v.replace('.', ",") } else { v.to_owned() }
    }

    fn game_state(&self) -> GameExe {
        paths::game_exe(self.s.get("game_dir"))
    }

    fn ok(&self) -> bool {
        let layer = self.root.layer.as_ref();
        layer.is_some() && play::has_agility(layer) && self.game_state() == GameExe::Ok
    }

    fn start_check(&mut self) {
        if !self.root.packaged {
            self.check = Check::Dev;
            return;
        }
        self.hub.checked = Some(std::time::Instant::now());
        let beta=self.hub.beta;
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(Lookup::fetch(beta));
        });
        self.check = Check::Checking(rx);
    }

    /// The work of the first frames: the window's title bar, the saves of a folder beside, the
    /// last crash, the update check.
    fn first_frames(&mut self, ctx: &egui::Context) {
        self.frames += 1;
        if self.frames == 2 {
            dark_title_bar();
            update::tidy(&self.root);
            if self.root.packaged && let Some(layer) = self.root.layer.clone() {
                std::thread::spawn(move || deps::tidy(&layer.bin));
            }
        }
        if self.frames != 3 {
            return;
        }
        self.offer_deps();
        self.offer_saves();
        self.offer_extension_loss();
        self.offer_crash();
        self.offer_lighter();
        self.send_logs();
        if self.s.get("update_check") == "on" {
            self.start_check();
        }
        ctx.request_repaint();
    }

    /// No Agility SDK in this folder (a new one): the DLLs from their sources, all at once.
    fn offer_deps(&mut self) {
        let layer = self.root.layer.as_ref();
        if layer.is_none() || play::has_agility(layer) {
            return;
        }
        let mut sets = vec![deps::Set::Agility];
        if !play::has_fsr(layer) {
            sets.push(deps::Set::Fsr);
        }
        if self.has_rtx && !play::has_dlss(layer) {
            sets.push(deps::Set::Dlss);
        }
        self.ask(self.t("m_deps_first"), Kind::Question, Then::Deps(sets));
    }

    fn offer_saves(&mut self) {
        if self.s.get("saves_import") != "ask" {
            return;
        }
        let Some((folder, count, newest)) = services::other_saves(&self.root) else { return };
        let ask = fmt(self.t("m_saves_found"), &[&folder.display().to_string(), &count.to_string(), &paths::local_time(newest)]);
        self.ask_or(ask, Kind::Question, Then::Saves(Some(folder)), Then::Saves(None));
    }

    fn import_saves(&mut self, folder: &std::path::Path) {
        if paths::game_running() {
            self.say(self.t("m_close_game"), Kind::Warning);
            return;
        }
        let Some(layer) = self.root.layer.clone() else { return };
        if self.saves_rx.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let (from, to) = (folder.join("data"), layer.home.join("data"));
        // Not the game's own `temp`: crash dumps, gigabytes at times.
        std::thread::spawn(move || {
            let _ = tx.send(services::robocopy(&from, &to, &["/E", "/XD", "temp"]));
        });
        self.saves_rx = Some((folder.to_path_buf(), rx));
    }

    /// NVIDIA's shader heap set, or not (the player told Windows no): PLAY goes on.
    fn poll_nv(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.nv_rx else { return };
        let mb = match rx.try_recv() {
            Ok(mb) => mb,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(_) => None,
        };
        self.nv_rx = None;
        if mb.is_some_and(|mb| mb >= 1024) {
            self.s.set("nv_heap", "done");
            self.play(ctx, 5);
            return;
        }
        let text = self.tr(
            "La memoria para shaders de NVIDIA no se cambió: Windows no dio permiso o el controlador lo rechazó.\n\n¿Jugar de todos modos?",
            "O espaço de shaders da NVIDIA não foi alterado: o Windows não deu permissão ou o driver recusou.\n\nJogar mesmo assim?",
            "NVIDIA's shader heap was not changed: Windows gave no permission, or the driver refused.\n\nPlay anyway?",
        );
        self.ask(text, Kind::Warning, Then::Play(5));
    }

    /// The end of [`App::import_saves`].
    fn poll_saves(&mut self) {
        let Some((folder, rx)) = &self.saves_rx else { return };
        let code = match rx.try_recv() {
            Ok(code) => code,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(_) => 16,
        };
        let folder = folder.clone();
        self.saves_rx = None;
        if code >= 8 {
            self.say(fmt(self.t("m_saves_failed"), &[&format!("robocopy {code}")]), Kind::Warning);
            return;
        }
        self.s.set("saves_import", "done");
        // The settings that came along are the player's too, and their keys, kept beside `data`.
        if let Some(layer) = &self.root.layer {
            play::import_keys(&folder.join("controls.ini"), layer);
        }
        play::take_from_game(&mut self.s, self.root.layer.as_ref(), false);
        self.say(self.t("m_saves_copied"), Kind::Info);
    }

    /// The player's answer about automated logs, from the card on Home or the Tools switch. A no
    /// also ends an upload under way.
    fn answer_logs(&mut self, yes: bool) {
        self.s.set("share_logs", if yes { "on" } else { "off" });
        self.s.set("logs_notice", support::ANSWERED);
        self.notice = false;
        if !yes {
            self.s.set("logs_once", "");
            self.logs_stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// Once the player has said yes to automated logs, or to this session after a crash: the last session, if not sent yet and the game
    /// is closed, zipped and sent on a thread of its own. Called when the launcher opens (it
    /// was closed while the game ran, or the PC went down) and when it sees the game end.
    fn send_logs(&mut self) {
        let Some(layer) = self.root.layer.clone() else { return };
        let session = support::session(&layer).unwrap_or_default();
        // A yes to one session ends with it: a newer log is not sent by it.
        if !support::once(&self.s).is_empty() && support::once(&self.s) != session {
            self.s.set("logs_once", "");
        }
        if support::URL.is_none() || !support::may_send_session(&self.s, &session) || self.logs_rx.is_some() {
            return;
        }
        // Made at the first upload, kept in launcher.ini (saved with the other settings).
        if !support::valid_id(self.s.get("install_id")) {
            let Some(id) = support::new_install_id() else { return };
            self.s.set("install_id", id);
        }
        let install = self.s.get("install_id").to_owned();
        let sent = self.s.get("logs_sent").parse::<i64>().unwrap_or(0);
        let Some((log_time, reason)) = support::unsent(&layer, sent) else { return };
        if paths::game_running() {
            return;
        }
        // Read now: a PLAY pressed next begins the log anew.
        let ended = support::ended(&layer, sent);
        let extension = rdnative::said_in_log(&layer);
        let hw = self.hw.clone();
        let game = self.root.version.clone();
        // The Status check's answer, or, while it still runs, the same check there.
        let swaps = self.swaps_rx.is_none().then(|| self.swaps.clone());
        let send = self.logs_send;
        self.logs_session = session.clone();
        let (tx, rx) = channel();
        // A flag of its own: one PLAY set stays set for the upload it stopped.
        self.logs_stop = Arc::default();
        let stop = self.logs_stop.clone();
        std::thread::spawn(move || {
            let hw = hw.unwrap_or_else(|| system::hardware(Some(&layer)));
            let (card, system) = system::report_lines(&hw);
            let dlls = deps::report_line(&swaps.unwrap_or_else(|| deps::all_swapped(&layer.bin)));
            let about = support::About { launcher: update::VISTA.to_owned(), game, card, system, extension, dlls, ended };
            let done = send(&layer, &session, &install, reason, &about, &stop)
                .map(|()| log_time)
                .map_err(|e| e.is::<support::Another>());
            let _ = tx.send(done);
        });
        self.logs_rx = Some(rx);
    }

    /// Writes the choices, with what another window of the launcher changed meanwhile.
    /// Where that fails the player is told, once until it works again: the file on the disk is still
    /// the one before, and the choices are only in this window.
    fn keep(&mut self) -> std::io::Result<()> {
        let done = play::keep(&mut self.s, &mut self.on_disk, &self.root.ini());
        self.saved = self.s.clone();
        match &done {
            Ok(()) => self.unsaved = false,
            Err(e) => {
                if !std::mem::replace(&mut self.unsaved, true) {
                    self.say(fmt(self.t("m_not_saved"), &[&e.to_string()]), Kind::Error);
                }
            }
        }
        done
    }

    /// The card was refused, `cards` being those the layer named, before a start (a question) or
    /// after one: where a newer driver is the cure, the one found and the one needed, with its
    /// maker's page a click away; that none is, where the card is `too_old`.
    fn tell_refused(&mut self, cards: &[String], too_old: Option<String>, after: bool) {
        self.driver_waits = false;
        // Without the packaged D3D12 any driver is refused.
        let packaged = play::has_agility(self.root.layer.as_ref());
        let driver = packaged.then(|| system::old_driver(cards)).flatten();
        self.say_refused(driver, too_old.filter(|_| packaged), after);
    }

    fn say_refused(&mut self, driver: Option<system::Driver>, too_old: Option<String>, after: bool) {
        let kind = if after { Kind::Error } else { Kind::Warning };
        match driver {
            Some(d) => {
                let labels = [fmt(self.t("b_card_page"), &[d.maker.name()]), self.t("b_card_anyway").to_owned(), self.t("b_card_close").to_owned()];
                self.ask_three(system::driver_words(&d, self.lang), kind, labels, Then::Page(d.maker.page()), Then::Play(3), Then::Nothing);
            }
            None => {
                let words = too_old.map_or_else(|| self.t("m_card").to_owned(), |card| system::too_old_words(&card, self.lang));
                if after { self.say(words, kind) } else { self.ask(format!("{words}\n\n{}", self.t("m_card_anyway")), kind, Then::Play(3)) }
            }
        }
    }

    /// An old graphics driver, told of before anything fails: once, then not for a week, and never in the way of a
    /// start or over a running game.
    fn offer_driver(&mut self) {
        if !self.driver_waits || self.frames <= 3 || self.play_first || self.game_rx.is_some() || !self.dialogs.is_empty() {
            return;
        }
        let Some(hw) = &self.hw else { return };
        self.driver_waits = false;
        let Some(found) = hw.driver.clone().filter(drivers::Found::tells) else { return };
        // (Without the packaged D3D12 any driver is refused.)
        if paths::game_running() || (found.refused && !play::has_agility(self.root.layer.as_ref())) {
            return;
        }
        let now = crate::community::now() as i64;
        if !drivers::is_due(self.s.get("driver_told"), &found.driver.version, now) {
            return;
        }
        self.s.set("driver_told", format!("{}|{now}", found.driver.version));
        let _ = self.keep();
        self.say_old_driver(&found);
    }

    fn say_old_driver(&mut self, found: &drivers::Found) {
        let (d, lang) = (&found.driver, self.lang);
        let words = if found.refused { system::driver_words(d, lang) } else { system::old_words(found, lang) };
        let labels = [fmt(self.t("b_card_page"), &[d.maker.name()]), self.t("b_driver_never").to_owned(), self.t("b_not_now").to_owned()];
        self.ask_three(words, Kind::Warning, labels, Then::Page(d.maker.page()), Then::DriverNever(d.version.clone()), Then::Nothing);
    }

    fn offer_crash(&mut self) {
        let Some(crash) = services::last_crash(self.root.layer.as_ref()) else { return };
        if self.s.get("crash_seen").parse::<i64>().unwrap_or(0) >= crash.when {
            return;
        }
        // Kept at once: a launcher closed by force or by a crash would ask about it again.
        self.s.set("crash_seen", crash.when.to_string());
        let _ = self.keep();
        // One on a card that cannot run the game is no fault to send: the player is told why.
        if let Some(layer) = &self.root.layer
            && support::play_log_start(layer).is_some_and(|start| crash.when >= start)
            && services::card_refused(layer)
        {
            let (cards, too_old) = (services::cards_refused(layer), services::card_too_old(layer));
            self.tell_refused(&cards, too_old, true);
            return;
        }
        let mut what = crash.what.clone();
        if what.chars().count() > 300 {
            what = what.chars().take(300).collect::<String>() + "...";
        }
        let when = paths::local_time(crash.when);
        let ask = match crash.files.as_slice() {
            [_, _, ..] => fmt(
                self.tr(
                    "El juego se cerró con un error el {0}, y se encontraron dañados varios archivos del juego:\n\n{1}\n\nEs la causa más probable. Copia de nuevo estos archivos desde una copia completa del juego; LumeGX no puede repararlos. Cuando son varios, la causa puede ser una copia defectuosa, la unidad o la memoria (RAM) del PC: si vuelve a ocurrir, conviene copiar el juego entero de nuevo y comprobar la unidad y la memoria.",
                    "O jogo fechou com um erro em {0}, e vários arquivos do jogo foram encontrados danificados:\n\n{1}\n\nEssa é a causa mais provável. Copie esses arquivos de novo de uma cópia completa do jogo; o LumeGX não pode consertá-los. Quando são vários, a origem pode ser uma cópia ruim, o disco ou a memória (RAM) do PC: se acontecer de novo, vale copiar o jogo inteiro outra vez e testar o disco e a memória.",
                    "The game closed with an error on {0}, and several files of the game were found damaged:\n\n{1}\n\nThat is most likely the cause. Copy these files again from a complete copy of the game; LumeGX cannot repair them. With several, a bad copy, the drive or the PC's memory (RAM) can be behind it: if it happens again, it is worth copying the whole game again and testing the drive and the memory.",
                ),
                &[&when, &named_files(&crash.files, self.tr("y {0} más", "e mais {0}", "and {0} more"))],
            ),
            [file] => fmt(
                self.tr(
                    "El juego se cerró con un error el {0}, y se encontró dañado un archivo del juego:\n\n{1}\n\nEs la causa más probable. Copia de nuevo este archivo desde una copia completa del juego; LumeGX no puede repararlo.",
                    "O jogo fechou com um erro em {0}, e um arquivo do jogo foi encontrado danificado:\n\n{1}\n\nEssa é a causa mais provável. Copie esse arquivo de novo de uma cópia completa do jogo; o LumeGX não pode consertá-lo.",
                    "The game closed with an error on {0}, and a file of the game was found damaged:\n\n{1}\n\nThat is most likely the cause. Copy this file again from a complete copy of the game; LumeGX cannot repair it.",
                ),
                &[&when, file],
            ),
            // The sizes may name more than the record does.
            [] if crash.unopened.is_some() => {
                let bad = crate::gamefiles::bad(self.s.get("game_dir"));
                let mut names: Vec<String> = bad.iter().map(|b| b.name.to_owned()).collect();
                match &crash.unopened {
                    Some(services::Unopened::This(file)) => {
                        names.retain(|n| !n.eq_ignore_ascii_case(file));
                        names.insert(0, file.clone());
                    }
                    // (What the sizes found says more than what was opened last.)
                    Some(services::Unopened::Perhaps(file)) if names.is_empty() => names.push(fmt(
                        self.tr("{0} (el último que se abrió: compruébalo primero)", "{0} (o último aberto: verifique este primeiro)", "{0} (opened last: check this one first)"),
                        &[file],
                    )),
                    _ if names.is_empty() => names.push(
                        self.tr(
                            "uno de los archivos .rpf del juego: no se sabe cuál",
                            "um dos arquivos .rpf do jogo: não se sabe qual",
                            "one of the game's .rpf archives: which one is not known",
                        )
                        .to_owned(),
                    ),
                    _ => {}
                }
                fmt(
                    self.tr(
                        "El juego se cerró el {0} porque un archivo suyo falta, está dañado o no se pudo abrir:\n\n{1}\n\nCompara la carpeta del juego con una copia completa, o deja que el programa con el que la obtuviste compruebe los archivos. Cierra los programas que puedan estar usándolos, como una descarga en curso. LumeGX no cambia nada en los archivos del juego.",
                        "O jogo fechou em {0} porque um arquivo dele falta, está danificado ou não pôde ser aberto:\n\n{1}\n\nCompare a pasta do jogo com uma cópia completa, ou deixe o programa com que você a obteve verificar os arquivos. Feche programas que possam estar usando esses arquivos, como um download em andamento. O LumeGX não muda nada nos arquivos do jogo.",
                        "The game closed on {0} because a file of its own is missing, damaged or could not be opened:\n\n{1}\n\nCompare the game's folder with a complete copy, or let the program it came with check the files. Close programs that may be using them, such as a download that is still running. LumeGX changes nothing in the game's files.",
                    ),
                    &[&when, &named_files(&names, self.tr("y {0} más", "e mais {0}", "and {0} more"))],
                )
            }
            [] if crash.memory.is_some() => fmt(
                self.tr(
                    "El juego se cerró con un error el {0}. Poco antes, Windows se quedó sin memoria: en este PC puede repartir {1} GB en total (RAM y archivo de paginación).\n\nEs la causa más probable. Antes de jugar, cierra otros programas, primero los navegadores. Te recomendamos también {2} y reiniciar Windows.",
                    "O jogo fechou com um erro em {0}. Pouco antes, o Windows ficou sem memória: neste PC ele pode dar {1} GB no total (RAM e arquivo de paginação).\n\nEssa é a causa mais provável. Antes de jogar, feche outros programas, primeiro os navegadores.\n\nComo resolver: {2}, depois reinicie o Windows.",
                    "The game closed with an error on {0}. Shortly before, Windows had run out of memory: on this PC it can give {1} GB in all (RAM and page file).\n\nThat is most likely the cause. Before you play, close other programs, browsers first.\n\nFix: {2}, then restart Windows.",
                ),
                &[&when, &system::n0(crash.memory.unwrap_or(0) as f64 / 1024.0, self.lang), &system::page_file_step(self.lang)],
            ),
            [] if crash.ram => fmt(
                self.tr(
                    "El juego se cerró con un error el {0}. Un número en la memoria estaba dañado de la misma manera que en cierres anteriores, que ocurrieron en otros puntos del programa.\n\nEso apunta a la memoria (RAM) de este PC, aunque no lo demuestra. Haz una prueba de memoria: busca \"Diagnóstico de memoria de Windows\" en el menú Inicio, o usa MemTest86, que es más completo. Si la memoria funciona con XMP/EXPO u overclock, prueba primero a desactivarlo en la BIOS.",
                    "O jogo fechou com um erro em {0}. Um número na memória estava danificado da mesma maneira que em falhas anteriores, que ocorreram em outros pontos do programa.\n\nIsso aponta para a memória (RAM) deste PC, embora não seja uma prova. Faça um teste de memória: procure \"Diagnóstico de Memória do Windows\" no menu Iniciar, ou use o MemTest86, que é mais completo. Se a memória funciona com XMP/EXPO ou overclock, tente primeiro desativá-lo na BIOS.",
                    "The game closed with an error on {0}. A number in memory was damaged in the same way as in earlier crashes, which happened at other places in the program.\n\nThat points to this PC's memory (RAM), though it does not prove it. Test the memory: look for \"Windows Memory Diagnostic\" in the Start menu, or use MemTest86, which is more thorough. If the memory runs with XMP/EXPO or an overclock, first try turning that off in the BIOS.",
                ),
                &[&when],
            ),
            [] => match &crash.foreign {
                Some(file) => fmt(
                    self.tr(
                        "El juego se cerró con un error el {0}. Estaba implicado {1}, que no es parte de LumeGX.\n\nEl archivo es de un mod, de otro programa (un overlay, por ejemplo) o de un controlador. No tiene por qué ser la causa, pero si vuelve a ocurrir, prueba sin él.",
                        "O jogo fechou com um erro em {0}. {1} estava envolvido e não faz parte do LumeGX.\n\nO arquivo é de um mod, de outro programa (um overlay, por exemplo) ou de um driver. Não é necessariamente a causa, mas se acontecer de novo, tente sem ele.",
                        "The game closed with an error on {0}. {1} was involved, which is not part of LumeGX.\n\nThe file belongs to a mod, another program (an overlay, for example) or a driver. It need not be the cause, but if this happens again, try without it.",
                    ),
                    &[&when, file],
                ),
                None if services::is_freeze(&what) => fmt(
                    self.tr(
                        "El juego se congeló el {0}: su ventana dejó de responder y Windows lo cerró. El juego no pudo escribir ningún error.",
                        "O jogo travou em {0}: a janela parou de responder e o Windows o fechou. O jogo não conseguiu registrar nenhum erro.",
                        "The game froze on {0}: its window no longer answered, and Windows closed it. The game could write no error of its own.",
                    ),
                    &[&when],
                ),
                None => fmt(self.t("m_crash_found"), &[&when, &what]),
            },
        };
        let next = match crash.next.as_deref() {
            Some("copies") => Some(self.tr(
                "La tarjeta gráfica se perdió mientras se copiaban datos a ella. Desde el próximo inicio, LumeGX los copia de otra manera, sin que tengas que hacer nada. Si el juego vuelve a cerrarse así, prueba a reiniciar Windows; puede ayudar.",
                "A placa de vídeo foi perdida enquanto dados eram copiados para ela. A partir do próximo início, o LumeGX copia de outra maneira, sozinho. Se o jogo fechar assim de novo, tente reiniciar o Windows; pode ajudar.",
                "The graphics card was lost while data was being copied to it. From the next start on LumeGX copies in another way, by itself. If the game closes like this again, try restarting Windows; it may help.",
            ).to_owned()),
            Some("restart") => Some(self.tr(
                "La tarjeta gráfica se perdió otra vez en el mismo punto, también con la otra manera de copiar. Prueba a reiniciar Windows; puede ayudar.",
                "A placa de vídeo foi perdida de novo no mesmo ponto, também com a outra maneira de copiar. Tente reiniciar o Windows; pode ajudar.",
                "The graphics card was lost at the same place again, with the other way of copying too. Try restarting Windows; it may help.",
            ).to_owned()),
            Some(place @ ("windows" | "light")) => {
                let draws = self.tr(
                    "La tarjeta gráfica se perdió más de una vez en el mismo punto. Desde el próximo inicio, LumeGX dibuja ese punto de otra manera, sin que tengas que hacer nada.",
                    "A placa de vídeo foi perdida mais de uma vez no mesmo ponto. A partir do próximo início, o LumeGX desenha esse ponto de outra maneira, sozinho.",
                    "The graphics card was lost at the same place more than once. From the next start on LumeGX draws that place in another way, by itself.",
                );
                // (The light's programs are made again for it.)
                let longer = self.tr(
                    "El próximo inicio tardará más, solo una vez.",
                    "O próximo início demora mais, só uma vez.",
                    "The next start takes longer, once.",
                );
                Some(if place == "light" { format!("{draws} {longer}") } else { draws.to_owned() })
            }
            _ => None,
        };
        let ask = next.map_or(ask.clone(), |next| format!("{next}\n\n{ask}"));
        // In a run with RDNative: off by one tick.
        let ran = self.s.get("rdnative_ran").parse::<i64>().unwrap_or(0);
        let extension = ran > 0 && crash.when >= ran && rdnative::on(&self.s, self.root.layer.as_ref());
        let sent = self.s.get("logs_sent").parse::<i64>().unwrap_or(0);
        // (Not where another session ran since: its log is the one that would go.)
        let to_send = support::URL.and(self.root.layer.as_ref()).and_then(|layer| support::crashed_session(layer, crash.when, sent));
        self.tell_crash(ask, extension, to_send);
    }

    /// The one dialog after a crash: what is `said` of it; the question whether the logs may be sent, where
    /// they are still those of the crashed session `to_send` and the player has not settled that (see `support::asks`); with `extension`
    /// a box that turns RDNative off.
    fn tell_crash(&mut self, said: String, extension: bool, to_send: Option<String>) {
        let mut text = said;
        let mut add = |more: &str| text.push_str(&format!("\n\n{more}"));
        let mut ticks = Vec::new();
        if extension {
            add(self.t("rdn_was_on"));
            ticks.push((self.t("rdn_turn_off").to_owned(), Ticked::ExtensionOff, false));
        }
        let hint = to_send.is_none();
        if let Some(session) = to_send.filter(|_| support::asks(&self.s)) {
            add(self.t("m_crash_send"));
            ticks.push((self.t("b_never_ask").to_owned(), Ticked::NeverAsk, false));
            // The card on Home asks for the same: at the next start, not beside this.
            self.notice = false;
            let labels = ["b_send_once", "b_send_always", "b_no"].map(|key| self.t(key).to_owned());
            self.ask_three(text, Kind::Warning, labels, Then::SendOnce(session), Then::SendAlways, Then::Nothing);
        } else {
            if hint {
                add(self.t("m_crash_zip"));
            }
            self.say(text, Kind::Warning);
        }
        if let Some(d) = self.dialogs.back_mut() {
            d.ticks = ticks;
        }
    }

    /// Where the card's memory was full in the last session, the upscaler's next lighter mode is
    /// offered: once for each choice, and not where there is none lighter.
    fn offer_lighter(&mut self) {
        let Some(mode) = profiles::lighter_mode(self.s.get("upscaler")) else { return };
        let Some((when, used, budget)) = self.root.layer.as_ref().and_then(services::card_was_full) else { return };
        let now = self.s.get("upscaler").to_owned();
        if !tells_full(self.s.get("full_told"), when, &now) {
            return;
        }
        self.s.set("full_told", format!("{when}|{now}"));
        let _ = self.keep();
        let gb = |mb: u64| format!("{:.1}", mb as f64 / 1024.0);
        let ask = fmt(
            self.tr(
                "La memoria de la tarjeta gráfica se llenó en la última sesión ({0} GB en uso de {1} GB disponibles). Eso causa tirones y texturas borrosas.\n\nUn modo de escalado más ligero ocupa menos. ¿Cambiar de «{2}» a «{3}»?",
                "A memória da placa de vídeo ficou cheia na última sessão ({0} GB em uso de {1} GB disponíveis). Isso causa travadinhas e texturas borradas.\n\nUm modo de upscaling mais leve ocupa menos. Mudar de \"{2}\" para \"{3}\"?",
                "The graphics card's memory was full in the last session ({0} GB in use of {1} GB available). That causes stutter and blurry textures.\n\nA lighter upscaler mode takes less of it. Change \"{2}\" to \"{3}\"?",
            ),
            &[&gb(used), &gb(budget), &now, &mode],
        );
        self.ask(ask, Kind::Question, Then::Reco(vec![("upscaler", mode)]));
    }

    /// "Save logs as ZIP": the logs' zip made, shown in Explorer and on the clipboard.
    fn save_zip(&mut self) {
        let Some(layer) = self.root.layer.clone() else { return };
        if self.zip_rx.is_some() {
            return;
        }
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(services::make_log_zip(&layer));
        });
        self.zip_rx = Some(rx);
    }

    fn poll_zip(&mut self) {
        let Some(rx) = &self.zip_rx else { return };
        let zip = match rx.try_recv() {
            Ok(zip) => zip,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(_) => None,
        };
        self.zip_rx = None;
        let Some(zip) = zip else {
            self.say(self.t("m_no_zip"), Kind::Warning);
            return;
        };
        paths::show_in_folder(&zip);
        if paths::copy_file(&zip) {
            self.say(self.t("m_zip_copied"), Kind::Info);
        }
    }

    /// What [`crate::recovery::recover`] did at the start.
    pub fn say_recovered(&mut self, done: Option<anyhow::Result<String>>) {
        match done {
            None => {}
            Some(Ok(version)) => {
                let text = fmt(
                    self.tr(
                        "La última actualización se interrumpió. LumeGX volvió a la versión {0}; puedes actualizar de nuevo.",
                        "A última atualização foi interrompida. O LumeGX voltou para a versão {0}; você pode atualizar de novo.",
                        "The last update was cut short. LumeGX is back at version {0}; you can update again.",
                    ),
                    &[&version],
                );
                self.say(text, Kind::Info);
            }
            Some(Err(e)) => {
                let text = fmt(
                    self.tr(
                        "La última actualización se interrumpió y no se pudo deshacer. Descarga LumeGX de nuevo y descomprímelo en esta carpeta; tus partidas y ajustes se quedan.\n\n{0}",
                        "A última atualização foi interrompida e não deu para desfazer. Baixe o LumeGX de novo e extraia nesta pasta; seus saves e ajustes ficam.\n\n{0}",
                        "The last update was cut short and could not be undone. Download LumeGX again and unpack it over this folder; your saves and settings stay.\n\n{0}",
                    ),
                    &[&format!("{e:#}")],
                );
                self.say(text, Kind::Error);
            }
        }
    }

    /// The profile's title options into the title's `settings.ini` now, where it exists.
    pub(crate) fn write_title_options(&mut self, gone: &[String]) {
        if let Some(layer) = self.root.layer.clone()
            && let Err(e) = play::write_title_options(&self.s, &layer, gone)
        {
            self.say(format!("settings.ini: {e}"), Kind::Warning);
        }
    }

    /// What the profiles need to know of this PC.
    pub(crate) fn profile_host(&self) -> profiles::Host {
        let layer = self.root.layer.as_ref();
        profiles::Host {
            nvidia: self.has_nvidia,
            dlss: play::dlss_runs(layer),
            fsr: play::has_fsr(layer),
            xess: play::has_xess_sr(layer),
            vram_gb: self.hw.as_ref().map_or(0.0, |h| h.vram_gb),
            rt: self.hw.as_ref().is_some_and(|h| system::ray_queries(&h.gpu)),
        }
    }

    /// The suggestion for this PC's specs (a profile and a few adjustments, not a benchmark)
    /// against the choices now; applied if the player says so. `first`: the folder's first open
    /// (a strip offers it, nothing is asked, and only when something would change).
    fn recommend(&mut self, first: bool) {
        let Some(hw) = self.hw.clone() else { return };
        let host = self.profile_host();
        let (advice, values) = profiles::advised_values(&profiles::Pc::of(&hw), &self.s, &host);
        let helixsr = play::helixsr_dll(self.root.layer.as_ref()).is_some();
        let console = values.iter().find(|(k, _)| *k == "console").map_or(self.s.get("console"), |(_, v)| v);
        let title = profiles::encode(&profiles::console_title(console, &host));
        let count = |n: u32| if n == 0 { "?".to_owned() } else { n.to_string() };
        let mut lines = vec![fmt(
            self.t("reco_detected"),
            &[
                &hw.gpu,
                &format!("{:.0}", hw.vram_gb),
                &count(hw.cpu_cores),
                &count(hw.cpu_threads),
                &format!("{:.0}", hw.ram_gb),
                &hw.screen_w.to_string(),
                &hw.screen_h.to_string(),
            ],
        )];
        let name = self.t(profiles::profile(advice.profile).name);
        lines.push(fmt(self.t("reco_profile"), &[name]));
        lines.extend(advice.why.iter().map(|k| format!("  - {}", self.t(k))));
        lines.push(String::new());
        let mut changes = Vec::new();
        let mut shown = Vec::new();
        // No render resolution is suggested: nothing measured is behind it, and on 8 GB cards
        // 1440p has run out of video memory (LumeGX-RDNA1 issue 6). The game's own choice stays.
        for (key, want) in values {
            let now = self.s.get(key).to_owned();
            if now != want {
                let label = match key {
                    "console" => "console",
                    "upscaler" => "upscaler",
                    "fsr_version" => "fsr_version",
                    "sharpening" => "sharpening",
                    "frame_rate" => "rate",
                    "texture_detail" => "texture",
                    "stream_budget" => "budget",
                    "world_lod" => "beta_lod",
                    "draw_scale" => "world_draw",
                    "crowd_density" => "world_crowd",
                    "traffic_density" => "world_traffic",
                    "frame_generation" => "framegen",
                    _ => "simple_light",
                };
                lines.push(format!("{}: {}  ->  {}", self.t(label), self.label_of(key, &now), self.label_of(key, &want)));
                shown.push(format!("{}: {}  ->  {}", self.t(label), self.label_of(key, &now), self.label_of(key, &want)));
                changes.push((key, want));
            }
        }
        if self.s.get("title_options") != title {
            changes.push(("title_options", title));
        }
        let brief = format!("{}    \u{00b7}    {}", name, shown.join("    \u{00b7}    ").replace("  ->  ", " \u{2192} "));
        if hw.ram_gb > 0.0 && hw.ram_gb < 15.5 {
            lines.push(self.t("reco_ram").to_owned());
        }
        // No DLSS on this PC yet: where the cleaner picture is got.
        if !self.has_rtx && !helixsr {
            lines.push(self.t("reco_helixsr").to_owned());
        }
        let pc = format!("{}, {:.0} GB", hw.gpu, hw.vram_gb);
        if changes.is_empty() {
            if !first {
                self.say(fmt(self.t("m_reco_same"), &[&pc]), Kind::Info);
            }
            return;
        }
        // The first open asks nothing: a strip offers it, and the window stays in use.
        if first {
            self.reco_offer = Some((pc, brief, changes));
            return;
        }
        self.ask(fmt(self.t("m_reco"), &[&pc, &lines.join("\n")]), Kind::Question, Then::Reco(changes));
    }

    /// The label a picker shows for `value` of `key`.
    fn label_of(&self, key: &str, value: &str) -> String {
        let choices = self.choices(key);
        let (values, labels) = &*choices;
        values.iter().position(|v| v == value).map_or_else(|| self.name_of(key, value), |i| labels[i].clone())
    }

    /// The name of a choice by itself, also of one that is kept but not offered here (its files gone, another card).
    fn name_of(&self, key: &str, value: &str) -> String {
        let named = match (key, value.split_once(' ')) {
            ("upscaler", Some((up @ ("dlss" | "fsr" | "xess"), mode))) if profiles::MODES.contains(&mode) => {
                let mode = mode.replace(' ', "_");
                Some(match up {
                    "dlss" if self.has_rtx => self.t(&format!("v_dlss_{mode}")).to_owned(),
                    "dlss" => format!("{} (HelixSR)", self.t(&format!("v_dlss_{mode}"))),
                    "xess" => self.t(&format!("v_fsr_{mode}")).replace("FSR", "XeSS"),
                    _ => self.t(&format!("v_fsr_{mode}")).to_owned(),
                })
            }
            // A render size of its own: "FSR Custom (62%)".
            ("upscaler", Some((up @ ("dlss" | "fsr" | "xess"), mode))) if profiles::mode_percent(mode).is_some() => {
                let kind = if up == "xess" { "XeSS".to_owned() } else { up.to_uppercase() };
                let helix = if up == "dlss" && !self.has_rtx { " (HelixSR)" } else { "" };
                Some(format!("{kind} {} ({mode}){helix}", self.t("prof_custom")))
            }
            ("fsr_version", _) if value == "helix" => Some("FSR 4 (HelixSR)".to_owned()),
            ("sharpening", _) => value.parse::<f64>().ok().map(|v| format!("{:.0}%", v * 100.)),
            ("world_lod", _) => value.parse::<f64>().ok().map(|v| format!("{:.0}%", v * 100.)),
            ("recording_threads", _) if value.parse::<u8>().is_ok() => Some(fmt(self.t("v_threads"), &[value])),
            ("mouse_sens", _) if value.parse::<f64>().is_ok() => Some(format!("{}×", self.num(value))),
            ("simple_light", _) => Some(self.t(if self.light_is_simple(value) { "v_on" } else { "v_off_f" }).to_owned()),
            ("frame_generation", _) if value == "off" => Some(self.t("v_off_f").to_owned()),
            ("frame_generation", Some(("helixsr", _))) => {
                let name = play::fg_label(value);
                Some(fmt(self.t("v_experimental"), &[&name]))
            }
            ("frame_generation", _) => Some(play::fg_label(value)),
            _ => None,
        };
        named.unwrap_or_else(|| value.to_owned())
    }

    /// A picker's values and labels, cached (see `choices_cache`): drawing
    /// a page asks every frame, and making them probes the filesystem.
    fn choices(&self, key: &str) -> std::rc::Rc<(Vec<String>, Vec<String>)> {
        let intel = self.hw.as_ref().map(Hardware::is_intel);
        // (This one's names say what the choice runs as beside the upscaler chosen.)
        let named = (key == "frame_generation").then(|| format!("{key}/{}/{}", self.s.get(key), self.s.get("upscaler")));
        let as_key = named.as_deref().unwrap_or(key);
        {
            let cache = self.choices_cache.borrow();
            if let Some((.., made, choices)) = cache.iter().find(|(k, lang, rtx, i, ..)| {
                k == as_key && *lang == self.lang && *rtx == self.has_rtx && *i == intel
            }) && made.elapsed() < std::time::Duration::from_secs(5)
            {
                return choices.clone();
            }
        }
        let made = std::rc::Rc::new(self.make_choices(key));
        let mut cache = self.choices_cache.borrow_mut();
        cache.retain(|(k, lang, rtx, i, ..)| !(k == as_key && *lang == self.lang && *rtx == self.has_rtx && *i == intel));
        cache.push((as_key.to_owned(), self.lang, self.has_rtx, intel, std::time::Instant::now(), made.clone()));
        made
    }

    /// A picker's values and labels, made fresh (filesystem probes and all).
    fn make_choices(&self, key: &str) -> (Vec<String>, Vec<String>) {
        let t = |k| self.t(k).to_owned();
        let named = |v: String| {
            let name = self.name_of(key, &v);
            (v, name)
        };
        let pairs: Vec<(String, String)> = match key {
            "console" => vec![("series-s".into(), t("v_series_s")), ("series-x".into(), t("v_series_x")), (profiles::PS5_PRO.into(), t("prof_ps5pro"))],
            "language" => [
                ("auto", t("v_lang_auto")),
                ("en", "English".into()),
                ("pt-BR", "Português (Brasil)".into()),
                ("es", "Español".into()),
                ("de", "Deutsch".into()),
                ("fr", "Français".into()),
                ("pl", "Polski".into()),
                ("tr", "Türkçe".into()),
                ("zh-CN", "中文 (简体)".into()),
                ("zh-TW", "中文 (繁體)".into()),
            ]
            .into_iter()
            .map(|(v, l)| (v.to_owned(), l))
            .collect(),
            "prompts" => vec![("xbox".into(), t("v_xbox")), ("auto".into(), t("v_prompts_auto")), ("playstation".into(), t("v_playstation")), ("keys".into(), t("v_keys"))],
            "window_mode" => vec![("borderless".into(), t("v_borderless")), ("fullscreen".into(), t("v_fullscreen")), ("windowed".into(), t("v_windowed"))],
            "resolution" => std::iter::once(("default".to_owned(), t("v_res_default")))
                .chain(RES_SIZES.iter().map(|s| {
                    let note = if *s == "3840x2160" { " (4K)" } else { "" };
                    ((*s).to_owned(), format!("{}{note}", s.replace('x', " × ")))
                }))
                .collect(),
            "frame_rate" => ["30", "40", "60"].iter().map(|v| ((*v).to_owned(), format!("{v} FPS"))).collect(),
            "upscaler" => {
                // Off first, as in the frame generation list.
                let mut v = vec![("game taa".to_owned(), t("v_game_taa"))];
                // HelixSR's DLSS on cards without NVIDIA's: the same modes, marked as its.
                let helixsr = !self.has_rtx && play::helixsr_dll(self.root.layer.as_ref()).is_some();
                if self.has_rtx || helixsr {
                    v.extend(profiles::MODES.map(|m| named(format!("dlss {m}"))));
                }
                v.extend(profiles::MODES.map(|m| named(format!("fsr {m}"))));
                if play::has_xess_sr(self.root.layer.as_ref()) {
                    v.extend(profiles::MODES.map(|m| named(format!("xess {m}"))));
                }
                v
            }
            "fsr_version" => {
                let mut v = vec![("newest".into(), t("v_newest")), ("3.1".into(), "FSR 3.1".into())];
                if play::helix_fsr_dir(self.root.layer.as_ref()).is_some() {
                    v.push(named("helix".into()));
                }
                v
            }
            "perf_panel" => vec![
                ("off".into(), t("v_off")),
                ("compact".into(), t("v_compact")),
                ("on".into(), t("v_full")),
            ],
            "shader_notice" => vec![
                ("off".into(), t("v_off")),
                ("needed".into(), t("v_needed")),
                ("always".into(), t("v_always")),
            ],
            "dlss_model" => vec![("e".into(), t("v_model_e")), ("k".into(), "Preset K".into())],
            "sharpening" => {
                let mut v = vec![("default".to_owned(), t("v_sharp_default")), ("off".to_owned(), t("v_off_f"))];
                // In percent, as in F10.
                v.extend(play::SHARPENING.map(|x| named(x.to_owned())));
                if let Some(last) = v.last_mut() {
                    last.1 = format!("{} ({})", last.1, t("v_max"));
                }
                v
            }
            "frame_generation" => {
                let layer = self.root.layer.as_ref();
                let mut v: Vec<_> = ["off", "fsr 2x"].map(|c| named(c.to_owned())).into();
                // Not where AMD's DLL runs FSR 4's, of which the layer makes 2x alone.
                if self.hw.as_ref().is_some_and(|hw| !crate::system::fsr4_frames(&hw.gpu)) {
                    v.extend(play::FG_TARGETS.map(|n| named(format!("fsr auto {n}"))));
                }
                let mvfg = v.len() + 1;
                v.extend(["mvfg auto 30", "mvfg 2x", "mvfg 3x", "mvfg 4x"].map(|c| named(c.to_owned())));
                if self.has_rtx {
                    // What the card does not reach, the layer lowers and says.
                    v.extend(["dlss 2x", "dlss 3x", "dlss 4x"].map(|c| named(c.to_owned())));
                }
                if play::has_xess(self.root.layer.as_ref()) {
                    // Past 2× on Intel's cards only: the layer lowers it to 2× on any other.
                    let most: &[&str] = if self.hw.as_ref().is_none_or(Hardware::is_intel) { &["2", "3", "4"] } else { &["2"] };
                    for n in most {
                        v.push(named(format!("xess {n}x")));
                    }
                }
                let helix = play::has_helix_fg(layer);
                // (Where HelixSR is there without it, greyed: the row under Status gets it, on cards that have that row.)
                let helix_got = !self.has_rtx && play::helix_fg_missing(layer);
                if helix || helix_got {
                    v.push(named(play::HELIX_FG.to_owned()));
                }
                // The choice kept is in the list also where it does not run as picked here, with
                // what runs in its place; it stays until the player changes it.
                let current = self.s.get("frame_generation").to_owned();
                let upscaler = self.root.layer.as_ref().is_some_and(|layer| play::upscales(&self.s, layer));
                // A rate set on the slider under the list: beside the others of MVFG.
                if current.starts_with("mvfg ") && !v.iter().any(|(value, _)| *value == current) {
                    v.insert(mvfg, named(current.clone()));
                }
                // FSR's Auto, set on another card or in F10: what the layer makes of it here, where the card is known.
                if current.starts_with("fsr auto ") && !v.iter().any(|(value, _)| *value == current) {
                    let name = self.name_of(key, &current);
                    let label = if self.hw.is_some() { fmt(self.t("v_runs_here_as"), &[&name, &self.name_of(key, "fsr 2x")]) } else { name };
                    v.insert(2, (current.clone(), label));
                }
                let (actual, reason) = play::fg_actual(&current, self.has_rtx, self.hw.as_ref().map(Hardware::is_intel), play::has_xess(layer), upscaler, helix);
                if reason.is_some() {
                    let runs = self.name_of(key, &actual);
                    let label = fmt(self.t("v_runs_here_as"), &[&self.name_of(key, &current), &runs]);
                    match v.iter_mut().find(|(value, _)| *value == current) {
                        Some(entry) => entry.1 = label,
                        None => v.push((current, label)),
                    }
                }
                if helix_got && let Some(entry) = v.iter_mut().find(|(value, _)| value == play::HELIX_FG) {
                    entry.1 = fmt(self.t("v_get_under_status"), &[&self.name_of(key, play::HELIX_FG)]);
                }
                v
            }
            "texture_memory" => [("off".to_owned(), t("v_off")), ("auto".to_owned(), t("v_auto"))]
                .into_iter()
                .chain(crate::play::TEXTURE_MEMORY.map(|v| (v.to_owned(), v.to_owned())))
                .collect(),
            "texture_detail" => vec![("full".into(), t("v_full")), ("1 level down".into(), t("v_1down")), ("2 levels down".into(), t("v_2down"))],
            "stream_budget" => {
                let mut v = vec![("auto".into(), t("v_auto")), ("default".into(), t("v_default"))];
                v.extend(play::stream_budgets().iter().map(|mb| ((*mb).into(), format!("{mb} MB"))));
                v
            }
            "input" => vec![("auto".into(), t("v_auto")), ("mnk".into(), t("v_mnk")), ("pad".into(), t("v_pad"))],
            "keyboard" => vec![
                ("classic".into(), t("v_kb_classic")),
                ("modern".into(), t("v_kb_modern")),
                ("custom".into(), t("v_kb_custom")),
                ("darner".into(), t("v_kb_darner")),
            ],
            "mouse_sens" => play::MOUSE_SENS
                .iter()
                .map(|v| {
                    let (v, name) = named((*v).to_owned());
                    let name = if v == "1.0" { format!("{name} ({})", t("v_sens_default")) } else { name };
                    (v, name)
                })
                .collect(),
            "audio_lock" => vec![("auto".into(), t("v_auto")), ("on".into(), t("v_on")), ("off".into(), t("v_off"))],
            "world_lod" => vec![("keep".into(), t("beta_keep")), ("default".into(), t("v_default")), named("0.5".into())],
            "draw_scale" | "crowd_density" | "traffic_density" => {
                let steps = if key == "draw_scale" { crate::settings::DRAW_STEPS } else { crate::settings::DENSITY_STEPS };
                std::iter::once(("keep".to_owned(), t("beta_keep"))).chain(steps.iter().map(|s| ((*s).to_owned(), (*s).to_owned()))).collect()
            }
            "recording_threads" => {
                // What the layer comes to by itself here.
                let here = larp_core::recording::auto_threads(std::thread::available_parallelism().map_or(1, |n| n.get()));
                std::iter::once(("auto".to_owned(), fmt(self.t("v_auto_threads"), &[&here.to_string()])))
                    .chain(["5", "6", "7", "8"].map(|n| named(n.to_owned())))
                    .collect()
            }
            // (Automatic is the layer's own choice, for now to wait for every pipeline)
            "pipeline_wait" => vec![("auto".into(), format!("{} ({})", t("v_auto"), t("v_off_f"))), ("never".into(), t("v_off_f")), ("4".into(), "4 ms".into()), ("8".into(), "8 ms".into()), ("16".into(), "16 ms".into())],
            _ => Vec::new(),
        };
        pairs.into_iter().unzip()
    }

    // ---- PLAY ----

    /// PLAY from its check `from` on: 0 the game's file, 1 the memory, 2 the Agility SDK and the card, 3
    /// a game already running, 4 NVIDIA's shader heap, 5 the experimental driver extension, 6 the start. A question
    /// stops it; its Yes goes on from the next check.
    fn play(&mut self, ctx: &egui::Context, from: u8) {
        if self.updating() {
            return;
        }
        // The game would start while Steam closes, and miss it.
        if self.trophies.work.is_some() {
            self.say(self.steam_busy(), Kind::Info);
            return;
        }
        if self.nv_rx.is_some() {
            return;
        }
        if self.extension_busy() {
            self.say(self.t("rdn_busy"), Kind::Info);
            return;
        }
        if self.saves_rx.is_some() {
            let text = self.tr("Las partidas aún se están copiando.", "Os saves ainda estão sendo copiados.", "The saves are still being copied.");
            self.say(text, Kind::Info);
            return;
        }
        let Some(layer) = self.root.layer.clone() else { return };
        if from == 0
            && !self.mixed_ok
            && let Some(files) = std::env::current_exe().ok().and_then(|me| crate::recovery::two_releases(&self.root, &me))
        {
            let ask = fmt(
                self.tr(
                    "En esta carpeta hay archivos de dos versiones de LumeGX:\n\n{0}\n\nAsí el juego puede no iniciarse o fallar después. Descomprime de nuevo la versión completa sobre esta carpeta y deja que reemplace todos los archivos. Tus partidas y ajustes se quedan.\n\n¿Iniciar igualmente?",
                    "Esta pasta tem arquivos de duas versões do LumeGX:\n\n{0}\n\nAssim o jogo pode não abrir ou falhar depois. Descompacte de novo a versão completa sobre esta pasta e deixe substituir todos os arquivos. Seus saves e ajustes ficam.\n\nAbrir mesmo assim?",
                    "This folder holds files of two LumeGX releases:\n\n{0}\n\nThe game may not start like this, or may fail later. Unpack the whole release again over this folder and let it replace every file. Your saves and settings stay.\n\nStart anyway?",
                ),
                &[&files],
            );
            self.ask(ask, Kind::Warning, Then::MixedAnyway);
            return;
        }
        if from == 0 {
            match self.game_state() {
                GameExe::Ok => {}
                other => {
                    self.page = 0;
                    let msg = match other {
                        GameExe::Empty(n) => fmt(self.t("m_game_empty"), &[&paths::format_bytes(n)]),
                        GameExe::Cloud => self.t("m_game_cloud").to_owned(),
                        _ => self.t("m_folder").to_owned(),
                    };
                    self.say(msg, Kind::Warning);
                    return;
                }
            }
        }
        if from == 0 {
            self.go = play::Go::default();
        }
        if from == 0 && paths::graphics_textures_bad(self.s.get("game_dir")) {
            self.page = 0;
            let ask = fmt(
                self.tr(
                    "A la carpeta del juego le falta este archivo o está incompleto:\n\n{0}\n\nSin él, el juego se cierra tras la pantalla de título. Cópialo de nuevo desde una copia completa. ¿Iniciar igualmente?",
                    "Este arquivo falta na pasta do jogo ou está incompleto:\n\n{0}\n\nSem ele, o jogo fecha depois da tela de título. Copie-o de novo de uma cópia completa. Abrir mesmo assim?",
                    "This file is missing from the game folder, or incomplete:\n\n{0}\n\nWithout it the game closes after the title screen. Copy it again from a complete copy. Start anyway?",
                ),
                &[paths::GRAPHICS_TEXTURES],
            );
            self.ask(ask, Kind::Warning, Then::Play(1));
            return;
        }
        if from == 0 {
            let bad = crate::gamefiles::bad(self.s.get("game_dir"));
            if crate::gamefiles::asks(&bad, self.s.get("files_seen"), services::stopped_for_a_file(self.root.layer.as_ref()), self.s.get("files_stop")) {
                self.page = 0;
                let ask = fmt(
                    self.tr(
                        "Estos archivos del juego faltan o están incompletos:\n\n{0}\n\nEl juego puede cerrarse, congelarse o mostrar superficies sin imagen donde los necesita. Cópialos de nuevo desde una copia completa. ¿Iniciar igualmente?",
                        "Estes arquivos do jogo faltam ou estão incompletos:\n\n{0}\n\nO jogo pode fechar, travar ou mostrar superfícies sem imagem onde precisa deles. Copie-os de novo de uma cópia completa. Abrir mesmo assim?",
                        "These files of the game are missing or incomplete:\n\n{0}\n\nThe game can crash, freeze or show surfaces with no picture where it needs them. Copy them again from a complete copy. Start anyway?",
                    ),
                    &[&crate::gamefiles::list(&bad, self.tr("falta", "falta", "missing"))],
                );
                self.ask(ask, Kind::Warning, Then::FilesAnyway(crate::gamefiles::mark(&bad)));
                return;
            }
        }
        // Said once for as long as it stays so; Yes comes back here and goes on.
        if from <= 1 {
            // (Not loaded on another maker's card, so its DLL is not missed there.)
            let missing = play::mfg_missing(&self.s, &layer).filter(|_| self.has_nvidia);
            let told = self.s.on("mfg_seen");
            self.s.set("mfg_seen", if missing.is_some() { "on" } else { "off" });
            if let Some(folder) = missing.filter(|_| !told) {
                self.ask(fmt(self.t("m_mfg_missing"), &[&folder.display().to_string()]), Kind::Warning, Then::Play(1));
                return;
            }
        }
        if from <= 1
            && let Some(w) = system::memory_warning(self.lang).or_else(|| system::left_warning(self.lang))
        {
            self.ask(w, Kind::Warning, Then::Play(2));
            return;
        }
        if from <= 2 && !play::has_agility(Some(&layer)) {
            self.page = 0;
            // Windows makes no device without it: the download, not a start that must fail. (Wine
            // has a D3D12 of its own.)
            if system::on_wine() {
                self.ask(self.t("m_agility"), Kind::Warning, Then::Play(3));
            } else {
                self.offer_deps();
            }
            return;
        }
        // Said before the start, and the start still the player's: the driver may have changed since
        // the launcher looked.
        if from <= 2 && let Some(cards) = self.hw.as_ref().filter(|h| h.card_refused).map(|h| (h.refused.clone(), h.too_old.clone())) {
            self.tell_refused(&cards.0, cards.1, false);
            return;
        }
        if from <= 3 {
            let here = paths::game_processes_of(&layer.exe);
            if !here.is_empty() {
                self.ask(self.t("m_running_here"), Kind::Warning, Then::EndGame(here));
                return;
            }
            if paths::game_running() {
                self.ask(self.t("m_running"), Kind::Warning, Then::Play(4));
                return;
            }
        }
        if from <= 4 && self.nv_heap(&layer) {
            return;
        }
        // Checked before every start: the driver, the card or the folder may have changed. It goes on from its answer.
        if from <= 5 && rdnative::on(&self.s, Some(&layer)) {
            if !self.offer_extension_loss() {
                self.check_extension(rdnative::Ask::Start);
            }
            return;
        }
        let _ = self.keep();
        // Nothing is sent while the game runs: an upload under way ends here, and its session
        // is sent after this one.
        self.logs_stop.store(true, std::sync::atomic::Ordering::Relaxed);
        self.end_cache_look();
        let started = play::start(&mut self.s, &layer, self.go);
        // What the game's files hold now is kept with the choices.
        let _ = self.keep();
        match started {
            Ok(game) => {
                // The music makes way for the game.
                if let Some(audio) = self.audio.as_mut() {
                    audio.fade_out_music(1.5);
                }
                self.hide_when_up = self.s.on("hide_on_play");
                self.watch_game(game, ctx);
            }
            // Another window started it since this one looked: asked as it is when it is found at once.
            Err(e) if e.is::<play::Running>() => self.play(ctx, 3),
            Err(e) if e.is::<play::Starting>() => {
                self.go.past_start = true;
                self.ask(self.t("m_starting"), Kind::Warning, Then::Play(6));
            }
            // Until the good file is back, which each PLAY tries first; or at the player's word.
            Err(e) if e.is::<play::Broken>() => {
                self.go.past_cut = true;
                self.ask(fmt(self.t("m_play_cut"), &[&e.to_string()]), Kind::Warning, Then::Play(6));
            }
            // Said, and then started with what its files hold.
            Err(e) if e.is::<play::Unwritten>() => {
                self.go.old_settings = true;
                self.say_then(fmt(self.t("m_play_before"), &[&e.to_string()]), Kind::Warning, Then::Play(6));
            }
            Err(e) => {
                self.say(fmt(self.t("m_failed"), &[&e.to_string()]), Kind::Error);
            }
        }
    }

    /// NVIDIA's shader heap for `larp.exe`: asked about while it is under 1 GB (and once more
    /// after a crash with the card stopped, where it was declined). Never blocks the start:
    /// true when it asks, the start going on from either answer.
    fn nv_heap(&mut self, layer: &crate::paths::Layer) -> bool {
        let mut again = false;
        if self.s.get("nv_heap") == "declined"
            && let Some(crash) = services::last_crash(Some(layer))
            && services::is_gpu_crash(&crash.what)
            && self.s.get("nv_heap_crash").parse::<i64>().unwrap_or(0) < crash.when
        {
            self.s.set("nv_heap_crash", crash.when.to_string());
            again = true;
        }
        if (self.s.get("nv_heap") != "ask" && !again) || !self.has_nvidia {
            return false;
        }
        let Some(mb) = services::nv_heap_mb(layer) else { return false };
        if mb >= 1024 {
            self.s.set("nv_heap", "done");
            return false;
        }
        let ask = if again { format!("{}\n\n{}", self.t("m_nv_heap_crash"), self.t("m_nv_heap")) } else { self.t("m_nv_heap").to_owned() };
        self.ask_or(ask, Kind::Info, Then::NvHeap(true), Then::NvHeap(false));
        true
    }

    // ---- the experimental driver extension ----

    /// How this PC's card stands to it; none where it is not offered.
    fn extension_tier(&self) -> Option<rdnative::Tier> {
        rdnative::OFFERED.then(|| self.hw.as_ref().and_then(|hw| rdnative::tier(&hw.gpu)))?
    }

    /// Whether it is being fetched or checked.
    fn extension_busy(&self) -> bool {
        self.extension_rx.is_some() || matches!(self.task.as_ref().map(|t| &t.work), Some(Work::Deps(sets)) if sets.contains(&deps::Set::RdNative))
    }

    /// The latest release fetched because the player asked for it: the first one here leads to the question whether to
    /// turn it on, a later one takes the place of the one that is here.
    fn get_extension(&mut self) {
        if self.task.is_some() || self.extension_rx.is_some() {
            return;
        }
        self.extension_new = self.root.layer.as_ref().is_some_and(|l| rdnative::installed(&l.bin).is_none());
        self.start_task(Work::Deps(vec![deps::Set::RdNative]));
    }

    /// Whether there is a newer one: asked by the player, or `quiet`ly by its page, at most once a day and not where the
    /// player wants no looking for updates. It only tells.
    fn look_for_extension(&mut self, quiet: bool) {
        let now = paths::unix_now();
        let looked = self.s.get("rdnative_looked").parse::<i64>().unwrap_or(0);
        if self.extension_look.is_some() || (quiet && (!self.s.on("update_check") || self.game_was_running || (now - looked).abs() < 24 * 3600)) {
            return;
        }
        self.s.set("rdnative_looked", now.to_string());
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(rdnative::latest().map_err(|e| format!("{e:#}")));
        });
        self.extension_look = Some((quiet, rx));
    }

    fn poll_extension_look(&mut self) {
        let Some((quiet, rx)) = &self.extension_look else { return };
        let (quiet, found) = match rx.try_recv() {
            Ok(found) => (*quiet, found),
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(_) => (true, Err(String::new())),
        };
        self.extension_look = None;
        match found {
            Ok(tag) => {
                self.s.set("rdnative_newest", tag.clone());
                let Some((layer, have)) = self.root.layer.as_ref().and_then(|l| Some((l, rdnative::installed(&l.bin)?))) else { return };
                if quiet || rdnative::newer(&tag, &have).is_some() {
                } else if have.whole(&layer.bin) {
                    self.say(fmt(self.t("rdn_newest"), &[&have.version]), Kind::Info);
                } else {
                    // Files of it are missing: the player was told that this fetches them again.
                    self.get_extension();
                }
            }
            Err(_) if quiet => {}
            Err(e) => self.extension_not_got(e),
        }
    }

    fn extension_not_got(&mut self, e: String) {
        match rdnative::quiet(&e) {
            Some(key) => self.say(fmt(self.t(key), &[rdnative::LEAST]), Kind::Info),
            None => self.say(e, Kind::Warning),
        }
    }

    /// The player turns it on: its caution first, once, then its check, whose answer decides.
    fn turn_extension_on(&mut self) {
        if paths::game_running() {
            self.say(self.t("m_close_game"), Kind::Warning);
        } else if rdnative::waits_for_restart(&self.s) {
            self.say(self.t("rdn_restart"), Kind::Warning);
        } else if !self.s.on("rdnative_agreed") {
            self.ask(self.t("m_rdn_warn"), Kind::Warning, Then::ExtensionOn);
        } else {
            self.check_extension(if rdnative::lost(&self.s) > 0 { rdnative::Ask::OnAnew } else { rdnative::Ask::On });
        }
    }

    fn check_extension(&mut self, ask: rdnative::Ask) {
        let Some(layer) = self.root.layer.clone() else { return };
        if self.extension_busy() || self.updating() {
            self.say(self.t("rdn_busy"), Kind::Info);
            return;
        }
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(rdnative::check(&layer, ask));
        });
        self.extension_rx = Some((ask, rx));
    }

    fn poll_extension(&mut self, ctx: &egui::Context) {
        // Never with Intel's frame generation, wherever that was chosen (the picker, a suggestion, a profile).
        if self.s.on("rdnative") && self.s.get("frame_generation").starts_with("xess ") && rdnative::on(&self.s, self.root.layer.as_ref()) {
            self.s.set("frame_generation", "off");
            self.say(self.t("rdn_xess"), Kind::Warning);
        }
        let Some((ask, rx)) = &self.extension_rx else { return };
        let done = match rx.try_recv() {
            Ok(done) => done,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(_) => Err(rdnative::Stop::Failed("?".to_owned())),
        };
        let ask = *ask;
        self.extension_rx = None;
        self.extension_checked(ask, done, ctx);
    }

    /// Its check is `done`: it is on or the game starts with it, or it is off and the player is told why.
    fn extension_checked(&mut self, ask: rdnative::Ask, done: Result<rdnative::Checked, rdnative::Stop>, ctx: &egui::Context) {
        let start = ask == rdnative::Ask::Start;
        let why = match done {
            Ok(checked) if checked.verdict != rdnative::Verdict::No => {
                if start {
                    let before = self.game_started;
                    self.play(ctx, 6);
                    // Something else held the start up (saves being copied, say): nothing is left there without a game.
                    if self.game_started == before {
                        self.put_extension_away();
                    }
                    return;
                }
                self.put_extension_away();
                self.s.set("rdnative", "on");
                self.s.set("rdnative_lost", "0");
                let mut text = fmt(self.t("rdn_on"), &[&checked.text]);
                let own = rdnative::overridden(&self.s);
                if !own.is_empty() {
                    text.push_str(&format!("\n\n{}", fmt(self.t("rdn_vars"), &[&own.join("; ")])));
                }
                self.say(text, if checked.verdict == rdnative::Verdict::Warned { Kind::Warning } else { Kind::Info });
                return;
            }
            Ok(checked) => checked.words(),
            Err(stop) => stop.words(),
        };
        let why = fmt(self.t(why.0), &[&why.1]);
        self.put_extension_away();
        self.s.set("rdnative", "off");
        if start {
            self.ask(format!("{why}\n\n{}", self.t("rdn_start_without")), Kind::Warning, Then::Play(6));
        } else {
            self.say(why, Kind::Warning);
        }
    }

    fn put_extension_away(&self) {
        if let Some(layer) = &self.root.layer {
            rdnative::put_away(&layer.bin);
        }
    }

    /// The graphics card was lost in the last run with it: it is off, and the player is told so. False where it was not.
    fn offer_extension_loss(&mut self) -> bool {
        let Some(when) = self.root.layer.as_ref().and_then(|l| rdnative::loss(&self.s, l)) else { return false };
        rdnative::take_loss(&mut self.s, when);
        let _ = self.keep();
        let key = if rdnative::waits_for_restart(&self.s) { "m_rdn_lost" } else { "m_rdn_lost_since" };
        self.say(self.t(key), Kind::Warning);
        true
    }

    fn remove_extension(&mut self) {
        if paths::game_running() {
            self.say(self.t("m_close_game"), Kind::Warning);
            return;
        }
        let Some(layer) = self.root.layer.clone().filter(|_| !self.extension_busy()) else { return };
        self.s.set("rdnative", "off");
        // Another download is another choice: its caution is shown again.
        self.s.set("rdnative_agreed", "off");
        for (key, none) in [("rdnative_newest", ""), ("rdnative_looked", "0"), ("rdnative_ran", "0")] {
            self.s.set(key, none);
        }
        // (A card lost with it still asks for a restart, should it be fetched again before one.)
        if !rdnative::waits_for_restart(&self.s) {
            self.s.set("rdnative_lost", "0");
        }
        let _ = self.keep();
        match rdnative::remove(&layer, rdnative::data().as_deref(), rdnative::shared().as_deref()) {
            Ok(()) => self.say(self.t("rdn_removed"), Kind::Info),
            Err(e) => self.say(format!("{e:#}"), Kind::Warning),
        }
    }

    // ---- background work ----

    /// F10's export (`export`) or import from here: Windows' file dialog, then `larp.exe
    /// settings` ([`play::share`]), on a thread of their own; [`App::poll`] says how it went. An
    /// import waits for the game to be closed (it writes the files the game keeps).
    fn start_share(&mut self, export: bool) {
        if self.share_rx.is_some() {
            return;
        }
        let Some(layer) = self.root.layer.clone() else { return };
        if !export && paths::game_running() {
            self.say(self.t("m_close_game"), Kind::Warning);
            return;
        }
        let game_dir = self.s.get("game_dir").trim().to_owned();
        if paths::title_id(&game_dir).is_none() {
            self.say(self.t("m_share_no_game"), Kind::Warning);
            return;
        }
        let title = self.t(if export { "t_export" } else { "t_import" });
        let lang = self.lang.code();

        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let done = paths::pick_ini(title, "LumeGX-config.ini", export).map(|file| {
                let result = play::share(&layer, &game_dir, &file, export, lang);
                (file, result)
            });
            let _ = tx.send(done);
        });
        self.share_rx = Some((export, rx));
    }

    /// The check of the settings files (`larp.exe settings check`) off the UI thread. At the
    /// launcher's start (`manual` false) it asks only about findings not left before and says
    /// nothing otherwise; asked for (`manual`) it says when all is in order.
    fn start_files_check(&mut self, manual: bool) {
        if self.check_rx.is_some() || self.check_fix_rx.is_some() || self.share_rx.is_some() {
            return;
        }
        let Some(layer) = self.root.layer.clone() else { return };
        let game_dir = self.s.get("game_dir").trim().to_owned();
        if paths::title_id(&game_dir).is_none() {
            if manual {
                self.say(self.t("m_share_no_game"), Kind::Warning);
            }
            return;
        }
        if manual && paths::game_running() {
            self.say(self.t("m_close_game"), Kind::Warning);
            return;
        }
        let extra = self.s.get("extra").to_owned();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(settings_check::check(&layer, &game_dir, &extra));
        });
        self.check_rx = Some((manual, rx));
    }

    /// What the check found, as one question: a sentence, up to six findings in words and the
    /// rest counted, three answers (the recommended one first).
    fn ask_check(&mut self, r: &settings_check::Report) {
        use settings_check::{Kind as K, Verdict};
        // Options of another build do no harm and stay: said once, with nothing to choose.
        let (names, more) = settings_check::unknown_options(r);
        let names = if more == 0 { names } else { format!("{names} {}", fmt(self.t("chk_more"), &[&more.to_string()])) };
        if r.verdict == Verdict::Note {
            self.say_then(fmt(self.t("chk_note"), &[&names]), Kind::Info, Then::CheckLeave(settings_check::fingerprint(r)));
            return;
        }
        let mut lines = vec![self.t("chk_intro").to_owned(), String::new()];
        let shown: Vec<_> = r.faults.iter().filter(|f| f.kind != K::Unknown).collect();
        for f in shown.iter().take(6) {
            let line = f.line.to_string();
            let (key, args): (&str, [&str; 4]) = (
                match f.kind {
                    K::Unknown => continue,
                    K::Value => "chk_value",
                    K::Line => "chk_line",
                    K::Text => "chk_text",
                    K::Again => "chk_again",
                    K::Variable => "chk_variable",
                },
                [&f.file, &line, &f.key, &f.value],
            );
            lines.push(format!("\u{2022} {}", fmt(self.t(key), &args)));
        }
        if shown.len() > 6 {
            lines.push(fmt(self.t("chk_more"), &[&(shown.len() - 6).to_string()]));
        }
        if !names.is_empty() {
            lines.extend([String::new(), fmt(self.t("chk_unknown"), &[&names])]);
        }
        let vars = settings_check::unknown_variables(r);
        lines.push(String::new());
        if !vars.is_empty() {
            lines.push(self.t("chk_vars").to_owned());
        }
        lines.push(self.t("chk_keep").to_owned());
        let (clean, reset) = (self.t("chk_clean").to_owned(), self.t("chk_reset").to_owned());
        let leave = self.t("chk_leave").to_owned();
        let hash = settings_check::fingerprint(r);
        let (first, second, first_reset) = if r.verdict == Verdict::Reset { (reset, clean, true) } else { (clean, reset, false) };
        self.ask_three(
            lines.join("\n"),
            Kind::Question,
            [first, second, leave],
            Then::CheckFix(first_reset, vars.clone()),
            Then::CheckFix(!first_reset, vars),
            Then::CheckLeave(hash),
        );
    }

    fn start_check_fix(&mut self, reset: bool, vars: Vec<String>) {
        if self.check_fix_rx.is_some() {
            return;
        }
        let Some(layer) = self.root.layer.clone() else { return };
        if paths::game_running() {
            self.say(self.t("m_close_game"), Kind::Warning);
            return;
        }
        let game_dir = self.s.get("game_dir").trim().to_owned();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(settings_check::fix(&layer, &game_dir, reset));
        });
        self.check_fix_rx = Some((vars, rx));
    }

    fn start_task(&mut self, work: Work) {
        if self.task.is_some() || self.extension_rx.is_some() {
            return;
        }
        // An update also puts back a larp.exe that is gone.
        let layer = self.root.layer.clone();
        if layer.is_none() && !matches!(work, Work::Update(_)) {
            return;
        }
        let progress: Progress = Arc::new(Mutex::new(String::new()));
        let (tx, rx) = channel();
        let p = progress.clone();
        let root = self.root.clone();
        match &work {
            Work::Deps(sets) => {
                let (Some(layer), sets) = (layer, sets.clone()) else { return };
                std::thread::spawn(move || {
                    let mut lines = Vec::new();
                    for set in sets {
                        match deps::install(&layer.bin, set, &p) {
                            Ok(mut done) => lines.append(&mut done),
                            Err(e) => {
                                let _ = tx.send(Err(format!("{}{e:#}", lines.iter().map(|l| format!("{l}
")).collect::<String>())));
                                return;
                            }
                        }
                    }
                    let _ = tx.send(Ok(lines));
                });
            }
            Work::ClearCache => {
                let Some(layer) = layer else { return };
                std::thread::spawn(move || {
                    services::clear_cache(&layer, &|n| {
                        if let Ok(mut s) = p.lock() {
                            *s = n.to_string();
                        }
                    });
                    let _ = tx.send(Ok(Vec::new()));
                });
            }
            Work::ClearOld => {
                self.cache_stop = Arc::default();
                let stop = self.cache_stop.clone();
                std::thread::spawn(move || {
                    let done = services::clear_old_cache(&root, &stop, &|n| {
                        if let Ok(mut s) = p.lock() {
                            *s = n.to_string();
                        }
                    });
                    let _ = tx.send(Ok(vec![done.files.to_string(), crate::cachesize::gb(done.bytes)]));
                });
            }
            Work::Update(release) => {
                let release = release.clone();
                crate::recovery::begin();
                std::thread::spawn(move || {
                    let _ = tx.send(update::install(&root, &release, &p).map(|()| Vec::new()).map_err(|e| format!("{e:#}")));
                });
            }
        }
        self.task = Some(Task { work, progress, done: rx });
    }

    /// Waits on `game`, the process the launcher just started, on a thread of its own, which
    /// wakes the window once when it ends.
    fn watch_game(&mut self, mut game: std::process::Child, ctx: &egui::Context) {
        let (tx, rx) = channel();
        let wake = ctx.clone();
        let logs = self.root.layer.as_ref().map(|l| l.home.join("logs"));
        let layer = self.root.layer.clone();
        let title = paths::title_id(self.s.get("game_dir"));
        crate::waiter::watching(game.id());
        std::thread::spawn(move || {
            let code = game.wait().ok().and_then(|e| e.code());
            // One that F10 started again still writes the log.
            if let Some(logs) = logs.filter(|_| !paths::game_running()) {
                larp_core::runlog::process_ended(&logs, game.id(), code);
                services::record_from_windows(&logs, title.as_deref(), game.id(), code);
                if let Some(layer) = &layer {
                    rdnative::after_run(layer, rdnative::data().as_deref());
                }
                crate::waiter::ended();
            }
            let _ = tx.send(code);
            wake.request_repaint();
        });
        self.game_rx = Some(rx);
        self.game_started = Some(std::time::Instant::now());
        self.game_was_running = true;
    }

    /// The game just ended, with `code`: one that never came up is said so, with the last thing
    /// it said; a crash it wrote down is offered as at the launcher's start.
    fn game_ended(&mut self, code: Option<i32>, ctx: &egui::Context) {
        let short = self.game_started.take().is_some_and(|t| t.elapsed() < STAYS_UP);
        self.hide_when_up = false;
        // F10's restart ends one game and starts another.
        self.game_took_over = self.game_was_running;
        if self.game_was_running {
            return;
        }
        self.come_back(ctx);
        self.offer_extension_loss();
        let asked = self.dialogs.len();
        self.offer_crash();
        if self.dialogs.len() != asked {
            return;
        }
        // The game before it ended in order, or none here saw this one's code: the log has its error.
        let not_again = self.root.layer.as_ref().filter(|_| matches!(code, None | Some(0))).and_then(services::did_not_start);
        if code == Some(0) && not_again.is_none() {
            return;
        }
        // Without a crash written down, it is the log that says so.
        if let Some(cards) = self.root.layer.as_ref().filter(|l| services::card_refused(l)).map(|l| (services::cards_refused(l), services::card_too_old(l))) {
            self.tell_refused(&cards.0, cards.1, true);
        } else if let Some(said) = not_again {
            let text = fmt(self.t("restart_failed"), &[&said]);
            self.say(text, Kind::Error);
        } else if short {
            let said = self.root.layer.as_ref().and_then(services::last_words).unwrap_or_default();
            let code = code.map_or_else(|| "?".to_owned(), |c| format!("{:#x}", c as u32));
            let text = fmt(
                self.tr(
                    "El juego se cerró nada más abrirse (código {0}).\n\n{1}\n\nEl registro está en logs\\play.log.",
                    "O jogo fechou logo ao abrir (código {0}).\n\n{1}\n\nO registro está em logs\\play.log.",
                    "The game closed as soon as it opened (code {0}).\n\n{1}\n\nIts log is logs\\play.log.",
                ),
                &[&code, &said],
            );
            self.say(text, Kind::Error);
        }
        self.offer_lighter();
    }

    /// The window the launcher hid for the game, back and in front. One the player brought back
    /// meanwhile is left where it is.
    fn come_back(&mut self, ctx: &egui::Context) {
        if !std::mem::take(&mut self.hidden) {
            return;
        }
        animated(true);
        if ctx.input(|i| i.viewport().minimized) == Some(true) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            ctx.request_repaint();
        }
    }

    /// What the player's Discord profile shows for the launcher: LumeGX, unless the player has
    /// turned that off, and nothing while a game runs, which shows itself (`LARP_DISCORD`).
    fn on_discord(&self) -> Option<larp_net::discord::Card> {
        (self.s.on("discord") && !self.game_was_running).then(|| larp_net::discord::Card::launcher(self.t("discord_here")))
    }

    /// The game is over and none runs: the music comes back, if it is on.
    fn music_after_game(&mut self, ctx: &egui::Context) {
        if !self.game_was_running && self.s.on("music") && let Some(audio) = self.audio.as_mut() {
            audio.fade_in_music(2.0);
            ctx.request_repaint();
        }
    }

    /// What F10 changed is taken back; first what another window, which may have started the game, saved.
    fn after_game(&mut self) {
        self.forget_cache();
        // (Where another window or Steam started it.)
        if let Some(layer) = &self.root.layer {
            rdnative::after_run(layer, rdnative::data().as_deref());
        }
        play::take_in_others(&mut self.s, &mut self.on_disk, &self.root.ini());
        play::sync_from_game(&mut self.s, self.root.layer.as_ref());
    }

    /// What [`App::poll`] and a minimized window look at alike.
    fn look_at_game(&mut self, ctx: &egui::Context) {
        // The game ended since the last look? Then its F10 menu's changes are taken back. A game
        // the launcher started says so itself; any other is looked for every GAME_LOOK.
        if let Some(rx) = &self.game_rx {
            let ended = rx.try_recv();
            if !matches!(ended, Err(std::sync::mpsc::TryRecvError::Empty)) {
                self.game_rx = None;
                self.after_game();
                // Another copy, started from elsewhere, may still run.
                self.game_was_running = paths::game_running();
                self.music_after_game(ctx);
                self.game_checked = Some(std::time::Instant::now());
                self.game_ended(ended.ok().flatten(), ctx);
                self.send_logs();
            } else if self.hide_when_up {
                if self.game_started.is_none_or(|t| t.elapsed() >= STAYS_UP) {
                    self.hide_when_up = false;
                    self.hidden = true;
                    // The game is on the screen by now: the window's way down is not shown over it.
                    animated(false);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                }
                ctx.request_repaint_after(std::time::Duration::from_millis(250));
            }
        } else if self.game_checked.is_none_or(|t| t.elapsed() >= GAME_LOOK) {
            self.game_checked = Some(std::time::Instant::now());
            let running = paths::game_running();
            if self.game_was_running && !running {
                self.after_game();
                self.send_logs();
            }
            // A game started from elsewhere: the music makes way for it too.
            if !self.game_was_running && running && let Some(audio) = self.audio.as_mut() {
                audio.fade_out_music(1.5);
            }
            let ended = self.game_was_running && !running;
            self.game_was_running = running;
            if ended {
                self.music_after_game(ctx);
                // The game F10's restart started in place of the one started here.
                if self.hidden || self.game_took_over {
                    self.game_ended(None, ctx);
                }
            }
        }
    }

    /// The cache is another by now: looked at again when it is next shown.
    fn forget_cache(&mut self) {
        self.end_cache_look();
        self.cache = None;
    }

    /// A look under way ends: the drive is the game's from here on. What is known already stays shown.
    fn end_cache_look(&mut self) {
        self.cache_stop.store(true, std::sync::atomic::Ordering::Relaxed);
        self.cache_rx = None;
    }

    /// Has the cache looked at on a thread of its own, once, where a page shows it. That thread is
    /// never waited for: a drive that sleeps holds nobody up. Not while a game starts or runs, which
    /// reads the same drive: [`App::after_game`] asks for a new look.
    fn look_at_cache(&mut self, ctx: &egui::Context) {
        if self.game_rx.is_some() || self.game_was_running {
            if self.cache_rx.is_some() {
                self.end_cache_look();
            }
            return;
        }
        if let Some(rx) = &self.cache_rx {
            match rx.try_recv() {
                Ok(look) => {
                    self.cache_rx = None;
                    self.cache = Some(look.unwrap_or(services::CacheLook { filled: false, size: None, free: None }));
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.cache_rx = None;
                    self.cache = Some(services::CacheLook { filled: true, size: None, free: None });
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        } else if self.cache.is_none() && self.root.layer.is_some() && self.task.is_none() {
            self.cache_stop = Arc::default();
            let (root, stop, wake) = (self.root.clone(), self.cache_stop.clone(), ctx.clone());
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                let _ = tx.send(services::look_at_cache(&root, &stop));
                wake.request_repaint();
            });
            self.cache_rx = Some(rx);
        }
    }

    /// The question before anything of the shader cache goes: the old shaders alone, where there are
    /// any to speak of, or all of them.
    fn ask_clear(&mut self) {
        if paths::game_running() {
            self.say(self.t("m_close_game"), Kind::Warning);
        } else if let Some(old) = self.cache.and_then(|c| c.size).filter(crate::cachesize::Size::has_old) {
            let labels = ["b_clear_old", "b_clear_all", "b_no"].map(|key| self.t(key).to_owned());
            let text = fmt(self.t("m_clear_old"), &[&crate::cachesize::gb(old.old)]);
            self.ask_three(text, Kind::Question, labels, Then::ClearOld, Then::AskClear, Then::Nothing);
        } else {
            self.ask(self.t("m_clear"), Kind::Question, Then::ClearCache);
        }
    }

    fn poll_logs(&mut self) {
        if let Some(rx) = &self.logs_rx
            && let Ok(done) = rx.try_recv()
        {
            self.logs_rx = None;
            let once = support::once(&self.s) == self.logs_session && !self.logs_session.is_empty();
            match done {
                Ok(t) => {
                    self.s.set("logs_sent", t.to_string());
                    if once {
                        self.s.set("logs_once", "");
                    }
                }
                // The yes was for the session before: over, and said.
                Err(true) if once => {
                    self.s.set("logs_once", "");
                    if !self.logs_stop.load(std::sync::atomic::Ordering::Relaxed) {
                        self.say(self.t("m_send_gone"), Kind::Info);
                    }
                }
                // A failed upload is tried again after the next session, quietly; one the player asked for
                // is said to have failed, once, and tried again when the launcher opens. (PLAY stopped it: neither.)
                Err(_) if once && !self.logs_stop.load(std::sync::atomic::Ordering::Relaxed) && !self.s.get("logs_once").ends_with(support::TOLD) => {
                    self.s.set("logs_once", format!("{}{}", self.logs_session, support::TOLD));
                    self.say(self.t("m_send_failed"), Kind::Warning);
                }
                Err(_) => {}
            }
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        self.look_at_game(ctx);
        self.poll_steam(ctx);
        self.poll_zip();
        self.poll_saves();
        self.poll_nv(ctx);
        self.poll_extension(ctx);
        self.poll_extension_look();
        self.poll_logs();
        // While its own game runs the window sleeps: the end of the game wakes it.
        if self.game_rx.is_none() {
            ctx.request_repaint_after(GAME_LOOK);
        }
        if let Some(rx) = &self.hw_rx
            && let Ok(hw) = rx.try_recv()
        {
            // The card was changed for one it does not run on.
            if hw.gpu != "?" && rdnative::tier(&hw.gpu).is_none() {
                self.s.set("rdnative", "off");
            }
            self.hw = Some(hw);
            self.hw_rx = None;
            // Chosen before the card was known, or on another card.
            let host = self.profile_host();
            if let Some(gone) = profiles::settle(&mut self.s, &host) {
                self.write_title_options(&gone);
            }
            if self.reco_pending_first {
                self.reco_pending_first = false;
                self.recommend(true);
            }
        }
        self.offer_driver();
        if let Some(rx) = &self.swaps_rx
            && let Ok(swaps) = rx.try_recv()
        {
            self.swaps = swaps;
            self.swaps_rx = None;
        }
        if let Check::Checking(rx) = &self.check {
            match rx.try_recv() {
                Ok(data) => self.on_catalog(data),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.hub.failures += 1;
                    self.check = Check::Failed(self.tr("Consulta interrumpida", "Consulta interrompida", "Check interrupted").into());
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        } else if self.frames > 3 && self.root.packaged && self.s.on("update_check")
            && self.task.is_none() && !self.game_was_running && self.dialogs.is_empty()
            && self.hub.check_due()
        {
            self.start_check();
        }
        let finished = self.task.as_ref().and_then(|t| match t.done.try_recv(){ Ok(r)=>Some(r),Err(std::sync::mpsc::TryRecvError::Disconnected)=>Some(Err("Update worker stopped".into())),Err(_)=>None });
        if let Some(result) = finished {
            let task = self.task.take();
            match (task.map(|t| t.work), result) {
                (Some(Work::Update(rel)), Ok(_)) => {
                    self.installed(&rel);
                    self.run(Then::Relaunch, ctx);
                }
                // The player's own doing: said where the button was, with nothing to answer.
                (Some(Work::Update(_)), Err(_)) if crate::recovery::cancelled() => self.hub.cancelled = true,
                (Some(Work::Update(_)), Err(e)) => {
                    self.say(fmt(self.t("m_update_bad"), &[&e]), Kind::Warning);
                }
                // Its size on the Status row read again.
                (Some(Work::ClearCache), _) => self.forget_cache(),
                (Some(Work::ClearOld), done) => {
                    self.forget_cache();
                    // As counted, not as it was estimated.
                    if let Ok([files, gb]) = done.as_deref() {
                        self.say(fmt(self.t("m_clear_old_done"), &[files, gb]), Kind::Info);
                    }
                }
                (Some(Work::Deps(_)), Err(e)) => {
                    self.swaps_rx = Self::check_swaps(&self.root);
                    self.extension_not_got(e);
                }
                (Some(Work::Deps(sets)), Ok(_)) if sets.contains(&deps::Set::RdNative) && std::mem::take(&mut self.extension_new) => {
                    self.s.set("rdnative_agreed", "off");
                    self.turn_extension_on();
                }
                (Some(Work::Deps(_)), Ok(lines)) => {
                    self.swaps_rx = Self::check_swaps(&self.root);
                    self.say(fmt(self.t("m_deps_done"), &[&lines.join("
")]), Kind::Info);
                }
                _ => {}
            }
        }
        if let Some((export, rx)) = &self.share_rx
            && let Ok(done) = rx.try_recv()
        {
            let export = *export;
            self.share_rx = None;
            match done {
                // The dialog cancelled.
                None => {}
                Some((file, Ok(note))) if export => {
                    paths::show_in_folder(&file);
                    self.say(note, Kind::Info);
                }
                Some((_, Ok(note))) => {
                    // What the files now hold becomes the launcher's, so that PLAY keeps it.
                    play::take_from_game(&mut self.s, self.root.layer.as_ref(), true);
                    self.say(fmt(self.t("m_imported"), &[&note]), Kind::Info);
                }
                Some((_, Err(None))) => self.say(self.t("m_share_no_game"), Kind::Warning),
                Some((_, Err(Some(e)))) => self.say(fmt(self.t("m_share_failed"), &[&e]), Kind::Warning),
            }
        }
        // Once per launcher start (which covers the start after an update), the game not running.
        if !self.check_started && self.root.layer.is_some() && self.intro_done {
            self.check_started = true;
            if !paths::game_running() {
                self.start_files_check(false);
            }
        }
        if let Some((manual, rx)) = &self.check_rx
            && let Ok(found) = rx.try_recv()
        {
            let manual = *manual;
            self.check_rx = None;
            match found {
                Some(r) if r.verdict == settings_check::Verdict::Ok => {
                    if manual {
                        self.say(self.t("m_chk_ok"), Kind::Info);
                    }
                }
                Some(r) if (manual || settings_check::should_ask(&r, self.s.get("check_seen"))) && !paths::game_running() => {
                    self.ask_check(&r);
                }
                _ => {}
            }
        }
        if let Some((vars, rx)) = &self.check_fix_rx
            && let Ok(done) = rx.try_recv()
        {
            let vars = vars.clone();
            self.check_fix_rx = None;
            match done {
                Ok(()) => {
                    let extra = settings_check::without_variables(self.s.get("extra"), &vars);
                    self.s.set("extra", extra);
                    self.s.set("check_seen", "");
                    // What the files hold now is the launcher's, so that PLAY keeps it.
                    play::sync_from_game(&mut self.s, self.root.layer.as_ref());
                    self.say(self.t("chk_done"), Kind::Info);
                }
                Err(e) => self.say(fmt(self.t("m_share_failed"), &[&e]), Kind::Warning),
            }
        }
        if let Some(rx) = &self.folder_rx
            && let Ok(picked) = rx.try_recv()
        {
            self.folder_rx = None;
            if let Some(p) = picked {
                self.s.set("game_dir", paths::tidy_dir(&p.display().to_string()));
            }
        }
        if self.task.is_some() || matches!(self.check, Check::Checking(_)) || self.hw_rx.is_some() || self.swaps_rx.is_some() || self.folder_rx.is_some() || self.share_rx.is_some() || self.zip_rx.is_some() || self.saves_rx.is_some() || self.nv_rx.is_some() || self.extension_rx.is_some() || self.check_rx.is_some() || self.check_fix_rx.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    fn on_update(&mut self) {
        let Check::New(rel) = &self.check else {
            self.start_check();
            return;
        };
        if !rel.ready { self.page=5;self.hub.jump=true;return; }
        self.begin_update(rel.clone(), false);
    }

    fn keys(&mut self, ctx: &egui::Context) -> bool {
        let mut play = false;
        ctx.input(|i| {
            if i.modifiers.ctrl && !i.modifiers.alt {
                if i.key_pressed(egui::Key::Num7){self.page=7;}
                if i.key_pressed(egui::Key::Num8) {self.page = TROPHIES;}
                if i.key_pressed(egui::Key::Num0) {self.page=6;}
                let keys = [egui::Key::Num1, egui::Key::Num2, egui::Key::Num3, egui::Key::Num4, egui::Key::Num5, egui::Key::Num6];
                for (n, k) in keys.iter().enumerate() {
                    if i.key_pressed(*k) {
                        self.page = n;
                    }
                }
                if i.key_pressed(egui::Key::PageDown) {
                    self.page = [1, 2, 3, 4, 5, 7, 0, TROPHIES, 6, 6][self.page];
                }
                if i.key_pressed(egui::Key::PageUp) {
                    self.page = [6, 0, 1, 2, 3, 4, TROPHIES, 5, 6, 7][self.page];
                }
            } else if i.events.iter().any(is_enter) {
                play = true;
            }
        });
        play && !ctx.egui_wants_keyboard_input() && !egui::Popup::is_any_open(ctx) && self.task.is_none() && self.dialogs.is_empty() && self.folder_rx.is_none()
    }
}

/// Enter pressed, alone. Not one still held down from before: Windows repeats the key, and a held
/// Enter answered each question as it came, the one that ends the running game too.
fn is_enter(e: &egui::Event) -> bool {
    matches!(e, egui::Event::Key { key: egui::Key::Enter, pressed: true, repeat: false, modifiers, .. } if !modifiers.any())
}

/// Whether Enter was pressed ([`is_enter`]); nothing after this sees it, nor its repeats.
fn take_enter(i: &mut egui::InputState) -> bool {
    let pressed = i.events.iter().any(is_enter);
    i.events.retain(|e| !matches!(e, egui::Event::Key { key: egui::Key::Enter, pressed: true, .. }));
    pressed
}

// ---- widgets ----

fn paint_text(ui: &egui::Ui, pos: egui::Pos2, anchor: Align2, s: &str, font: FontId, color: Color32) -> Rect {
    if anchor == Align2::CENTER_CENTER && is_icon_font(&font) && draw_icon(ui.painter(), pos, s, font.size, color) {
        return Rect::from_center_size(pos, vec2(font.size, font.size));
    }
    ui.painter().text(pos, anchor, s, font, color)
}

fn button(ui: &mut egui::Ui, s: &str, primary: bool, min_width: f32, height: f32) -> egui::Response {
    let enabled = ui.is_enabled();
    let (fill, stroke, color) = if primary {
        (if enabled { c::ACCENT } else { c::OFF }, Stroke::NONE, if enabled { c::WHITE } else { c::DIM })
    } else {
        (if enabled { c::FIELD } else { c::FIELD_OFF }, Stroke::new(1.0, c::FIELD_LINE), if enabled { c::TEXT } else { c::DIM })
    };
    let b = egui::Button::new(RichText::new(s).color(color).font(if primary { cond(11.5) } else { body() }))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(if primary { 6 } else { 5 }))
        .min_size(vec2(min_width, height));
    let r = ui.add(b);
    if primary && enabled && r.hovered() {
        ui.painter().rect_filled(r.rect, CornerRadius::same(12), Color32::from_white_alpha(14));
    }
    r
}

/// An information bar (`warn`: the warning's colour and glyph).
fn banner(ui: &mut egui::Ui, s: &str, warn: bool) {
    egui::Frame::new().fill(c::CARD).corner_radius(CornerRadius::same(12)).inner_margin(egui::Margin { left: 44, right: 16, top: 11, bottom: 11 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add(egui::Label::new(RichText::new(s).font(desc()).color(c::BANNER_TEXT)).wrap());
        let r = ui.min_rect();
        let outer = r.expand2(vec2(0.0, 11.0));
        let left = outer.left() - 44.0;
        ui.painter().rect_filled(Rect::from_min_size(pos2(left, outer.top() + 6.0), vec2(3.0, outer.height() - 12.0)), 1.0, if warn { c::WARN } else { c::SUB });
        paint_text(ui, pos2(left + 24.0, outer.center().y), Align2::CENTER_CENTER, if warn { "\u{E7BA}" } else { "\u{E946}" }, icon(11.0), if warn { c::WARN } else { c::SUB });
    });
    ui.add_space(4.0);
}


include!("highlights.rs");
include!("interior.rs");
impl eframe::App for App {
    /// Called before every drawing, and alone where Windows lost the one asked for: the page that
    /// looks at the achievements' file would then sleep until the mouse came by.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // A minimized window is drawn as it comes back, and looks then.
        if self.page == TROPHIES && ctx.input(|i| i.viewport().minimized) != Some(true) {
            ctx.request_repaint_after(TROPHIES_LOOK);
        }
        // Minimized, only this runs: the music makes way for a game started from elsewhere, and one
        // started here is seen to end.
        if ctx.input(|i| i.viewport().minimized) == Some(true) && self.audio.is_some() {
            self.hold_close(ctx);
            self.look_at_game(ctx);
            if self.audio.as_mut().is_some_and(|a| a.tick()) {
                ctx.request_repaint_after(std::time::Duration::from_millis(30));
            } else if self.game_rx.is_none() {
                ctx.request_repaint_after(GAME_LOOK);
            }
        }
        // Minimized, only this runs: a Steam button's work ends, and holds the window, here too.
        if self.trophies.work.is_some() {
            self.hold_close(ctx);
            self.poll_steam(ctx);
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.first_frames(&ctx);
        self.poll(&ctx);
        // The Enter that ends the opening is the opening's: it is not PLAY too.
        let opening = !self.intro_done;
        let enter = self.keys(&ctx) && !opening;
        self.shell(ui,&ctx);
        if let Some(audio) = self.audio.as_mut()
            && audio.tick()
        {
            ctx.request_repaint();
        }
        paint_glows(&ctx);
        self.hold_close(&ctx);
        let first = self.frames > 3 && std::mem::take(&mut self.play_first);
        if first || (enter && self.page!=7 && self.page!=5 && self.root.layer.is_some()) {
            // That Enter is PLAY's: a question PLAY asks is drawn in this same frame, and took it for
            // its Yes before it was ever seen.
            ctx.input_mut(take_enter);
            self.play(&ctx, 0);
        }
        // No question is put to the player over the opening: it waits for the window.
        if self.intro(&ctx) {
            return;
        }
        if let Some(then) = self.show_dialog(&ctx) {
            self.run(then, &ctx);
            ctx.request_repaint();
        }
        let now = ctx.input(|i| i.focused);
        let focused = now && !std::mem::replace(&mut self.focused, now);
        // (Choices that could not be saved are tried again when the player comes back to the window.)
        if self.s != self.saved || (focused && self.unsaved) {
            let _ = self.keep();
        } else if focused {
            // Back to this window: what another one changed meanwhile shows here.
            play::take_in_others(&mut self.s, &mut self.on_disk, &self.root.ini());
            self.saved = self.s.clone();
        }
        self.discord.want(self.on_discord());
    }
}

pub fn window_icon()->egui::IconData {
    let im=image::load_from_memory(include_bytes!("../assets/vista.png")).expect("embedded icon").into_rgba8();
    egui::IconData{width:im.width(),height:im.height(),rgba:im.into_raw()}
}

#[cfg(test)]
mod font_tests {
    use super::*;

    /// Every face names only fonts that were found, whichever of Windows' are missing; and with none of them
    /// (Wine) text of each face is laid out.
    #[test]
    fn a_missing_font_is_not_asked_for() {
        const FILES: [&str; 8] = ["segoeui.ttf", "seguisb.ttf", "segoeuib.ttf", "seguibl.ttf", "impact.ttf", "seguibli.ttf", "segoeuiz.ttf", "segmdl2.ttf"];
        let dir = std::env::temp_dir().join(format!("larp-fonts-{}", std::process::id()));
        for some in 0..1u32 << FILES.len() {
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let there: Vec<_> = (0..FILES.len()).filter(|i| some >> i & 1 != 0).map(|i| FILES[i]).collect();
            there.iter().for_each(|f| std::fs::write(dir.join(f), b"a font").unwrap());
            let faces = faces(&dir);
            for (face, names) in &faces.families {
                assert!(!names.is_empty() && names.iter().all(|n| faces.font_data.contains_key(n)), "{face:?} of {names:?}, with {there:?}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        let ctx = egui::Context::default();
        ctx.set_fonts(faces(&dir));
        let named = ["semibold", "cond", "head", "icons", "poster", "italic"].map(|n| FontFamily::Name(n.into()));
        ctx.run_ui(egui::RawInput::default(), |ui| {
            for face in named.iter().chain([&FontFamily::Proportional]) {
                let text = ui.painter().layout_no_wrap("LumeGX".to_owned(), FontId::new(14.0, face.clone()), Color32::WHITE);
                assert!(text.size().x > 0.0, "{face:?}");
            }
        })
        .textures_delta
        .clear();
    }
}

#[cfg(test)]
mod enter_key {
    use super::*;

    fn app(name: &str) -> (App, egui::Context) {
        let dir = std::env::temp_dir().join(format!("larp-enter-{name}-{}", std::process::id()));
        // (There, or each save is told of as failed.)
        let _ = std::fs::create_dir_all(&dir);
        let ctx = egui::Context::default();
        fonts(&ctx);
        style(&ctx);
        (App::new(Root::at(&dir), Some("en".into()), None), ctx)
    }

    /// A frame at `time` of what `each` draws, with Enter let go and pressed (`Some(false)`) or still
    /// held from an earlier frame (`Some(true)`): egui itself tells a repeat by that.
    pub(super) fn frame<T>(ctx: &egui::Context, time: f64, enter: Option<bool>, mut each: impl FnMut() -> T) -> T {
        let key = |pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        let events = match enter {
            None => vec![],
            Some(true) => vec![key(true)],
            Some(false) => vec![key(false), key(true)],
        };
        let input = egui::RawInput { screen_rect: Some(area(0., 0., 900., 560.)), time: Some(time), events, ..Default::default() };
        let mut out = None;
        ctx.run_ui(input, |_| out = Some(each())).textures_delta.clear();
        out.unwrap()
    }

    #[test]
    fn a_full_card_is_told_of_once_for_each_upscaler_choice() {
        assert!(tells_full("", 100, "fsr quality"));
        assert!(!tells_full("100|fsr quality", 100, "fsr quality"), "the same log");
        assert!(!tells_full("100|fsr quality", 200, "fsr quality"), "declined for this choice");
        assert!(!tells_full("100|fsr quality", 100, "fsr balanced"), "the change, before a new session");
        assert!(tells_full("100|fsr quality", 200, "fsr balanced"));
    }

    /// Only the answer to its warning turns it on.
    #[test]
    fn smoother_frame_generation_is_turned_on_by_the_answer_to_its_warning() {
        let (mut app, ctx) = app("fg-queue");
        app.ask(fmt(app.t("m_fg_queue"), &[app.t("fg_queue_warn")]), Kind::Warning, Then::FgQueue);
        assert!(app.dialogs[0].text.contains("OptiScaler") && app.dialogs[0].text.ends_with("Turn it on?"));
        assert!(!app.s.on("fg_queue"));
        app.run(Then::Nothing, &ctx);
        assert!(!app.s.on("fg_queue"));
        app.run(Then::FgQueue, &ctx);
        assert!(app.s.on("fg_queue"));
    }

    /// The question after a crash: Enter sends nothing, Escape is a no and leaves the ticked box out of account;
    /// a button counts it.
    #[test]
    fn a_hasty_key_sends_no_logs() {
        let (mut app, ctx) = app("crash-ask");
        app.dialogs.clear();
        app.tell_crash("It closed.".into(), false, Some("a session".into()));
        assert!(frame(&ctx, 0., None, || app.show_dialog(&ctx)).is_none());
        assert!(frame(&ctx, 0.2, Some(false), || app.show_dialog(&ctx)).is_none(), "Enter answers nothing");
        app.dialogs[0].ticks[0].2 = true;
        let escape = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        let input = egui::RawInput { screen_rect: Some(area(0., 0., 900., 560.)), time: Some(0.4), events: vec![escape], ..Default::default() };
        let mut then = None;
        ctx.run_ui(input, |_| then = then.take().or_else(|| app.show_dialog(&ctx))).textures_delta.clear();
        assert!(matches!(then, Some(Then::Nothing)) && app.dialogs.is_empty() && app.s.on("crash_ask"));
        app.ticked(Ticked::NeverAsk);
        assert!(!support::asks(&app.s));
    }

    /// Told when nothing else is before the player, once; "do not ask again" holds for that version only.
    #[test]
    fn an_old_driver_is_told_of_once_and_not_in_the_way() {
        let (mut app, ctx) = app("old-driver");
        let found = |version: &str| {
            let driver = system::Driver { card: "AMD Radeon RX 5700 XT".into(), version: version.into(), maker: system::Maker::Amd, date: None };
            Some(drivers::Found::of(driver, false))
        };
        let hw = |version: &str| Hardware { gpu: "AMD Radeon RX 5700 XT".into(), vram_gb: 8., screen_w: 1920, screen_h: 1080, hz: 60, ram_gb: 16., cpu_cores: 8, cpu_threads: 16, card_refused: false, refused: Vec::new(), too_old: None, driver: found(version) };
        (app.hw, app.frames, app.driver_waits) = (Some(hw("24.3.1")), 4, true);
        app.dialogs.clear();
        app.play_first = true;
        app.offer_driver();
        assert!(app.dialogs.is_empty(), "a start from Steam goes first");
        app.play_first = false;
        app.say("another", Kind::Info);
        app.offer_driver();
        assert!(app.dialogs.len() == 1 && app.driver_waits, "one thing at a time");
        app.dialogs.clear();
        // (Not over the game, should it run beside this test.)
        if paths::game_running() {
            return;
        }
        app.offer_driver();
        let labels = &app.dialogs[0].three.as_ref().unwrap().0;
        assert_eq!(labels[..], ["AMD driver page", "Don't tell me again", "Not now"]);
        assert!(app.dialogs[0].text.contains("26.12.1 or newer"));
        let _ = frame(&ctx, 0., Some(false), || app.show_dialog(&ctx));
        assert_eq!(app.dialogs.len(), 1, "an Enter meant for PLAY does not answer it");
        app.dialogs.clear();
        app.driver_waits = true;
        app.offer_driver();
        assert!(app.dialogs.is_empty(), "told already");
        app.run(Then::DriverNever("24.3.1".into()), &ctx);
        assert_eq!(app.s.get("driver_told"), "24.3.1|never");
        for (version, asks) in [("24.3.1", 0), ("26.12.1", 0), ("24.8.1", 1)] {
            (app.hw, app.driver_waits) = (Some(hw(version)), true);
            app.offer_driver();
            assert_eq!(app.dialogs.len(), asks, "{version}");
        }
    }

    #[test]
    fn a_refused_card_is_led_to_its_makers_drivers() {
        let (mut app, ctx) = app("refused");
        let driver = system::Driver { card: "AMD Radeon RX 5700 XT".into(), version: "21.5.2".into(), maker: system::Maker::Amd, date: None };
        app.say_refused(Some(driver), None, true);
        let (labels, mid) = app.dialogs[0].three.as_ref().unwrap();
        assert_eq!(labels[..], ["AMD driver page", "Start anyway", "Close"]);
        assert!(matches!(mid, Then::Play(3)) && matches!(app.dialogs[0].no, Then::Nothing));
        assert!(matches!(frame(&ctx, 0., Some(false), || app.show_dialog(&ctx)), Some(Then::Page(url)) if url.starts_with("https://www.amd.com/")));
        // No driver to blame: the neutral text, with the question before a start only.
        app.say_refused(None, None, false);
        app.say_refused(None, None, true);
        let (before, after) = (&app.dialogs[0], &app.dialogs[1]);
        assert!(before.three.is_none() && before.text.ends_with("Start anyway?") && matches!(before.yes, Then::Play(3)));
        assert!(after.three.is_none() && after.text == app.t("m_card") && matches!(after.yes, Then::Nothing));
        // One that no driver helps: no word of installing one, and the start still the player's.
        app.dialogs.clear();
        app.say_refused(None, Some("AMD FirePro W5100".into()), false);
        app.say_refused(None, Some("AMD FirePro W5100".into()), true);
        let (before, after) = (&app.dialogs[0], &app.dialogs[1]);
        assert!(after.text.contains("too old for the game: AMD FirePro W5100") && !after.text.contains("Install"));
        assert!(before.text == format!("{}\n\nStart anyway?", after.text) && matches!(before.yes, Then::Play(3)) && matches!(after.yes, Then::Nothing));
    }

    #[test]
    fn a_held_enter_answers_nothing_and_none_ends_the_running_game() {
        let (mut app, ctx) = app("held");
        assert!(frame(&ctx, 0., Some(false), || app.keys(&ctx)), "PLAY, and the key stays down");
        app.ask("go on?", Kind::Question, Then::Play(3));
        assert!(frame(&ctx, 0.05, Some(true), || app.show_dialog(&ctx)).is_none(), "a repeat is not an answer");
        assert!(!frame(&ctx, 0.1, Some(true), || app.keys(&ctx)));
        assert!(matches!(frame(&ctx, 0.2, Some(false), || app.show_dialog(&ctx)), Some(Then::Play(3))));
        for then in [Then::EndGame(vec![1]), Then::Reset, Then::FgQueue, Then::ClearCache, Then::CloseAnyway] {
            app.ask("sure?", Kind::Warning, then);
            assert!(frame(&ctx, 1., Some(false), || app.show_dialog(&ctx)).is_none(), "its button only");
            assert_eq!(app.dialogs.len(), 1);
            app.dialogs.clear();
        }
        assert!(frame(&ctx, 2., Some(false), || app.keys(&ctx)), "Enter on a page still plays");
    }

    #[test]
    fn the_enter_that_skips_the_opening_answers_no_question() {
        let (mut app, ctx) = app("opening");
        app.s.set("music", "off");
        // The opening is under way (begun here, so that no sound is started).
        app.intro = Some(0.);
        app.ask("go on?", Kind::Question, Then::Play(3));
        assert!(frame(&ctx, 0.5, None, || app.intro(&ctx)));
        let answered = frame(&ctx, 1., Some(false), || {
            assert!(!app.intro(&ctx), "skipped");
            app.show_dialog(&ctx)
        });
        assert!(answered.is_none() && app.dialogs.len() == 1);
        // Still held down after it.
        assert!(frame(&ctx, 1.5, Some(true), || app.show_dialog(&ctx)).is_none());
    }
}

#[cfg(test)]
mod picker_texts {
    use super::*;

    #[test]
    fn a_crash_message_names_five_damaged_files_and_counts_the_rest() {
        let files: Vec<String> = (1..=16).map(|i| format!("f{i}")).collect();
        assert_eq!(named_files(&files[..2], "and {0} more"), "f1\nf2");
        assert_eq!(named_files(&files[..5], "and {0} more"), "f1\nf2\nf3\nf4\nf5");
        assert_eq!(named_files(&files, "and {0} more"), "f1\nf2\nf3\nf4\nf5\nand 11 more");
    }

    /// Some keys are put together as the list is made (`v_fsr_` and the mode), so a search for them
    /// finds nothing: their texts were once taken out as unused, and the names of the keys showed.
    #[test]
    fn every_choice_of_a_picker_has_its_text() {
        let dir = std::env::temp_dir().join(format!("larp-picker-texts-{}", std::process::id()));
        let mut app = App::new(Root::at(&dir), Some("en".into()), None);
        app.has_rtx = true;
        for lang in [Lang::Es, Lang::En, Lang::Pt, Lang::Fr, Lang::Pl, Lang::Ru, Lang::De, Lang::Tr, Lang::ZhCn, Lang::ZhTw] {
            app.lang = lang;
            for (key, _) in crate::settings::DEFAULTS {
                for label in &app.choices(key).1 {
                    assert!(!label.starts_with("v_") && !label.starts_with("prof_"), "{lang:?} {key}: {label}");
                }
            }
            for value in ["dlss quality", "fsr balanced"] {
                assert_ne!(app.label_of("upscaler", value), value, "{lang:?}");
            }
        }
    }
}

#[cfg(test)]
mod game_watch {
    use super::*;

    #[test]
    fn the_logs_answer_is_kept_and_closes_the_card() {
        let dir = std::env::temp_dir().join(format!("larp-logs-answer-{}", std::process::id()));
        let mut app = App::new(Root::at(&dir), Some("en".into()), None);
        assert!(!support::may_send(&app.s), "off before any answer");
        for yes in [true, false] {
            app.notice = true;
            app.answer_logs(yes);
            assert!(!app.notice);
            // As the next open reads it back.
            let back = Settings::parse(&app.s.text());
            assert!(support::answered(&back));
            assert_eq!(support::may_send(&back), yes);
        }
    }

    /// A folder of the game with one session's log, begun `began` seconds ago, that crashed 5 seconds ago with a panic
    /// whose words name a folder; and the window over it.
    fn crashed(name: &str, began: i64) -> (App, PathBuf) {
        let dir = std::env::temp_dir().join(format!("larp-ask-logs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for sub in ["bin", "logs", "data/7952987A"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let mut app = App::new(Root::at(&dir), Some("en".into()), None);
        app.root.layer = Some(paths::Layer { exe: dir.join("bin").join("larp.exe"), bin: dir.join("bin"), replace: None, home: dir.clone() });
        app.hw = Some(Hardware { gpu: "AMD Radeon RX 5700 XT".into(), vram_gb: 8., screen_w: 1920, screen_h: 1080, hz: 60, ram_gb: 16., cpu_cores: 8, cpu_threads: 16, card_refused: false, refused: Vec::new(), too_old: None, driver: None });
        app.notice = true;
        play_log(&dir, began);
        let now = paths::unix_now();
        std::fs::write(
            dir.join("data").join("7952987A").join("crashes.log"),
            format!("unix time {}, process 1\nlarp: panic on thread main at src\\x.rs:1:1:\n  no file C:\\Users\\Secret Name\\game\\a.rpf\n", now - 5),
        )
        .unwrap();
        (app, dir)
    }

    fn play_log(dir: &std::path::Path, began: i64) {
        // (The day alone would do: a session is told by its first dated line.)
        let t = paths::unix_now() - began;
        let (day, s) = (t.div_euclid(86_400), t.rem_euclid(86_400));
        let z = day + 719_468;
        let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
        let y = yoe + era * 400 + i64::from(m <= 2);
        std::fs::write(dir.join("logs").join("play.log"), format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.000000Z  INFO larp: began\n", s / 3600, s / 60 % 60, s % 60)).unwrap();
    }

    #[test]
    fn a_crash_that_points_to_the_memory_says_how_to_test_it() {
        let (mut app, dir) = crashed("ram", 60);
        let said = |app: &mut App, more: &str| {
            let text = format!("unix time {}, process 1\nlarp: unhandled exception 0xc0000005 at larp.exe+0x1 (read 0x800000008: nothing mapped there)\n{more}", paths::unix_now() - 5);
            std::fs::write(dir.join("data").join("7952987A").join("crashes.log"), text).unwrap();
            app.s.set("crash_seen", "0");
            app.offer_crash();
            app.dialogs.pop_front().unwrap().text
        };
        let faulty = format!("{}1 earlier crashes of this PC at other places show the same damage\n", larp_core::runlog::FAULTY_RAM);
        assert!(said(&mut app, &faulty).contains("Windows Memory Diagnostic"));
        assert!(!said(&mut app, "  that address is an empty pointer with bit 35 set\n").contains("Windows Memory Diagnostic"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What the uploads of this test's window said they are of, by its folder.
    static SENT: std::sync::Mutex<Vec<(PathBuf, String)>> = std::sync::Mutex::new(Vec::new());
    fn takes(layer: &paths::Layer, session: &str, install: &str, reason: support::Reason, about: &support::About, _: &std::sync::atomic::AtomicBool) -> anyhow::Result<()> {
        assert!(support::valid_id(install) && support::session(layer).as_deref() == Some(session));
        SENT.lock().unwrap().push((layer.home.clone(), support::about_text(reason, about)));
        Ok(())
    }
    fn sent(dir: &std::path::Path) -> Vec<String> {
        SENT.lock().unwrap().iter().filter(|(of, _)| of == dir).map(|(_, text)| text.clone()).collect()
    }
    /// The upload under way, if any, at its end.
    fn settle(app: &mut App) -> bool {
        let Some(rx) = app.logs_rx.take() else { return false };
        let done = rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap();
        let (tx, again) = channel();
        tx.send(done).unwrap();
        app.logs_rx = Some(again);
        app.poll_logs();
        true
    }
    fn answers(app: &App) -> [String; 4] {
        ["share_logs", "logs_notice", "logs_once", "crash_ask"].map(|key| app.s.get(key).to_owned())
    }

    /// Automated logs not answered, off, and on; the question never again; and a build that cannot send.
    #[test]
    fn a_crash_is_asked_about_where_automated_logs_are_not_on() {
        let (mut app, dir) = crashed("asked", 600);
        for (share, notice, ask, asked) in [("off", "", "on", true), ("off", "answered", "on", true), ("on", "answered", "on", false), ("off", "answered", "off", false)] {
            app.dialogs.clear();
            app.notice = notice.is_empty();
            for (key, value) in [("share_logs", share), ("logs_notice", notice), ("crash_ask", ask), ("crash_seen", "0")] {
                app.s.set(key, value);
            }
            app.offer_crash();
            assert_eq!(app.dialogs.len(), 1);
            let d = &app.dialogs[0];
            assert_eq!((d.three.is_some(), d.text.contains("Send your LumeGX logs to the team"), d.ticks.len()), (asked, asked, usize::from(asked)), "{share} {notice} {ask}");
            assert!(d.text.contains("closed with an error") && !d.text.contains("GitHub") && !d.text.contains("ZIP"));
            assert!(!(asked && app.notice), "not beside the card on Home");
            app.offer_crash();
            assert_eq!(app.dialogs.len(), 1, "once for each crash");
        }
        // No intake: told, and where the logs can be saved.
        app.dialogs.clear();
        app.s.set("crash_ask", "on");
        app.tell_crash("It closed.".into(), false, None);
        assert!(app.dialogs[0].three.is_none() && app.dialogs[0].ticks.is_empty() && app.dialogs[0].text.contains("Save logs as ZIP"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn each_answer_sends_and_keeps_what_it_says() {
        if paths::game_running() {
            return;
        }
        let ctx = egui::Context::default();
        let s = |v: [&str; 4]| v.map(str::to_owned);
        // No: nothing sent, nothing answered.
        let (mut app, dir) = crashed("no", 600);
        app.logs_send = takes;
        let before = answers(&app);
        app.offer_crash();
        let no = app.dialogs.pop_front().unwrap().no;
        app.run(no, &ctx);
        app.send_logs();
        assert!(app.logs_rx.is_none() && answers(&app) == before);
        // This time: this session, and no answer to the card.
        app.s.set("crash_seen", "0");
        app.offer_crash();
        let once = app.dialogs.pop_front().unwrap().yes;
        app.run(once, &ctx);
        assert!(settle(&mut app));
        assert_eq!(answers(&app), before, "the yes is used up");
        let said = sent(&dir);
        assert!(said.len() == 1 && said[0].contains("Reason: crash") && !said[0].contains("Secret") && !said[0].contains("panic"), "{said:?}");
        app.send_logs();
        play_log(&dir, 1);
        app.s.set("logs_sent", "0");
        app.send_logs();
        assert!(app.logs_rx.is_none(), "neither again nor the next session");
        // Always: as the switch.
        play_log(&dir, 600);
        app.s.set("crash_seen", "0");
        app.offer_crash();
        let always = app.dialogs.pop_front().unwrap().three.unwrap().1;
        app.run(always, &ctx);
        assert_eq!(answers(&app), s(["on", support::ANSWERED, "", "on"]));
        assert!(settle(&mut app) && sent(&dir).len() == 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Another session's log is never sent by a yes to a crash: begun while the question stands, or while the upload
    /// is under way (`support::send` looks again itself).
    #[test]
    fn a_yes_does_not_reach_the_next_session() {
        if paths::game_running() {
            return;
        }
        let ctx = egui::Context::default();
        let (mut app, dir) = crashed("next", 600);
        app.logs_send = takes;
        app.offer_crash();
        let once = app.dialogs.pop_front().unwrap().yes;
        play_log(&dir, 1);
        app.run(once, &ctx);
        assert!(app.logs_rx.is_none() && app.s.get("logs_once").is_empty() && sent(&dir).is_empty());
        assert!(app.dialogs.len() == 1 && app.dialogs[0].text == app.t("m_send_gone"));
        app.dialogs.clear();
        // Between the answer and the zip, as `support::send` says it.
        play_log(&dir, 600);
        app.logs_send = |_, _, _, _, _, _| Err(support::Another.into());
        app.run(Then::SendOnce(support::session(app.root.layer.as_ref().unwrap()).unwrap()), &ctx);
        assert!(settle(&mut app) && app.s.get("logs_once").is_empty());
        assert!(app.dialogs.len() == 1 && app.dialogs[0].text == app.t("m_send_gone"));
        app.send_logs();
        assert!(app.logs_rx.is_none() && app.s.get("logs_sent") == "0", "over, not tried again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One session crashed while the launcher was closed, and a clean one ran after it: told, not asked.
    #[test]
    fn a_crash_before_the_last_session_is_told_only() {
        let (mut app, dir) = crashed("older", 600);
        play_log(&dir, 1);
        app.offer_crash();
        assert!(app.dialogs.len() == 1 && app.dialogs[0].three.is_none() && app.dialogs[0].ticks.is_empty());
        assert!(app.dialogs[0].text.contains("closed with an error") && app.notice, "the card on Home may ask");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_send_is_said_once_and_kept_for_that_session() {
        if paths::game_running() {
            return;
        }
        let ctx = egui::Context::default();
        let (mut app, dir) = crashed("failed", 600);
        app.run(Then::SendOnce(support::session(app.root.layer.as_ref().unwrap()).unwrap()), &ctx);
        assert!(settle(&mut app));
        assert!(app.dialogs.len() == 1 && app.dialogs[0].text == app.t("m_send_failed"));
        app.dialogs.clear();
        // The next start: tried again, not said again.
        app.s = Settings::parse(&app.s.text());
        app.send_logs();
        assert!(settle(&mut app) && app.dialogs.is_empty());
        app.logs_send = takes;
        app.send_logs();
        assert!(settle(&mut app) && sent(&dir).len() == 1 && app.s.get("logs_once").is_empty());
        // Stopped by PLAY: not said; and the new session's log is not sent by that yes.
        app.s.set("logs_sent", "0");
        app.logs_send = |_, _, _, _, _, _| anyhow::bail!("stopped");
        app.run(Then::SendOnce(support::session(app.root.layer.as_ref().unwrap()).unwrap()), &ctx);
        app.logs_stop.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(settle(&mut app) && app.dialogs.is_empty() && !app.s.get("logs_once").is_empty());
        play_log(&dir, 1);
        app.logs_send = takes;
        app.send_logs();
        assert!(app.logs_rx.is_none() && app.s.get("logs_once").is_empty() && sent(&dir).len() == 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn discord_shows_the_launcher_unless_turned_off_and_makes_way_for_the_game() {
        use larp_net::discord::Card;
        let dir = std::env::temp_dir().join(format!("larp-discord-{}", std::process::id()));
        let mut app = App::new(Root::at(&dir), Some("pt".into()), None);
        assert_eq!(app.on_discord(), Some(Card::launcher("No launcher")));
        app.game_was_running = true;
        assert_eq!(app.on_discord(), None, "the game shows itself");
        app.game_was_running = false;
        app.s.set("discord", "off");
        assert_eq!(app.on_discord(), None, "turned off by the player");
    }

    /// What `each` asks of the window, in a frame of one that is `minimized` or not.
    fn asked(ctx: &egui::Context, minimized: bool, each: impl FnOnce()) -> Vec<egui::ViewportCommand> {
        let mut input = egui::RawInput::default();
        input.viewports.entry(egui::ViewportId::ROOT).or_default().minimized = Some(minimized);
        let mut each = Some(each);
        let mut out = ctx.run_ui(input, |_| if let Some(each) = each.take() { each() });
        out.textures_delta.clear();
        // (egui adds some of its own)
        let of_hiding = |c: &egui::ViewportCommand| matches!(c, egui::ViewportCommand::Minimized(_) | egui::ViewportCommand::Focus | egui::ViewportCommand::Close);
        out.viewport_output[&egui::ViewportId::ROOT].commands.iter().filter(|c| of_hiding(c)).cloned().collect()
    }

    #[test]
    fn the_window_hides_for_the_game_and_comes_back_after_it() {
        use egui::ViewportCommand::{Focus, Minimized};
        let dir = std::env::temp_dir().join(format!("larp-hide-{}", std::process::id()));
        let mut app = App::new(Root::at(&dir), Some("en".into()), None);
        let ctx = egui::Context::default();
        let (_game, rx) = channel();
        app.game_rx = Some(rx);
        app.hide_when_up = true;
        app.game_started = Some(std::time::Instant::now());
        assert!(asked(&ctx, false, || app.look_at_game(&ctx)).is_empty(), "it may not have started: its error is said here");
        app.game_started = std::time::Instant::now().checked_sub(STAYS_UP);
        assert_eq!(asked(&ctx, false, || app.look_at_game(&ctx)), [Minimized(true)]);
        assert!(asked(&ctx, true, || app.look_at_game(&ctx)).is_empty(), "once");
        // F10's restart: another game runs in its place.
        app.game_was_running = true;
        assert!(asked(&ctx, true, || app.game_ended(Some(0), &ctx)).is_empty());
        assert!(app.game_took_over, "its end is said too, also with the window left open");
        app.game_was_running = false;
        assert_eq!(asked(&ctx, true, || app.game_ended(Some(0), &ctx)), [Minimized(false), Focus]);
        // Minimized by the player, or brought back by them: left as it is.
        assert!(asked(&ctx, true, || app.game_ended(Some(0), &ctx)).is_empty());
        app.hidden = true;
        assert!(asked(&ctx, false, || app.game_ended(Some(0), &ctx)).is_empty());
        assert!(!app.hidden);
    }

    #[test]
    fn a_game_the_launcher_started_says_when_it_ends() {
        let dir = std::env::temp_dir().join(format!("larp-game-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(Root::at(&dir), Some("en".into()), None);
        let ctx = egui::Context::default();
        // A process standing in for larp.exe, ending at once.
        let game = paths::quiet("cmd").args(["/c", "exit"]).stdin(std::process::Stdio::null()).spawn().unwrap();
        app.watch_game(game, &ctx);
        assert!(app.game_was_running && app.game_rx.is_some());
        let start = std::time::Instant::now();
        while app.game_rx.is_some() && start.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(20));
            app.poll(&ctx);
        }
        assert!(app.game_rx.is_none(), "the end of the game did not reach the window");
        // What runs now is looked at once (a larp.exe started elsewhere may run on this PC).
        assert_eq!(app.game_was_running, paths::game_running());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
include!("vista.rs");
include!("icons.rs");
include!("news.rs");
include!("lab_ui.rs");
include!("center.rs");
include!("trophies.rs");

#[cfg(test)]
mod choice_names {
    use super::*;

    const LISTS: [&str; 26] = [
        "console", "language", "prompts", "window_mode", "resolution", "frame_rate", "upscaler", "fsr_version", "perf_panel", "shader_notice", "dlss_model",
        "sharpening", "frame_generation", "texture_memory", "texture_detail", "stream_budget", "input", "keyboard", "mouse_sens", "audio_lock", "world_lod",
        "draw_scale", "crowd_density", "traffic_density", "recording_threads", "pipeline_wait",
    ];

    fn app(name: &str) -> (App, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("larp-names-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let mut app = App::new(Root::at(&dir), Some("en".into()), None);
        app.root.layer = Some(paths::Layer { exe: dir.join("bin").join("larp.exe"), bin: dir.join("bin"), replace: None, home: dir.clone() });
        (app, dir)
    }

    fn put(dir: &std::path::Path, files: &[&str]) {
        for file in files {
            let file = dir.join("bin").join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            crate::play::write_test_dll(&file);
        }
    }

    /// Only a number with its unit (`50%`, `400 MB`) is its own name; a word, a key or a bare number never is.
    fn is_name(value: &str, label: &str) -> bool {
        let number = |s: &str| s.trim().replace(',', ".").parse::<f64>().is_ok();
        let unit = ["%", " MB"].iter().any(|u| value.strip_suffix(u).is_some_and(number));
        !label.is_empty() && !label.starts_with("v_") && !label.starts_with("prof_") && !number(label) && (label != value || unit)
    }

    /// No list shows a choice by the value it is saved as, in any language, on either kind of card, with everything
    /// there and with nothing there.
    #[test]
    fn every_choice_of_every_list_has_a_name() {
        let (mut app, dir) = app("all");
        for full in [false, true] {
            if full {
                put(&dir, &[
                    "helixsr/helixsr.dll", "helixsr/fg/nvngx_dlssg.dll", "helixsr/fg/helixsr.ini", "xess/libxess.dll", "xess/libxess_fg.dll", "xess/libxell.dll",
                    "helixsr-fsr/amd_fidelityfx_loader_dx12.dll", "helixsr-fsr/amd_fidelityfx_upscaler_dx12.dll", "helixsr-fsr/amd_fidelityfx_upscaler_dx12.amd.dll",
                ]);
            }
            for rtx in [false, true] {
                app.has_rtx = rtx;
                for lang in Lang::ALL {
                    app.lang = lang;
                    for key in LISTS {
                        let (values, labels) = app.make_choices(key);
                        assert!(!values.is_empty(), "{key}");
                        for (value, label) in values.iter().zip(&labels) {
                            assert!(is_name(value, label), "{lang:?} {key}: {value} is shown as {label}");
                        }
                    }
                    // Kept from another card or with its files gone: by name too.
                    let kept = profiles::MODES.iter().flat_map(|m| ["dlss", "fsr", "xess"].map(|up| ("upscaler", format!("{up} {m}"))));
                    let more = ["fsr 3x", "fsr auto 30", "dlss 4x", "xess 3x", "mvfg 1.2x", "mvfg auto 60", play::HELIX_FG].map(|v| ("frame_generation", v.to_owned()));
                    let own = ["dlss 62%", "fsr 62%", "xess 34%"].map(|v| ("upscaler", v.to_owned()));
                    for (key, value) in kept.chain(more).chain(own).chain([("fsr_version", "helix".to_owned()), ("sharpening", "1.25".to_owned()), ("world_lod", "0.5".to_owned()), ("recording_threads", "7".to_owned())]) {
                        assert!(is_name(&value, &app.name_of(key, &value)), "{lang:?} {key}: {value}");
                    }
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// FSR's Auto kept from another card: in the list by its name, with what runs in its place, and never chosen away.
    #[test]
    fn a_kept_fsr_auto_is_in_the_list_on_every_card() {
        let (mut app, dir) = app("fsr-auto");
        put(&dir, &["fsr/amd_fidelityfx_loader_dx12.dll", "fsr/amd_fidelityfx_upscaler_dx12.dll"]);
        app.has_rtx = false;
        app.s.set("upscaler", "fsr quality");
        app.s.set("frame_generation", "fsr auto 40");
        let shown = |app: &App| {
            let (values, labels) = app.make_choices("frame_generation");
            assert_eq!(values.iter().filter(|v| *v == "fsr auto 40").count(), 1);
            (values.iter().filter(|v| v.starts_with("fsr auto ")).count(), labels[values.iter().position(|v| v == "fsr auto 40").unwrap()].clone())
        };
        app.hw = None;
        assert_eq!(shown(&app), (1, "FSR Auto 40".to_owned()), "a card not known yet");
        for (card, offered, label) in [("AMD Radeon RX 5700 XT", 3, "FSR Auto 40"), ("AMD Radeon RX 9070 XT", 1, "FSR Auto 40 (here: FSR 2\u{d7})")] {
            app.hw = Some(Hardware { gpu: card.into(), vram_gb: 8., screen_w: 1920, screen_h: 1080, hz: 60, ram_gb: 16., cpu_cores: 8, cpu_threads: 16, card_refused: false, refused: Vec::new(), too_old: None, driver: None });
            assert_eq!(shown(&app), (offered, label.to_owned()), "{card}");
        }
        assert_eq!(app.s.get("frame_generation"), "fsr auto 40");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn helixsrs_frame_generation_is_offered_with_its_dll_and_pointed_at_without() {
        let (mut app, dir) = app("helix");
        app.has_rtx = false;
        app.s.set("upscaler", "fsr quality");
        let shown = |app: &App| {
            let (values, labels) = app.make_choices("frame_generation");
            values.iter().position(|v| v == play::HELIX_FG).map(|i| labels[i].clone())
        };
        put(&dir, &["fsr/amd_fidelityfx_loader_dx12.dll", "fsr/amd_fidelityfx_upscaler_dx12.dll"]);
        assert_eq!(shown(&app), None, "no HelixSR");
        app.s.set("frame_generation", play::HELIX_FG);
        assert_eq!(shown(&app).as_deref(), Some("HelixSR 2\u{d7} (experimental) (here: Off)"), "a kept one says so");
        app.s.set("frame_generation", "off");
        put(&dir, &["helixsr/helixsr.dll"]);
        assert_eq!(shown(&app).as_deref(), Some("HelixSR 2\u{d7} (experimental): Get it under Game, Status"));
        put(&dir, &["helixsr/fg/nvngx_dlssg.dll", "helixsr/fg/helixsr.ini"]);
        assert_eq!(shown(&app).as_deref(), Some("HelixSR 2\u{d7} (experimental)"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod extension_tests {
    use super::*;

    /// A window on a release folder whose extension is installed, its check being `program`; on an RX 5700 XT.
    fn app(name: &str, program: &str) -> (App, egui::Context, PathBuf) {
        let dir = std::env::temp_dir().join(format!("larp-extension-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("larp.exe"), b"no program").unwrap();
        if !program.is_empty() {
            rdnative::tests::installed_with(&bin, program);
        }
        let ctx = egui::Context::default();
        fonts(&ctx);
        style(&ctx);
        let mut app = App::new(Root::at(&dir), Some("en".into()), Some(4));
        app.highlights = Highlights::default();
        app.hw_rx = None;
        app.reco_pending_first = false;
        app.driver_waits = false;
        app.hw = Some(card("AMD Radeon RX 5700 XT"));
        (app, ctx, dir)
    }

    fn card(gpu: &str) -> Hardware {
        Hardware { gpu: gpu.into(), vram_gb: 8., screen_w: 1920, screen_h: 1080, hz: 60, ram_gb: 16., cpu_cores: 8, cpu_threads: 16, card_refused: false, refused: Vec::new(), too_old: None, driver: None }
    }

    fn wait(app: &mut App, ctx: &egui::Context) {
        assert!(app.extension_rx.is_some());
        while app.extension_rx.is_some() {
            app.poll_extension(ctx);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn shown(app: &mut App, ctx: &egui::Context) -> Vec<String> {
        let mut texts = Vec::new();
        for _ in 0..3 {
            let input = egui::RawInput { screen_rect: Some(area(0., 0., 1200., 4000.)), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.page_tools(ui));
            out.textures_delta.clear();
            texts = out.shapes.into_iter().filter_map(|s| if let egui::Shape::Text(t) = s.shape { Some(t.galley.text().to_owned()) } else { None }).collect();
        }
        texts
    }

    #[test]
    fn it_is_on_only_with_its_caution_accepted_and_its_checks_yes() {
        let (mut app, ctx, dir) = app("on", "cmd");
        // (Refused while a game runs, should one run beside this test.)
        if paths::game_running() {
            return;
        }
        app.s.set("extra", "LARP_BARYCENTRICS=1");
        app.turn_extension_on();
        assert!(app.extension_rx.is_none() && !app.s.on("rdnative"), "nothing is started before the answer");
        let asked = app.dialogs.pop_front().unwrap();
        assert!(asked.text.contains("needs a restart") && asked.text.contains("RX 5000 cards only") && asked.text.contains("RDNative's own go along"));
        app.run(Then::Nothing, &ctx);
        assert!(!app.s.on("rdnative_agreed") && app.extension_rx.is_none());
        app.run(asked.yes, &ctx);
        assert!(!app.s.on("rdnative"), "its check first");
        wait(&mut app, &ctx);
        assert!(app.s.on("rdnative") && !dir.join("bin").join("d3d12.dll").exists());
        let told = app.dialogs.pop_front().unwrap().text;
        assert!(told.contains("on from the next start") && told.contains("LARP_BARYCENTRICS=1"), "{told}");
        // Accepted once: not asked again.
        app.s.set("rdnative", "off");
        app.turn_extension_on();
        assert!(app.dialogs.is_empty());
        wait(&mut app, &ctx);
        assert!(app.s.on("rdnative"));
        // Intel's frame generation is taken back, with the reason.
        app.dialogs.clear();
        app.s.set("frame_generation", "xess 2x");
        app.poll_extension(&ctx);
        assert_eq!(app.s.get("frame_generation"), "off");
        assert!(app.dialogs[0].text.contains("XeSS") && app.dialogs[0].text.contains("lost"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_no_of_its_check_leaves_it_off_and_a_start_is_asked_about() {
        let (mut app, ctx, dir) = app("no", "where");
        if paths::game_running() {
            return;
        }
        app.s.set("rdnative_agreed", "on");
        app.turn_extension_on();
        wait(&mut app, &ctx);
        assert!(!app.s.on("rdnative") && app.dialogs[0].text.contains("cannot be used on this PC now"));
        app.dialogs.clear();
        app.s.set("rdnative", "on");
        app.check_extension(rdnative::Ask::Start);
        wait(&mut app, &ctx);
        assert!(!app.s.on("rdnative") && !dir.join("bin").join("dxgi.dll").exists());
        assert!(app.dialogs[0].text.ends_with("Start the game without it?") && matches!(app.dialogs[0].yes, Then::Play(6)));
        // Another program's file: named, and left alone.
        app.dialogs.clear();
        std::fs::write(dir.join("bin").join("dxgi.dll"), b"ReShade").unwrap();
        app.turn_extension_on();
        wait(&mut app, &ctx);
        assert!(app.dialogs[0].text.contains("dxgi.dll") && dir.join("bin").join("dxgi.dll").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_start_held_up_after_its_check_leaves_no_dll_there() {
        let (mut app, ctx, dir) = app("held", "cmd");
        app.s.set("rdnative_agreed", "on");
        app.s.set("rdnative", "on");
        app.check_extension(rdnative::Ask::Start);
        // Begun while it was checked.
        let (_tx, rx) = channel();
        app.saves_rx = Some((dir.clone(), rx));
        wait(&mut app, &ctx);
        assert!(app.game_started.is_none() && app.s.on("rdnative"));
        assert!(rdnative::DLLS.iter().all(|dll| !dir.join("bin").join(dll).exists()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn its_first_download_leads_to_the_question_and_a_later_one_does_not() {
        let (mut app, ctx, dir) = app("got", "cmd");
        if paths::game_running() {
            return;
        }
        let done = |app: &mut App, new: bool| {
            let (tx, rx) = channel();
            tx.send(Ok(vec!["RDNative 0.9.15".to_owned()])).unwrap();
            app.extension_new = new;
            app.task = Some(Task { work: Work::Deps(vec![deps::Set::RdNative]), progress: Default::default(), done: rx });
            app.poll(&ctx);
            app.dialogs.pop_front().unwrap()
        };
        // (From another folder's settings: the caution all the same.)
        app.s.set("rdnative_agreed", "on");
        let asked = done(&mut app, true);
        assert!(asked.text == app.t("m_rdn_warn") && matches!(asked.yes, Then::ExtensionOn));
        assert!(!app.s.on("rdnative") && app.extension_rx.is_none());
        assert!(done(&mut app, false).text.contains("0.9.15"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Presses what the page Tools shows as `label`, with the mouse.
    fn press(app: &mut App, ctx: &egui::Context, label: &str) {
        let mut frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput { screen_rect: Some(area(0., 0., 1200., 4000.)), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.page_tools(ui));
            out.textures_delta.clear();
            out.shapes.into_iter().find_map(|s| match s.shape {
                egui::Shape::Text(t) if t.galley.text() == label => Some(t.pos + vec2(3., 3.)),
                _ => None,
            })
        };
        frame(Vec::new());
        let at = frame(Vec::new()).unwrap_or_else(|| panic!("{label} is not on the page"));
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(vec![egui::Event::PointerMoved(at)]);
        frame(vec![button(true)]);
        frame(vec![button(false)]);
    }

    /// The folder as a session with it leaves one that was cut short, and Windows' two with what it keeps there.
    fn after_a_session(app: &mut App, dir: &std::path::Path) {
        let bin = dir.join("bin");
        for (key, value) in [("rdnative", "on"), ("rdnative_agreed", "on"), ("rdnative_ran", "5"), ("rdnative_lost", "7"), ("rdnative_looked", "9"), ("rdnative_newest", "v0.9.15")] {
            app.s.set(key, value);
        }
        app.keep().unwrap();
        rdnative::place(&bin).unwrap();
        rdnative::release(&bin);
        for file in ["bin/rdnative-check_dxgi.log", "bin/larp_d3d11.log", "larp_dxgi.log", "logs/rdnative.log", "logs/rdnative-lost.log", "logs/rdnative-check.log", "bin/other_dxgi.log",
            "LOCALAPPDATA/RDNative/state.ini", "LOCALAPPDATA/RDNative/lost.txt", "LOCALAPPDATA/RDNative/cache/a", "LOCALAPPDATA/Other/a", "ProgramData/RDNative/cache/a"] {
            let file = dir.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, b"x").unwrap();
        }
        rdnative::PLACES.set(Some(dir.to_owned()));
    }

    /// Every file and folder under `dir` whose path names it, or a file its Direct3D part writes.
    fn left_of_it(dir: &std::path::Path) -> Vec<String> {
        let (mut all, mut left) = (vec![dir.to_owned()], Vec::new());
        while let Some(at) = all.pop() {
            for e in std::fs::read_dir(at).unwrap().flatten() {
                let name = e.file_name().to_string_lossy().to_ascii_lowercase();
                if name.contains("rdnative") || rdnative::DLLS.contains(&name.as_str()) || name.starts_with("larp_") {
                    left.push(e.path().strip_prefix(dir).unwrap().display().to_string());
                }
                if e.path().is_dir() {
                    all.push(e.path());
                }
            }
        }
        left.sort();
        left
    }

    #[test]
    fn switched_off_the_next_start_is_without_it() {
        let (mut app, ctx, dir) = app("off", "cmd");
        if paths::game_running() {
            return;
        }
        after_a_session(&mut app, &dir);
        // (A program of Windows' in the game's place, under a name of its own: it ends at once.)
        let mut layer = app.root.layer.clone().unwrap();
        layer.exe = layer.bin.join("stand-in.exe");
        let system = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from("C:\\Windows"), PathBuf::from).join("System32");
        std::fs::copy(system.join("where.exe"), &layer.exe).unwrap();
        let set = |app: &App| play::environment(&app.s, &layer, false, "").into_iter().filter(|(k, _)| rdnative::NEEDS.iter().any(|(n, _)| k == n)).count();
        assert_eq!(set(&app), 3);
        press(&mut app, &ctx, "Use RDNative");
        assert!(!app.s.on("rdnative") && app.dialogs.is_empty(), "one press, no question");
        assert_eq!(set(&app), 0);
        play::start(&mut app.s, &layer, play::Go::default()).unwrap().wait().unwrap();
        let log = std::fs::read_to_string(dir.join("logs").join("play.log")).unwrap();
        assert!(log.contains("RDNative (experimental driver): off (0.9.15 is downloaded)"), "{log}");
        assert_eq!(app.s.get("rdnative_ran"), "0");
        let left = left_of_it(&dir.join("bin"));
        assert!(!left.iter().any(|f| f.ends_with(".dll") && !f.starts_with("RDNative")) && !left.iter().any(|f| f.contains("placed") || f.contains("_dxgi")), "{left:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn removed_nothing_of_it_is_left() {
        let (mut app, ctx, dir) = app("removed", "cmd");
        if paths::game_running() {
            return;
        }
        after_a_session(&mut app, &dir);
        press(&mut app, &ctx, "Remove");
        let asked = app.dialogs.pop_front().unwrap();
        assert!(matches!(asked.yes, Then::ExtensionRemove) && left_of_it(&dir).len() > 10, "nothing before the answer");
        app.run(asked.yes, &ctx);
        assert_eq!(app.dialogs.pop_front().unwrap().text, "RDNative is removed.");
        assert_eq!(left_of_it(&dir), Vec::<String>::new());
        assert!(dir.join("bin/other_dxgi.log").exists() && dir.join("LOCALAPPDATA/Other/a").exists(), "others' files stay");
        // Its lines are there as in every launcher.ini, at what a new one has.
        let kept = play::load_settings(&app.root.ini(), None);
        for (key, new) in crate::settings::DEFAULTS.iter().filter(|(k, _)| k.starts_with("rdnative")) {
            assert_eq!(kept.get(key), *new, "{key}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_newer_one_is_only_told_of() {
        let (mut app, ctx, dir) = app("newer", "cmd");
        let found = |app: &mut App, quiet: bool, tag: &str| {
            let (tx, rx) = channel();
            tx.send(Ok(tag.to_owned())).unwrap();
            app.extension_look = Some((quiet, rx));
            app.poll_extension_look();
            assert!(app.task.is_none(), "nothing is fetched");
        };
        app.s.set("rdnative_looked", paths::unix_now().to_string());
        let hint = |app: &App| fmt(app.t("rdn_newer"), &["0.9.16", "0.9.15"]);
        for quiet in [true, false] {
            found(&mut app, quiet, "v0.9.16");
            assert!(app.dialogs.is_empty());
            let texts = shown(&mut app, &ctx);
            assert!(texts.contains(&hint(&app)) && texts.iter().any(|t| t == "Update to 0.9.16"), "{texts:?}");
        }
        found(&mut app, true, "v0.9.15");
        assert!(app.dialogs.is_empty() && !shown(&mut app, &ctx).contains(&hint(&app)));
        found(&mut app, false, "v0.9.15");
        assert!(app.dialogs.pop_front().unwrap().text.contains("0.9.15 is the newest"));
        // Its page asks at most once a day, and never for a player who wants no looking for updates.
        app.look_for_extension(true);
        assert!(app.extension_look.is_none());
        app.s.set("rdnative_looked", "0");
        app.s.set("update_check", "off");
        app.look_for_extension(true);
        assert!(app.extension_look.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_crash_with_it_offers_to_turn_it_off() {
        let (mut app, ctx, dir) = app("crash", "cmd");
        let now = paths::unix_now();
        let title = dir.join("data").join("7952987A");
        std::fs::create_dir_all(&title).unwrap();
        std::fs::write(title.join("crashes.log"), format!("unix time {now}, process 1\nlarp: unhandled exception 0xc0000005\n")).unwrap();
        for (key, value) in [("rdnative", "on"), ("rdnative_agreed", "on"), ("rdnative_ran", &(now - 5).to_string())] {
            app.s.set(key, value);
        }
        let tick = |app: &mut App, n: usize| app.dialogs[0].ticks[n].2 = true;
        app.offer_crash();
        assert_eq!(app.dialogs.len(), 1, "one dialog, not two in a row");
        assert_eq!(app.dialogs[0].ticks[0].0, "Turn off RDNative");
        assert!(app.dialogs[0].text.contains(app.t("rdn_was_on")) && !app.dialogs[0].ticks[0].2);
        // Left as it is: it stays on. (Enter is OK here: there is no log to send.)
        assert!(matches!(enter_key::frame(&ctx, 0.2, Some(false), || app.show_dialog(&ctx)), Some(Then::Nothing)));
        assert!(app.s.on("rdnative"));
        app.s.set("crash_seen", "0");
        app.offer_crash();
        tick(&mut app, 0);
        assert!(enter_key::frame(&ctx, 0.4, Some(false), || app.show_dialog(&ctx)).is_some());
        assert!(!app.s.on("rdnative"));
        // One without it: no such box.
        app.s.set("rdnative", "on");
        app.s.set("rdnative_ran", "0");
        app.s.set("crash_seen", "0");
        app.offer_crash();
        assert!(app.dialogs.pop_front().unwrap().ticks.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn after_a_lost_card_it_is_off_and_asks_for_a_restart() {
        let (mut app, _, dir) = app("lost", "cmd");
        if paths::game_running() {
            return;
        }
        let now = paths::unix_now();
        let title = dir.join("data").join("7952987A");
        std::fs::create_dir_all(&title).unwrap();
        std::fs::write(title.join("crashes.log"), format!("unix time {now}, process 1\nlarp: host GPU failure: device removed\n")).unwrap();
        for (key, value) in [("rdnative", "on"), ("rdnative_agreed", "on")] {
            app.s.set(key, value);
        }
        assert!(!app.offer_extension_loss(), "that run was without it");
        app.s.set("rdnative_ran", (now - 5).to_string());
        assert!(app.offer_extension_loss());
        assert!(!app.s.on("rdnative") && app.dialogs[0].text.contains("Restart your PC"));
        assert!(!app.offer_extension_loss(), "told once");
        app.dialogs.clear();
        app.turn_extension_on();
        assert!(app.extension_rx.is_none() && app.dialogs[0].text.contains("has not been restarted"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn it_is_shown_in_every_language_on_rx_5000_cards_only() {
        for program in ["", "cmd"] {
            let (mut app, ctx, dir) = app("page", program);
            for lang in [Lang::Es, Lang::En, Lang::Pt, Lang::Fr, Lang::Pl, Lang::Ru, Lang::De, Lang::Tr, Lang::ZhCn, Lang::ZhTw] {
                app.lang = lang;
                app.hw = Some(card("AMD Radeon RX 5700 XT"));
                let has = |texts: &[String], app: &App, key: &str| texts.iter().any(|t| t == app.t(key) || *t == app.t(key).to_uppercase());
                let texts = shown(&mut app, &ctx);
                assert!(has(&texts, &app, "rdn_name") && has(&texts, &app, "rdn_tried"), "{lang:?}: {texts:?}");
                assert_eq!(has(&texts, &app, "rdn_use"), !program.is_empty(), "{lang:?}");
                assert!(lang == Lang::En || app.t("m_rdn_warn") != text(Lang::En, "m_rdn_warn"), "{lang:?}");
                app.hw = Some(card("AMD Radeon RX 5600 XT"));
                let texts = shown(&mut app, &ctx);
                assert!(has(&texts, &app, "rdn_untested"), "{lang:?}");
                app.hw = Some(card("AMD Radeon RX 6700 XT"));
                assert!(!has(&shown(&mut app, &ctx), &app, "rdn_name"), "{lang:?}");
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
