//! The window: the bar along the top (the pages, the search), the side panel (the preset, the pinned
//! settings, this PC, the language), the pages, the bar along the bottom (PLAY and the light beside
//! it), and the work behind them (the update check, the downloads, the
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
use crate::{deps, lab, paint, play, profiles, rdnative, services, settings_check, sky, support};

/// The menus' two looks: light by day, and the dark one of black and burnt orange (Ember, before
/// they followed the sky). Which one is each thread's own, as only the window's thread paints, and
/// changes within a picture: the bars stay dark over a light page (see `sky_ui.rs`).
mod ui_colors {
    use eframe::egui::Color32;
    use std::cell::Cell;

    thread_local! {
        static LIGHT: Cell<bool> = const { Cell::new(false) };
    }

    pub fn light() -> bool {
        LIGHT.get()
    }

    pub fn set_light(on: bool) {
        LIGHT.set(on);
    }

    thread_local! {
        static DAY: Cell<f32> = const { Cell::new(0.) };
    }
    /// How far the glass under what is drawn now has gone to the sky's color, 0 to 1: a page's by day. The
    /// bars, the side panel and what opens over a page keep 0.
    pub fn day() -> f32 {
        DAY.get()
    }
    pub fn set_day(day: f32) {
        DAY.set(day);
    }
    /// Words are a little brighter by day, as the glass under them is: each color of words, and what it is at
    /// full day. (The theme's own keep as much of it as can be read there, 4 to 1: not white.)
    fn by_day(name: &str, color: Color32) -> Color32 {
        let day = DAY.get();
        if day <= 0. || light() {
            return color;
        }
        let (r, g, b) = match name {
            "INK" | "TEXT" => (255, 255, 255),
            "SUB" | "BANNER_TEXT" => (248, 246, 251),
            "DIM" => (241, 238, 244),
            "CORAL" | "FOCUS" if OF_THEME.get() == 1 => (0xe1, 0xc7, 0xff),
            "CORAL" | "FOCUS" if OF_THEME.get() == 2 => (0x97, 0xda, 0xff),
            "HEAD" if OF_THEME.get() == 1 => (0xde, 0xc8, 0xff),
            "HEAD" if OF_THEME.get() == 2 => (0xa9, 0xdc, 0xff),
            "PEACH" if OF_THEME.get() == 1 => (0xf6, 0xf0, 0xff),
            "PEACH" if OF_THEME.get() == 2 => (0xf0, 0xfa, 0xff),
            "CORAL" | "FOCUS" => (0xff, 0xc5, 0xb0),
            "HEAD" => (0xff, 0xc5, 0xad),
            "PEACH" => (255, 240, 237),
            "GOLD" => (255, 232, 205),
            "GOOD" => (196, 255, 234),
            "WARN" => (255, 236, 190),
            "BAD" => (255, 218, 208),
            _ => return color,
        };
        color.lerp_to_gamma(Color32::from_rgb(r, g, b), day)
    }

    thread_local! {
        static OF_THEME: Cell<u8> = const { Cell::new(0) };
    }
    /// The theme whose accents the menus have: 0 the launcher's own orange, 1 Cyber noir's violet, where its pink and its cyan meet, 2 Icy's
    /// blue; its headings are a paler shade of the same. What carries a meaning keeps its color in each: the PC check's
    /// ratings, the green of what is ready, the gold of an update, and the red of what went wrong.
    pub fn set_accent(theme: u8) {
        OF_THEME.set(theme.min(2));
    }
    thread_local! {
        static WAS: Cell<(u8, f32)> = const { Cell::new((0, 0.)) };
    }
    /// The accent on its way from another theme's: `left` of that one still shows, 1 down to 0, as the picture
    /// behind the menus goes from one theme's to the other's.
    pub fn set_accent_from(was: u8, left: f32) {
        WAS.set((was.min(2), left.clamp(0., 1.)));
    }
    /// `color` in the theme, or between the theme before and this one while the accent is on its way.
    fn across(color: impl Fn() -> Color32) -> Color32 {
        let (was, left) = WAS.get();
        let to = color();
        if left <= 0. || was == OF_THEME.get() {
            return to;
        }
        let theme = OF_THEME.replace(was);
        let from = color();
        OF_THEME.set(theme);
        to.lerp_to_gamma(from, left)
    }
    /// An orange of the launcher's own in the theme's accent: the same lightness and strength, at the theme's hue.
    pub fn tint(color: Color32) -> Color32 {
        across(|| tint_of(OF_THEME.get(), color))
    }
    /// [`tint`] in the accent of `theme`.
    pub fn tint_of(theme: u8, color: Color32) -> Color32 {
        let hue = match theme {
            1 => 267.,
            2 => 201.,
            _ => return color,
        };
        let [r, g, b] = [color.r(), color.g(), color.b()].map(|v| f32::from(v) / 255.);
        let (most, least) = (r.max(g).max(b), r.min(g).min(b));
        let (light, chroma) = ((most + least) / 2., most - least);
        let x = chroma * (1. - ((hue / 60f32) % 2. - 1.).abs());
        let (r, g, b) = match (hue / 60.) as u32 {
            0 => (chroma, x, 0.),
            1 => (x, chroma, 0.),
            2 => (0., chroma, x),
            3 => (0., x, chroma),
            4 => (x, 0., chroma),
            _ => (chroma, 0., x),
        };
        let m = light - chroma / 2.;
        let [r, g, b] = [r, g, b].map(|v| ((v + m).clamp(0., 1.) * 255. + 0.5) as u8);
        Color32::from_rgba_premultiplied(r, g, b, color.a())
    }
    /// The two colors of `theme`'s own name where it is the chosen one: from the first letter to the last.
    pub fn name_of(theme: u8) -> [Color32; 2] {
        let two = match theme {
            1 => [(0x66, 0xdc, 0xf7), (0xff, 0x5a, 0x97)],
            2 => [(0xb4, 0xff, 0xf0), (0x4f, 0xb4, 0xff)],
            _ => [(0xff, 0xc3, 0x6b), (0xff, 0x4f, 0x7d)],
        };
        // (Brighter by day, as the other words.)
        two.map(|(r, g, b)| Color32::from_rgb(r, g, b).lerp_to_gamma(Color32::WHITE, 0.5 * DAY.get()))
    }
    /// A named color in the theme: the accent as the theme's designer chose it, headings a paler shade of it, the
    /// other oranges turned to its hue.
    fn themed(name: &str, color: Color32) -> Color32 {
        let theme = OF_THEME.get();
        if theme == 0 || light() {
            return color;
        }
        match name {
            "HEAD" => [Color32::from_rgb(0xd3, 0xb4, 0xff), Color32::from_rgb(0xa9, 0xdc, 0xff)][usize::from(theme) - 1],
            "CORAL" => [Color32::from_rgb(0xb0, 0x6c, 0xff), Color32::from_rgb(0x5a, 0xc5, 0xff)][usize::from(theme) - 1],
            "PEACH" | "FOCUS" | "ACCENT" | "ACCENT_HOVER" | "GLOW" | "FIELD_DOWN" => tint(color),
            _ => color,
        }
    }

    pub const WHITE: Color32 = Color32::WHITE;

    /// A hairline, an outline, or what the pointer lights up, `a` of 255 strong: white on the dark
    /// glass, ink on the pale one, where it takes about twice as much to be seen as well.
    pub fn haze(a: u8) -> Color32 {
        if light() { Color32::from_rgba_unmultiplied(23, 20, 28, (f32::from(a) * 1.9).min(255.) as u8) } else { Color32::from_white_alpha(a) }
    }
    /// A color of the dark look as words or thin lines in it can be read: as it is on the dark glass, and on
    /// the pale one darker, of the same hue, until it stands out 5 to 1 from the glass at its darkest.
    pub fn deep(color: Color32) -> Color32 {
        if !light() {
            // (And by day paler, as the other words are.)
            return color.lerp_to_gamma(Color32::WHITE, 0.62 * DAY.get());
        }
        const GLASS: f32 = 0.62;
        let mut k = 1.;
        while k > 0.1 && (GLASS + 0.05) / (bright(scaled(color, k)) + 0.05) < 5. {
            k -= 0.02;
        }
        scaled(color, k)
    }
    fn scaled(color: Color32, k: f32) -> Color32 {
        let [r, g, b] = [color.r(), color.g(), color.b()].map(|v| (f32::from(v) * k) as u8);
        Color32::from_rgb(r, g, b)
    }
    /// How bright a color is seen, 0 to 1.
    pub fn bright(color: Color32) -> f32 {
        let [r, g, b] = [color.r(), color.g(), color.b()].map(|v| {
            let v = f32::from(v) / 255.;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }
    /// The ground of a quiet button: a little lighter than the glass on the dark one, near white on the pale one.
    pub fn raised(a: u8) -> Color32 {
        if light() { Color32::from_white_alpha((150. + f32::from(a) * 2.).min(255.) as u8) } else { Color32::from_white_alpha(a) }
    }
    /// The ground of a box to write in or choose from, set into the glass.
    pub fn well(a: u8) -> Color32 {
        if light() { Color32::from_white_alpha(150) } else { Color32::from_black_alpha(a) }
    }

    macro_rules! looks {
        ($($name:ident: $light:tt, $dark:tt;)*) => {$(
            #[allow(non_snake_case)]
            pub fn $name() -> Color32 {
                let (r, g, b) = if light() { $light } else { $dark };
                across(|| by_day(stringify!($name), themed(stringify!($name), Color32::from_rgb(r, g, b))))
            }
        )*};
    }
    looks! {
        BASE: (238, 234, 241), (16, 16, 18);
        PAGE: (246, 243, 248), (12, 12, 14);
        CARD: (252, 249, 253), (27, 27, 30);
        CARD_LINE: (205, 199, 211), (48, 48, 52);
        FIELD: (255, 255, 255), (40, 40, 44);
        FIELD_HOVER: (255, 238, 230), (57, 57, 62);
        FIELD_DOWN: (255, 216, 198), (67, 43, 35);
        FIELD_LINE: (178, 170, 186), (69, 69, 75);
        FIELD_OFF: (228, 224, 232), (23, 23, 26);
        // What opens over the page stands on this, and the boxes to write in there on that.
        POP: (243, 240, 246), (17, 17, 19);
        INPUT: (255, 255, 255), (11, 11, 13);
        // The strongest words, and a group's heading; and those on what is filled with `CORAL`.
        INK: (23, 20, 28), (255, 255, 255);
        HEAD: (122, 40, 6), (255, 183, 154);
        PEACH: (160, 52, 14), (255, 173, 140);
        ON_CORAL: (255, 255, 255), (37, 18, 25);
        TEXT: (23, 20, 28), (246, 245, 243);
        SUB: (65, 60, 73), (194, 193, 196);
        DIM: (84, 78, 93), (160, 159, 164);
        LINE: (186, 180, 193), (48, 48, 52);
        ACCENT: (176, 60, 18), (198, 57, 29);
        ACCENT_HOVER: (202, 74, 28), (234, 74, 35);
        OFF: (132, 124, 140), (71, 71, 76);
        FOCUS: (176, 60, 18), (255, 137, 90);
        GOOD: (14, 102, 64), (86, 224, 176);
        WARN: (128, 76, 0), (255, 190, 70);
        BAD: (176, 24, 36), (255, 115, 90);
        BANNER_TEXT: (65, 60, 73), (214, 214, 216);
        CORAL: (170, 57, 17), (255, 126, 80);
        GOLD: (128, 76, 0), (255, 178, 98);
        GLOW: (255, 150, 110), (255, 99, 55);
    }
}
use ui_colors as c;

/// Point sizes of `launcher.ps1` as pixels at 96 DPI (egui scales by the screen's own).
fn pt(points: f32) -> f32 {
    points * 96.0 / 72.0
}
/// The words' sizes are those the window was drawn with, a little larger (to the half point, where they stay sharp),
/// and one point on top. The sizes in the code stay the first ones.
fn larger(size: f32) -> f32 {
    (size * 1.08 * 2.).round() / 2. + 1.
}
fn body() -> FontId {
    FontId::new(larger(14.0), FontFamily::Proportional)
}
fn desc() -> FontId {
    FontId::new(larger(12.7), FontFamily::Proportional)
}
fn small() -> FontId {
    FontId::new(larger(pt(8.25)), FontFamily::Proportional)
}
fn strong() -> FontId {
    FontId::new(larger(pt(9.0)), FontFamily::Name("semibold".into()))
}
fn cond(points: f32) -> FontId {
    FontId::new(pt(points) + 1., FontFamily::Name("cond".into()))
}
fn head_font(points: f32) -> FontId {
    FontId::new(pt(points) + 1., FontFamily::Name("head".into()))
}
fn icon(points: f32) -> FontId {
    FontId::new(pt(points), FontFamily::Name("icons".into()))
}

pub use crate::letters::{fonts, language_fonts};
use crate::letters::capitals;

/// The window's colours on egui's widgets (text fields, lists, scroll bars).
pub fn style(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(dress);
}

/// [`style`] for one part of the window, in the look in use (`c::light`).
fn dress(s: &mut egui::Style) {
    {
        let v = &mut s.visuals;
        *v = if c::light() { egui::Visuals::light() } else { egui::Visuals::dark() };
        v.widgets.open.fg_stroke=Stroke::new(1.0,c::INK());

        v.panel_fill = c::PAGE();
        v.window_fill = c::CARD();
        v.extreme_bg_color = c::FIELD();
        v.override_text_color = Some(c::TEXT());
        v.hyperlink_color = c::CORAL();
        // The one chosen in a list is tinted, not filled: its words stay easy to read. In the
        // colour of every other choice made, not the pink of the first drafts.
        v.selection.bg_fill = c::CORAL().lerp_to_gamma(c::CARD(), 0.66);
        v.selection.stroke = Stroke::new(1.0, c::INK());
        v.widgets.inactive.weak_bg_fill = c::FIELD();
        v.widgets.inactive.bg_fill = c::FIELD();
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, c::FIELD_LINE());
        v.widgets.inactive.corner_radius = CornerRadius::same(10);
        v.widgets.hovered.weak_bg_fill = c::FIELD_HOVER();
        v.widgets.hovered.bg_fill = c::FIELD_HOVER();
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, c::FIELD_LINE());
        v.widgets.hovered.corner_radius = CornerRadius::same(10);
        v.widgets.active.weak_bg_fill = c::FIELD_DOWN();
        v.widgets.active.bg_fill = c::FIELD_DOWN();
        v.widgets.active.bg_stroke = Stroke::new(1.0, c::FOCUS());
        v.widgets.active.corner_radius = CornerRadius::same(10);
        v.widgets.open.weak_bg_fill = c::FIELD();
        v.widgets.open.bg_stroke = Stroke::new(1.0, c::FOCUS());
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, c::CARD_LINE());
        // What is said under the pointer keeps to a narrow box: it does not lie over its neighbours.
        s.spacing.tooltip_width = 400.0;
        // And it waits for the pointer to rest: one that only passes over a card opens nothing.
        s.interaction.tooltip_delay = RESTS_FOR;
        s.interaction.show_tooltips_only_when_still = true;
        // Words are read, not marked: what can be copied has a button for it.
        s.interaction.selectable_labels = false;
        s.spacing.item_spacing = vec2(8.0, 5.0);
        s.spacing.button_padding = vec2(12.0, 6.0);
        s.spacing.interact_size = vec2(40.0, 32.0);
        s.text_styles.insert(egui::TextStyle::Body, body());
        s.text_styles.insert(egui::TextStyle::Button, body());
        s.text_styles.insert(egui::TextStyle::Small, small());
    }
}

/// How long the pointer rests on something before what it has to say shows, in seconds.
const RESTS_FOR: f32 = 0.45;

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

/// Whether Windows draws its own frame round this window: its shadow, and the line it keeps
/// along the top for it. They go round all of what Windows gave the window: a rounded one,
/// which stands inside a margin with a shadow of its own, has neither.
/// The launcher's window, once [`system_frame`] has seen it.
static WINDOW: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// A rounded window is its own frame. Windows draws one, a shadow or its old title bar and
/// border, for any window whose style says it has a title and a border to size by, as the
/// windowing library's does under its own drawing. So while the window is rounded that part of
/// its style is taken away, and kept away whoever sets the style again; it is still moved and
/// sized by the launcher's own edges. False where the window is not on the screen yet: asked
/// again with the next picture.
fn system_frame(on: bool) -> bool {
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::Relaxed};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{CallWindowProcW, WM_EXITSIZEMOVE, WM_ENTERSIZEMOVE, PostMessageW, EnumThreadWindows, GWL_STYLE, GWLP_WNDPROC, GetWindowLongPtrW, GetWindowRect, IsWindowVisible, STYLESTRUCT, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, WM_NCACTIVATE, WM_NCCALCSIZE, WM_NCLBUTTONDOWN, WM_NCPAINT, WM_STYLECHANGING, WS_CAPTION, WS_THICKFRAME};
    const FRAME: u32 = WS_CAPTION | WS_THICKFRAME;
    /// No frame of Windows' own now; and what answered the window's messages before `answer`.
    static BARE: AtomicBool = AtomicBool::new(false);
    static BEFORE: AtomicIsize = AtomicIsize::new(0);
    /// The window is being dragged or sized: Windows does that only for one with a frame.
    static SIZING: AtomicBool = AtomicBool::new(false);
    /// Windows did start to move or size it, since it was last taken hold of.
    static MOVED: AtomicBool = AtomicBool::new(false);
    unsafe extern "system" fn answer(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        use windows_sys::Win32::Graphics::Dwm::{DWMNCRP_DISABLED, DWMNCRP_USEWINDOWSTYLE, DWMWA_NCRENDERING_POLICY, DwmSetWindowAttribute};
        const DRAW_CAPTION: u32 = 0x00AE;
        const DRAW_FRAME: u32 = 0x00AF;
        // SAFETY: what answered this window before, taken as it was put in its place.
        let before = |msg, w, l| unsafe { CallWindowProcW(std::mem::transmute::<isize, windows_sys::Win32::UI::WindowsAndMessaging::WNDPROC>(BEFORE.load(Relaxed)), hwnd, msg, w, l) };
        if msg == WM_ENTERSIZEMOVE {
            MOVED.store(true, Relaxed);
        }
        // Taken hold of, and Windows moved nothing (a window that fills the screen, say): the windowing library
        // waits for the move's end before it asks for another, so it is told of one. Without this the window
        // could not be moved or sized again until the launcher was started anew.
        let held = msg == WM_NCLBUTTONDOWN && (w == 2 || (10..=17).contains(&w));
        if held {
            MOVED.store(false, Relaxed);
        }
        let let_go = || {
            if held && !MOVED.load(Relaxed) {
                // SAFETY: the launcher's own window; a message without anything pointed to.
                unsafe { PostMessageW(hwnd, WM_EXITSIZEMOVE, 0, 0) };
            }
        };
        if !BARE.load(Relaxed) {
            let done = before(msg, w, l);
            let_go();
            return done;
        }
        match msg {
            // All of the window is its own to draw in, and Windows draws nothing round it.
            WM_NCCALCSIZE | WM_NCPAINT | DRAW_CAPTION | DRAW_FRAME => 0,
            // Taken as usual, without a frame drawn again.
            WM_NCACTIVATE => before(msg, w, -1),
            // A style set again comes without the frame.
            WM_STYLECHANGING if w as i32 == GWL_STYLE && l != 0 && !SIZING.load(Relaxed) => {
                // SAFETY: with this message Windows gives the styles, to be changed in place.
                unsafe { (*(l as *mut STYLESTRUCT)).styleNew &= !FRAME };
                before(msg, w, l)
            }
            // The window taken hold of, to move it (2) or by an edge or corner (10 to 17):
            // the frame is there while it is dragged, undrawn, and gone again when it is let go.
            WM_NCLBUTTONDOWN if w == 2 || (10..=17).contains(&w) => {
                SIZING.store(true, Relaxed);
                // SAFETY: the launcher's own window; an attribute of four bytes.
                unsafe {
                    let off: i32 = DWMNCRP_DISABLED;
                    DwmSetWindowAttribute(hwnd, DWMWA_NCRENDERING_POLICY as u32, (&raw const off).cast(), 4);
                    SetWindowLongPtrW(hwnd, GWL_STYLE, (GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 | FRAME) as isize);
                }
                let done = before(msg, w, l);
                SIZING.store(false, Relaxed);
                // SAFETY: as above.
                unsafe {
                    SetWindowLongPtrW(hwnd, GWL_STYLE, (GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & !FRAME) as isize);
                    let usual: i32 = DWMNCRP_USEWINDOWSTYLE;
                    DwmSetWindowAttribute(hwnd, DWMWA_NCRENDERING_POLICY as u32, (&raw const usual).cast(), 4);
                    SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                }
                let_go();
                done
            }
            _ => before(msg, w, l),
        }
    }
    /// The launcher's window among this thread's: the largest that is seen.
    unsafe extern "system" fn each(hwnd: HWND, best: LPARAM) -> windows_sys::core::BOOL {
        // SAFETY: a window of this thread; `best` is `system_frame`'s own pair, alive through the call.
        unsafe {
            let best = &mut *(best as *mut (isize, i64));
            let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            if IsWindowVisible(hwnd) != 0 && GetWindowRect(hwnd, &raw mut r) != 0 {
                let size = i64::from(r.right - r.left) * i64::from(r.bottom - r.top);
                // Before the launcher's own is shown, only a small one of the windowing
                // library's is seen: never that one.
                if r.right - r.left >= 300 && r.bottom - r.top >= 200 && size > best.1 {
                    *best = (hwnd as isize, size);
                }
            }
        }
        1
    }
    let mut best: (isize, i64) = (WINDOW.load(Relaxed), i64::MAX);
    if best.0 == 0 {
        best.1 = 0;
        // SAFETY: the windows of this thread, each given to `each`.
        unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(each), (&raw mut best) as LPARAM) };
    }
    if best.0 == 0 {
        return false;
    }
    let hwnd = best.0 as HWND;
    BARE.store(!on, Relaxed);
    // SAFETY: the launcher's own window.
    unsafe {
        if BEFORE.load(Relaxed) == 0 {
            BEFORE.store(SetWindowLongPtrW(hwnd, GWLP_WNDPROC, answer as *const () as isize), Relaxed);
        }
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let wanted = if on { style | FRAME } else { style & !FRAME };
        if wanted != style {
            SetWindowLongPtrW(hwnd, GWL_STYLE, wanted as isize);
        }
        // Its frame is worked out again.
        SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
    WINDOW.store(best.0, Relaxed);
    true
}

/// Gives Windows back the memory the launcher does not use at this moment (a game is running).
fn trim_memory() {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
    // SAFETY: this process; both sizes at their greatest ask for it to be emptied.
    unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) };
}

/// The launcher's argument as an update opens it again.
pub const UPDATED: &str = "--updated";
/// What an update's work says where the launcher's own file stayed as it was.
const SAME_LAUNCHER: &str = "same launcher";
/// How long the launcher says that it restarts before it does.
const RESTARTS_IN: std::time::Duration = std::time::Duration::from_secs(5);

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

/// The light around the game folder's box (see [`App::beckon_folder`]), in the window's seconds.
#[derive(Clone, Copy)]
struct Beckon {
    since: f64,
    /// The folder's window was opened.
    opened: bool,
    /// That window is gone: the light goes out from here.
    leaving: Option<f64>,
}

/// What keeps the game from starting (see [`App::lacking`]).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Lack {
    Layer,
    /// The game's folder: none chosen, or no whole game in it.
    Folder(GameExe),
    Agility,
}

/// What is needed before the first start, in the order it is told in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum First {
    Folder,
    Layer,
    Dlls,
    /// Not needed: DLSS via HelixSR, on a card without NVIDIA's own.
    Helix,
    /// Not needed: HelixSR's heavier networks, FSR 4.1 and Preset K.
    Stronger,
    /// Not needed: RDNative, on a card it is for. It is fetched, and then asks before it is turned on.
    Native,
}

/// A step as the list says it: what is missing, what more there is to say of it, and its button, where it can be pressed yet;
/// or, once it is `done`, that it is.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
struct FirstRow {
    what: String,
    more: String,
    button: &'static str,
    can: bool,
    done: &'static str,
    /// Not needed: its name is less bright.
    optional: bool,
}

/// Results shared by the pages, the footer and the search menus. Only display
/// code uses this snapshot. PLAY and the installers recheck the actual files.
struct DisplayFiles {
    checked: std::time::Instant,
    bin: Option<PathBuf>,
    dir: String,
    game: GameExe,
    agility: bool,
    fsr: bool,
    dlss: bool,
    xess_sr: bool,
    xess_fg: bool,
    helix: Option<PathBuf>,
    helix_k: Option<PathBuf>,
    helix_fsr: Option<PathBuf>,
    helix_fsr_full: Option<PathBuf>,
    helix_fg: bool,
    rdnative: Option<rdnative::Installed>,
    other_dxgi: Option<&'static str>,
}

/// What an answer leads to.
enum Then {
    LabProgress(Box<lab::progress::Plan>),
    ShowCenter(Vec<Release>),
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
    /// Windows' Task Manager; the game's folder chosen; LumeGX's missing files asked about; the choices written again.
    TaskManager,
    /// MFG Unlocker off by the launcher's own variable, which goes before the game's menu; then PLAY goes on.
    MfgOff,
    /// The PC check, open at the page file.
    PageFile,
    PickFolder,
    Repair,
    Keep,
    /// A folder shown in Windows' own window.
    Open(String),
    /// A file shown in its folder there, selected.
    Show(String),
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
/// `told` (`time|choice,choice`): not the same log again, nor a choice it was told of before.
fn tells_full(told: &str, when: i64, now: &str) -> bool {
    told.split_once('|').is_none_or(|(t, choices)| choices.split(',').all(|c| c != now) && t.parse::<i64>().unwrap_or(0) < when)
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
    /// Its buttons by what they do, in place of Yes and No ([`App::answers`]).
    labels: Option<(String, Option<String>)>,
    /// Its first button does what cannot be taken back: a press beside it does not put it away.
    danger: bool,
    /// The page and the row whose press led to it: it stands beside that.
    from: Option<(usize, Rect)>,
    /// Asked from a row of a menu: that menu stays open, and this stands beside it.
    over: Option<(Pop, Rect)>,
    /// Boxes to tick above the buttons: they count with an answer, not with Escape.
    ticks: Vec<(String, Ticked, bool)>,
    /// The whole of it, where the question is put in short: the word that shows it, and its text.
    more: Option<(String, String)>,
}

/// [`support::send`].
type SendLogs = fn(&paths::Layer, &str, &str, support::Reason, &support::About, &std::sync::atomic::AtomicBool) -> anyhow::Result<support::Sent>;

type SharedSettingsResult = Option<(PathBuf, Result<String, Option<String>>)>;
pub struct App {
    quick: Quick,
    deck: deck::Deck,
    highlights: Highlights,
    hub: Hub,
    news: News,
    trophies: Trophies,
    /// Started by Steam's shortcut, and something was in the way of the game: PLAY is pressed
    /// once the window is there, so that it says what.
    pub play_first: bool,
    /// The opening: when it began (set at the first frame), and whether it is over.
    intro: Option<f64>,
    /// The coast behind Home, made when Home is first shown. `Some(None)`: it did not load.
    hero: Option<Option<lumegx_hero::HeroScene>>,
    /// The time of day: which scene shows, and the menus' look with it (`sky_ui.rs`).
    sky: Sky,
    intro_done: bool,
    /// The window's scale from `LumeVista.zoom` has been put back (at the first frame).
    zoom_ready: bool,
    /// The intro's sound and the menu songs, started with the intro.
    audio: Option<crate::launcher_audio::LauncherAudio>,
    /// A change of scale under way: from and to scale, from and to window size (none when
    /// the window keeps its size), and when it began.
    zoom_anim: Option<(f32, f32, Option<(egui::Vec2, egui::Vec2)>, f64)>,
    /// The window's size at 100 %, kept while at 125 % so that going back ends where it began.
    zoom_base: Option<(egui::Vec2, egui::Vec2)>,
    /// A change of scale made while the window filled the screen: the scale its usual size still is for, and since when
    /// it has had that size again.
    zoom_owed: Option<(f32, Option<f64>)>,
    /// Where the scale's slider is held, as a step: it is put on when it is let go of.
    zoom_held: Option<u32>,
    /// The scale asked for while a change of it still plays: it is next, from what Windows then says of the window.
    zoom_next: Option<f32>,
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
    /// A text shown to be read, in the launcher's own window: its title and its words.
    reading: Option<(String, String)>,
    /// What the shader cache holds, about (the Shader cache row): found by a look at some of its folders on a thread
    /// of its own. All of them take a minute to add up, and the window stood still for it once.
    cache: Option<services::CacheLook>,
    cache_rx: Option<Receiver<Option<services::CacheLook>>>,
    /// Ends the look, or the removal of old shaders, when the window closes or the player says so.
    cache_stop: Arc<std::sync::atomic::AtomicBool>,
    /// What the launcher tells of ReBAR (none under Wine), and the variables and card that was judged by;
    /// looked at again when the window comes back to the front.
    rebar: Option<(Option<system::Rebar>, String)>,
    /// DLLs in place that are not the build the launcher fetches (the Shader cache row), and their check while
    /// it runs on a thread of its own.
    swaps: Vec<(deps::Set, deps::Swap)>,
    swaps_rx: Option<Receiver<Vec<(deps::Set, deps::Swap)>>>,
    /// A new install whose presets were not looked at yet: the side panel's row for them has a dot
    /// where the best fit would change something.
    reco_new: bool,
    /// PLAY goes on though the folder holds files of two releases: the player said so.
    mixed_ok: bool,
    /// The questions and notes waiting, the first one shown.
    dialogs: VecDeque<Dialog>,
    /// The folder picker's answer, while it is open (on a thread of its own).
    folder_rx: Option<Receiver<Option<PathBuf>>>,
    /// The launcher's own window to choose the game's folder.
    browser: Option<folders::Browser>,
    /// The game folder's box on Game shown as the place to look, before its window opens.
    beckon: Option<Beckon>,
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
    /// A logs upload on its thread: the `play.log` time it was of and how it ended, or whether the log had become another session's.
    logs_rx: Option<Receiver<Result<(i64, support::Sent), bool>>>,
    /// The upload under way says that RDNative was removed.
    logs_gone: bool,
    /// Since when a session from before the launcher opened waits for the first check of the PC ([`App::send_waiting`]).
    logs_wait: Option<std::time::Instant>,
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

/// How long an upload at the start waits for the check of the PC.
const LOGS_WAIT: std::time::Duration = std::time::Duration::from_secs(30);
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
        // (Display and Advanced are part of Graphics.)
        let page = match page_arg {
            Some(8) => 7,
            Some(1 | 4) => 2,
            page => page.filter(|&p| p <= 7 || p == TROPHIES).unwrap_or(6),
        };
        let layer = root.layer.clone();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(system::hardware(layer.as_ref()));
        });
        let check = if !root.packaged { Check::Dev } else { Check::Idle };
        App {
            quick: Quick { shelf: configs::Shelf::new(!first_open), ..Quick::default() },
            deck: Default::default(),
            highlights: Highlights::load(&root.dir, first_open),
            hub: Hub::new(&root),
            // Releases first: what most come for.
            news: News { tab: 1, ..News::default() },
            trophies: Trophies::default(),
            play_first: false,
            driver_waits: true,
            intro: None,
            hero: None,
            sky: Sky::default(),
            intro_done: false,
            zoom_ready: false,
            audio: None,
            zoom_anim: None,
            zoom_base: None,
            zoom_owed: None,
            zoom_held: None,
            zoom_next: None,
            saved,
            on_disk: loaded,
            unsaved: false,
            go: play::Go::default(),
            focused: true,
            game_was_running: false,
            game_checked: None,
            logs_rx: None,
            logs_gone: false,
            logs_session: String::new(),
            logs_wait: Some(std::time::Instant::now()),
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
            reading: None,
            cache: None,
            cache_rx: None,
            cache_stop: Arc::default(),
            rebar: None,
            swaps: Vec::new(),
            swaps_rx: Self::check_swaps(&root),
            reco_new: first_open,
            mixed_ok: false,
            dialogs: VecDeque::new(),
            folder_rx: None,
            browser: None,
            beckon: None,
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
            let later = |code: &str| Lang::from_code(code).unwrap_or(Lang::En);
            match id & 0x3ff {
                // Portugal's, and Brazil's for everywhere else.
                0x16 => if id == 0x0816 { later("pt-PT") } else { Lang::Pt },
                // Spain's (its two sorts), and Latin America's for everywhere else.
                0x0a => if matches!(id, 0x040a | 0x0c0a) { Lang::Es } else { later("es-419") },
                // One number for Croatian, Bosnian and Serbian: Croatia's and Bosnia's Croatian, or Serbian.
                0x1a => later(if matches!(id, 0x041a | 0x101a) { "hr" } else { "sr" }),
                0x0c => Lang::Fr,
                0x15 => Lang::Pl,
                0x19 => Lang::Ru,
                0x07 => Lang::De,
                0x1f => Lang::Tr,
                // Chinese: Taiwan, Hong Kong and Macao write the traditional characters.
                0x04 => if matches!(id, 0x0404 | 0x0c04 | 0x1404) { Lang::ZhTw } else { Lang::ZhCn },
                other => crate::texts::later::ALL.iter().position(|l| l.windows == other && other != 0).map_or(Lang::En, |n| Lang::Later(n as u8)),
            }
        })
    }

    fn t(&self, key: &str) -> &'static str {
        text(self.lang, key)
    }

    /// Something said to the player, with nothing to decide.
    /// (In the page's corner: there is nothing to answer, so nothing waits for it.)
    fn say(&mut self, text: impl Into<String>, kind: Kind) {
        self.toast(&text.into(), kind);
    }

    fn say_then(&mut self, text: impl Into<String>, kind: Kind, then: Then) {
        self.put_up(text.into(), kind, Ask::Ok, then, Then::Nothing);
    }

    /// Puts a dialog after those that wait, beside the row whose press led to it.
    fn put_up(&mut self, text: String, kind: Kind, ask: Ask, yes: Then, no: Then) -> &mut Dialog {
        let from = self.quick.pressed.map(|r| (self.page, r));
        let over = self.quick.pop.filter(|_| self.quick.in_pop).zip(self.quick.pressed_in);
        self.dialogs.push_back(Dialog { text, kind, ask, yes, no, three: None, labels: None, danger: false, from, over, ticks: Vec::new(), more: None });
        self.dialogs.back_mut().expect("just put there")
    }

    /// What went wrong and on what: the message, the versions, the card with its driver, Windows,
    /// and the choices that matter to it. Nothing in it names the player.
    fn details(&self, text: &str) -> String {
        let mut lines = vec![text.trim().to_owned(), String::new(), format!("LumeGX {}  /  Launcher {}", self.root.version, update::VISTA)];
        if let Some(h) = &self.hw {
            lines.push(format!("{}  /  {:.0} GB  /  RAM {:.0} GB  /  {} x {}", h.gpu, h.vram_gb, h.ram_gb, h.screen_w, h.screen_h));
            if let Some(found) = &h.driver {
                lines.push(format!("Driver {}", found.driver.version));
            }
        }
        lines.extend(system::windows_name());
        lines.push(["console", "upscaler", "frame_generation", "frame_rate", "resolution", "window_mode", "rdnative"].map(|k| format!("{k} = {}", self.s.get(k))).join("; "));
        let mut out = lines.join("\r\n");
        if let Ok(home) = std::env::var("USERPROFILE")
            && home.len() > 3
        {
            out = out.replace(&home, "%USERPROFILE%");
        }
        out
    }

    /// A question: `yes` follows a Yes, nothing a No.
    fn ask(&mut self, text: impl Into<String>, kind: Kind, yes: Then) {
        self.ask_or(text, kind, yes, Then::Nothing);
    }

    fn ask_or(&mut self, text: impl Into<String>, kind: Kind, yes: Then, no: Then) {
        self.put_up(text.into(), kind, Ask::YesNo, yes, no);
    }

    /// The question just asked was put in short: `whole` is a press on `word` away, in its place.
    fn with_more(&mut self, word: &str, whole: impl Into<String>) {
        if let Some(d) = self.dialogs.back_mut() {
            d.more = Some((word.to_owned(), whole.into()));
        }
    }
    /// The question just asked gets buttons that say what they do; `danger`: the first cannot
    /// be taken back.
    fn answers(&mut self, yes: &str, no: Option<&str>, danger: bool) {
        if let Some(d) = self.dialogs.back_mut() {
            d.labels = Some((yes.to_owned(), no.map(str::to_owned)));
            d.danger = danger;
        }
    }

    /// Before PLAY: how many files of the game are missing or damaged, in short; `whole`, with their names, a press away.
    fn ask_with_files(&mut self, n: usize, whole: String, anyway: Then) {
        let ask = fmt(
            self.tr(
                "Faltan archivos del juego o están dañados: {0}\n\nEl juego puede cerrarse. Cópialos de nuevo desde una copia completa.",
                "Arquivos do jogo faltando ou danificados: {0}\n\nO jogo pode fechar. Copie-os de novo de uma cópia completa.",
                "Game files are missing or damaged: {0}\n\nThe game can crash. Copy them again from a full copy.",
            ),
            &[&n.to_string()],
        );
        self.ask(ask, Kind::Warning, anyway);
        let (yes, no) = (self.t("b_card_anyway"), self.tr("Cancelar", "Cancelar", "Cancel"));
        self.answers(yes, Some(no), false);
        self.with_more(self.tr("Ver archivos", "Mostrar arquivos", "Show files"), whole);
    }

    /// Three answers: the first (Enter) and the second are actions, the last leaves things as
    /// they are (Escape).
    fn ask_three(&mut self, text: impl Into<String>, kind: Kind, labels: [String; 3], yes: Then, mid: Then, no: Then) {
        self.put_up(text.into(), kind, Ask::YesNo, yes, no).three = Some((labels, mid));
    }

    /// A text to read, in the launcher's own look: scrolled where it is long, closed by its
    /// cross, by Escape or by a press beside it.
    fn show_reading(&mut self, ctx: &egui::Context) {
        let Some((title, words)) = self.reading.as_ref() else { return };
        if !self.dialogs.is_empty() {
            return;
        }
        let mut shut = false;
        veil_under(ctx, Color32::from_black_alpha(80));
        let _look = page_look();
        let frame = pop_frame().inner_margin(egui::Margin::same(18));
        let room = window_rect(ctx);
        let shown = egui::Modal::new(egui::Id::unique("reading")).frame(frame).backdrop_color(Color32::TRANSPARENT).show(ctx, |ui| {
            page_words(ui, 1.);
            ui.set_width((room.width() - 120.).clamp(320., 720.));
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).font(head_font(16.)).color(c::INK()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (r, res) = ui.allocate_exact_size(vec2(26., 26.), Sense::click());
                    ui.painter().rect_filled(r, 7., c::haze((22. * ease_hover(&res)) as u8));
                    center(ui.painter(), r.center(), "\u{e711}", icon(10.), c::SUB().lerp_to_gamma(c::INK(), ease_hover(&res)));
                    if res.has_focus() {
                        ui.painter().rect_stroke(r, 7., Stroke::new(2., c::FOCUS()), StrokeKind::Inside);
                    }
                    shut |= res.clicked();
                });
            });
            ui.add_space(8.);
            egui::ScrollArea::vertical().max_height((room.height() - 200.).max(160.)).auto_shrink([false, true]).show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(words).font(desc()).color(c::TEXT())).wrap().selectable(false));
            });
        });
        if shut || shown.should_close() {
            self.reading = None;
        }
    }

    /// The names of a question's two answers: what each does, not Yes and No, unless its words speak of those.
    fn answer_names(&self, d: &Dialog) -> (String, Option<String>) {
        if let Some(labels) = &d.labels {
            return labels.clone();
        }
        if d.ask == Ask::Ok {
            return (self.t("b_ok").to_owned(), None);
        }
        let yes = match &d.yes {
            Then::ShowCenter(_) => return (self.tr("Ver cambios", "Ver mudanças", "View changes").to_owned(), Some(self.tr("Más tarde", "Mais tarde", "Later").to_owned())),
            Then::Play(_) | Then::MixedAnyway | Then::FilesAnyway(_) => self.t("b_card_anyway"),
            Then::Deps(_) => self.t("get_it"),
            Then::ClearCache => self.t("b_clear"),
            Then::Reset => self.t("b_reset"),
            Then::Reco(_) => self.t("b_apply"),
            Then::ExtensionRemove => self.t("rdn_remove"),
            Then::FgQueue => self.tr("Activar", "Ligar", "Turn it on"),
            _ => return (self.t("b_yes").to_owned(), Some(self.t("b_no").to_owned())),
        };
        (yes.trim_end_matches(['.', '…']).to_owned(), Some(self.t("b_not_now").to_owned()))
    }

    /// The first dialog waiting, over the window (which takes nothing else meanwhile); what
    /// its answer leads to once answered. Enter is Yes (OK), Escape No, as Windows' box had. One asked by a
    /// row's press stands beside that row, else in the middle; what is under it `shell_in` dims.
    fn show_dialog(&mut self, ctx: &egui::Context) -> Option<Then> {
        let d = self.dialogs.front()?;
        let _look = page_look();
        let notice = matches!(d.yes, Then::ShowCenter(_));
        // Nothing leaves the PC by a hasty answer: none of its buttons stands out.
        let sends = matches!(d.yes, Then::SendOnce(_));
        let (yes, no) = self.answer_names(d);
        // From left to right, what goes ahead last: its name, what it answers, whether it goes ahead.
        let answers: Vec<(String, u8, bool)> = match &d.three {
            Some(([yes, mid, no], _)) => vec![(no.clone(), 0, false), (mid.clone(), 2, false), (if matches!(d.yes, Then::Page(_)) { web(yes) } else { yes.clone() }, 1, !sends)],
            // (A notice's own button is beside each version.)
            None => no.map(|no| (no, 0, false)).into_iter().chain([(yes, 1, !notice)]).collect(),
        };
        // What went wrong, and anything long, can be copied whole: its words are not marked by a drag.
        // (A question has its answers, and nothing in it to send anyone.)
        let copyable = !notice && (matches!(d.kind, Kind::Error | Kind::Warning) || (matches!(d.ask, Ask::Ok) && d.three.is_none() && d.text.len() > 240));
        let mut selected = None;
        let (mut skip, mut whole) = (false, false);
        let mut ticks: Vec<bool> = d.ticks.iter().map(|t| t.2).collect();
        let mut answer: Option<u8> = None;
        // Put away without an answer: what was ticked does not count.
        let mut escaped = false;
        if self.browser.is_some() {
            // Over the folder's window, which has a veil of its own under it.
            veil_under(ctx, Color32::from_black_alpha(80));
        }
        let id = egui::Id::unique("dialog");
        let window = window_rect(ctx);
        let from = d.from.filter(|(page, _)| *page == self.page).map(|(_, r)| r);
        let wide = from.map_or(560., |r| r.width().clamp(400., 560.)).min(window.width() - 80.);
        let size = egui::AreaState::load(ctx, id).and_then(|a| a.size).unwrap_or(vec2(wide, 0.));
        // Beside the menu it was asked from, by its row; over that menu where the page has no room left for both.
        let over = d.over.filter(|(pop, _)| self.quick.pop == Some(*pop)).zip(self.quick.pop_rect).zip(self.quick.room);
        let (wide, by_menu) = match over {
            Some((((_, row), menu), room)) => {
                let room = room.shrink(8.);
                let (left, right) = (menu.left() - room.left() - 12., room.right() - menu.right() - 12.);
                if left.max(right) >= 380. {
                    let wide = left.max(right).min(560.);
                    let x = if right >= left { menu.right() + 12. } else { menu.left() - 12. - wide };
                    (wide, Some(pos2(x, (row.center().y - size.y / 2.).min(room.bottom() - size.y).max(room.top()))))
                } else {
                    (wide, beside(room, row, vec2(wide, size.y)))
                }
            }
            None => (wide, self.quick.room.zip(from).and_then(|(room, from)| beside(room.shrink(8.), from, vec2(wide, size.y)))),
        };
        let place = match by_menu {
            Some(at) => egui::Area::new(id).kind(egui::UiKind::Modal).sense(Sense::hover()).order(egui::Order::Foreground).interactable(true).fixed_pos(at),
            None => egui::Modal::default_area(id),
        };
        self.quick.leaving.page = self.page;
        let shown = egui::Modal::new(id).area(place).frame(pop_frame().inner_margin(egui::Margin { left: 24, right: 24, top: 18, bottom: 18 })).backdrop_color(Color32::TRANSPARENT).show(ctx, |ui| {
            page_words(ui, 1.);
            ui.set_width(wide - 50.);
            ui.spacing_mut().item_spacing.y = 4.;
            // Every window of the launcher's is put away from its upper right corner; here
            // that is what Escape answers.
            let at = Rect::from_min_size(pos2(ui.max_rect().right() - 22., ui.max_rect().top() - 4.), vec2(28., 28.));
            let res = ui.interact(at, ui.scope_id().with("dialog_shut"), Sense::click());
            ui.painter().rect_filled(at, 7., c::haze((22. * ease_hover(&res)) as u8));
            center(ui.painter(), at.center(), "\u{e711}", icon(10.), c::SUB().lerp_to_gamma(c::INK(), ease_hover(&res)));
            if res.has_focus() {
                ui.painter().rect_stroke(at, 7., Stroke::new(2., c::FOCUS()), StrokeKind::Inside);
            }
            if res.clicked() {
                (answer, escaped) = (Some(u8::from(d.ask == Ask::Ok)), true);
            }
            // What is suggested is a table under the words, not lines among them.
            let words = if matches!(d.yes, Then::Reco(_)) { d.text.lines().filter(|l| !l.contains("  ->  ")).collect::<Vec<_>>().join("\n").replace("\n\n\n", "\n\n") } else { d.text.clone() };
            let (title, rest) = question(&words);
            if !title.is_empty() {
                ui.horizontal_top(|ui| {
                    ui.set_max_width(ui.available_width() - 34.);
                    if d.kind == Kind::Error {
                        let (r, _) = ui.allocate_exact_size(vec2(24., 24.), Sense::hover());
                        draw_mark(ui.painter(), r.center() - vec2(2., 0.), Mark::Fix);
                    }
                    let font = if rest.is_empty() { face("semibold", 14.5) } else { face("semibold", 17.) };
                    ui.add(egui::Label::new(RichText::new(title).font(font).color(c::INK())).wrap().selectable(false));
                });
            }
            if !rest.is_empty() {
                ui.add_space(4.);
                // (A long one is scrolled: its answers stay in the window.)
                let room = (window.height() - 250.).max(120.);
                egui::ScrollArea::vertical().max_height(room).auto_shrink([false, true]).show(ui, |ui| {
                    ui.set_max_width(ui.available_width() - if title.is_empty() { 34. } else { 0. });
                    dialog_text(ui, rest.trim_end());
                });
            }
            if let Then::Reco(changes) = &d.yes {
                ui.add_space(8.);
                for (key, want) in changes.iter().filter(|(key, _)| *key != "title_options") {
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.), Sense::hover());
                    self.compare(ui.painter(), r.shrink2(vec2(6., 0.)), key, self.s.get(key), want);
                }
            }
            if let Then::ShowCenter(releases) = &d.yes {
                ui.add_space(8.);
                selected = self.update_choices(ui, releases);
                ui.add(egui::Label::new(RichText::new(self.tr(
                    "La versión anterior se guarda, por si quieres volver a ella. El lanzador se vuelve a abrir solo.",
                    "A versão anterior fica guardada, caso queira voltar a ela. O launcher abre de novo sozinho.",
                    "The previous version is kept, in case you want to go back to it. The launcher opens again by itself.",
                )).font(desc()).color(c::SUB())).wrap());
            }
            for (n, ((label, ..), on)) in d.ticks.iter().zip(&mut ticks).enumerate() {
                ui.add_space(if n == 0 { 10. } else { 0. });
                if tick_box(ui, ("tick", n), label, *on) {
                    *on = !*on;
                }
            }
            ui.add_space(14.);
            // Its answers at the right, in one line; each on its own where their names are too long for that.
            let p = ui.painter().clone();
            let need = |label: &str| (p.layout_no_wrap(label.to_owned(), face("semibold", 13.), c::INK()).size().x + 30.).max(78.);
            let aside = if let Some((word, _)) = &d.more { word.as_str() } else if notice { self.tr("Omitir esta versión", "Pular esta versão", "Skip this version") } else if copyable { self.tr("Copiar detalles", "Copiar detalhes", "Copy details") } else { "" };
            let aside_wide = if aside.is_empty() { 0. } else { p.layout_no_wrap(aside.to_owned(), face("semibold", 13.), c::INK()).size().x };
            let all = answers.iter().map(|(label, ..)| need(label) + 10.).sum::<f32>() - 10.;
            let room = ui.available_width();
            let one_line = all <= room;
            let mut press = |ui: &egui::Ui, r: Rect, (label, says, ahead): &(String, u8, bool)| {
                let own = ("answer", *says);
                if if *ahead { main_button(ui, r, own, label, true).clicked() } else { self.kit_button(ui, r, own, label, false, true) } {
                    answer = Some(*says);
                }
            };
            let mut line = Rect::NOTHING;
            if one_line {
                line = slot(ui, 34.);
                let mut x = line.right() - all;
                for one in &answers {
                    let r = area(x, line.top(), need(&one.0), 34.);
                    press(ui, r, one);
                    x = r.right() + 10.;
                }
            } else {
                for one in answers.iter().rev() {
                    let r = slot(ui, 34.);
                    press(ui, r, one);
                    ui.add_space(4.);
                }
            }
            if !aside.is_empty() {
                if !one_line || all + aside_wide + 24. > room {
                    line = slot(ui, 26.);
                }
                let at = Rect::from_min_size(line.left_top(), vec2(aside_wide + 4., line.height()));
                let res = ui.interact(at, ui.scope_id().with("dialog_aside"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                let key = egui::Id::unique("dialog_copied");
                let now = ui.input(|i| i.time);
                let done = !notice && ui.data(|d| d.get_temp::<f64>(key)).is_some_and(|at| now - at < 2.);
                txt(ui.painter(), at.left_center(), if done { self.tr("Copiado", "Copiado", "Copied") } else { aside }, face("semibold", 13.), c::SUB().lerp_to_gamma(c::INK(), ease_hover(&res)));
                if res.clicked() && d.more.is_some() {
                    whole = true;
                } else if res.clicked() && notice {
                    skip = true;
                } else if res.clicked() {
                    ui.ctx().copy_text(self.details(&d.text));
                    ui.data_mut(|d| d.insert_temp(key, now));
                }
            }
        });
        // (Kept for when it is answered: it goes out over a moment.)
        self.quick.leaving.shapes = shapes_of(ctx, shown.response.layer_id);
        if whole {
            // The whole of it takes the short one's place: the same question, with the same answers.
            if let Some(d) = self.dialogs.front_mut()
                && let Some((_, text)) = d.more.take()
            {
                d.text = text;
            }
            return None;
        }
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
        if answer.is_none() {
            // What cannot be taken back is answered by its button only.
            let by_button = matches!(d.yes, Then::Update(_) | Then::LabProgress(_) | Then::EndGame(_) | Then::Reset | Then::FgQueue | Then::ClearCache | Then::ClearOld | Then::CloseAnyway | Then::ExtensionOn | Then::ExtensionRemove | Then::SendOnce(_))
                // (It comes up some time after the window: that Enter was meant for PLAY.)
                || matches!(d.three, Some((_, Then::DriverNever(_))));
            let enter = ctx.input_mut(take_enter) && !by_button;
            if enter {
                answer = Some(1);
            } else if shown.should_close() && !shown.backdrop_response.clicked() {
                // Escape.
                answer = Some(u8::from(d.ask == Ask::Ok));
                escaped = true;
            } else if shown.backdrop_response.clicked() && !by_button && !d.danger && d.three.is_none() && matches!(d.kind, Kind::Info | Kind::Question) {
                // A click beside a box that only tells or offers is "not now". (A warning, and
                // what cannot be taken back, wait for their own buttons.)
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
            Then::ShowCenter(_) => {self.page=0;self.hub.jump=true;}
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
                }
                // (Else its logs are gone with a newer session: its note went as that one began.)
            }
            Then::SendAlways => {
                self.answer_logs(true);
                self.send_logs();
            }
            Then::Reco(changes) => {
                let was = self.s.clone();
                let before = self.s.get("title_options").to_owned();
                for (k, v) in changes {
                    self.s.set(k, v);
                }
                let now = profiles::decode(self.s.get("title_options"));
                let gone: Vec<String> = profiles::decode(&before).into_iter().map(|(k, _)| k).filter(|k| !now.iter().any(|(n, _)| n == k)).collect();
                self.write_title_options(&gone);
                // One change, taken back as one.
                self.record("profile", was, ctx.input(|i| i.time));
                self.quick.replayed = Some(self.s.clone());
            }
            Then::Page(url) => paths::open(url),
            Then::TaskManager => paths::open("taskmgr.exe"),
            Then::MfgOff => {
                let extra = play::with_variable(self.s.get("extra"), "LARP_MFG_UNLOCKER", "0");
                self.set_choice("extra", &extra);
                self.play(ctx, 1);
            }
            Then::PageFile => {
                self.open_pc_check();
                self.quick.pc.open = Some(PcLine::Setup(pccheck::LineKind::PageFile));
            }
            Then::PickFolder => self.pick_game_folder(),
            Then::Repair => self.repair(),
            Then::Keep => {
                self.unsaved = false;
                let _ = self.keep();
            }
            Then::Open(path) => paths::open(&path),
            Then::Show(path) => paths::show_in_folder(std::path::Path::new(&path)),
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
                    (self.quick.pc.stuck, self.game_was_running) = (true, true);
                    self.say_with(self.t("m_running_stuck"), Kind::Error, self.tr("Abrir el Administrador de tareas", "Abrir o Gerenciador de Tarefas", "Open Task Manager"), Then::TaskManager);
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
                    // Said in passing: nothing more to answer.
                    Ok(_) => self.note(self.t("chk_done")),
                    Err(e) => self.say(fmt(self.t("m_share_failed"), &[&e]), Kind::Warning),
                }
            }
            Then::Relaunch => {
                self.hub.restart = None;
                // The new one reads them.
                let _ = self.keep();
                let mut next = std::process::Command::new(std::env::current_exe().unwrap_or_else(|_| self.root.dir.join(paths::LAUNCHER_EXE)));
                next.current_dir(&self.root.dir).arg(UPDATED);
                // Where the update was asked for; one that came by itself opens as ever.
                if !self.hub.by_itself {
                    next.args(["--page", "0"]);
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
        if !self.lang.decimal_point() { v.replace('.', ",") } else { v.to_owned() }
    }

    fn game_state(&self) -> GameExe {
        paths::game_exe(self.s.get("game_dir"))
    }

    /// The files as a test wants them, which are not looked for again meanwhile.
    #[cfg(test)]
    fn display_files_for_test(&mut self) -> &mut DisplayFiles {
        drop(self.display_files());
        let f = std::rc::Rc::get_mut(self.quick.files.get_mut().as_mut().unwrap()).unwrap();
        f.checked = std::time::Instant::now() + std::time::Duration::from_secs(3600);
        f
    }
    fn display_files(&self) -> std::rc::Rc<DisplayFiles> {
        let layer = self.root.layer.as_ref();
        let bin = layer.map(|l| &l.bin);
        let dir = self.s.get("game_dir");
        let mut cache = self.quick.files.borrow_mut();
        if let Some(last) = cache.as_ref()
            && last.checked.elapsed() < std::time::Duration::from_secs(1)
            && last.bin.as_ref() == bin && last.dir == dir
        {
            return last.clone();
        }
        let files = std::rc::Rc::new(DisplayFiles {
            bin: bin.cloned(),
            dir: dir.to_owned(),
            game: self.game_state(),
            agility: play::has_agility(layer),
            fsr: play::has_fsr(layer),
            dlss: play::has_dlss(layer),
            xess_sr: play::has_xess_sr(layer),
            xess_fg: play::has_xess(layer),
            helix: play::helixsr_dll(layer),
            helix_k: play::helixsr_k_dll(layer),
            helix_fsr: play::helix_fsr_dir(layer),
            helix_fsr_full: play::helix_fsr_full_dir(layer),
            helix_fg: play::has_helix_fg(layer),
            rdnative: bin.and_then(|b| rdnative::installed(b)),
            other_dxgi: play::other_dxgi(layer),
            checked: std::time::Instant::now(),
        });
        *cache = Some(files.clone());
        files
    }

    fn refresh_components(&mut self) {
        self.quick.files.get_mut().take();
        self.choices_cache.get_mut().clear();
        self.quick.pc.start.get_mut().take();
    }

    /// What keeps the game from starting: the first thing to put right.
    fn lacking(&self) -> Option<Lack> {
        if self.root.layer.is_none() {
            return Some(Lack::Layer);
        }
        let files = self.display_files();
        if files.game != GameExe::Ok {
            Some(Lack::Folder(files.game))
        } else {
            (!files.agility).then_some(Lack::Agility)
        }
    }
    /// The button that puts it right, by its name.
    fn lack_button(&self, lack: Lack) -> &'static str {
        match lack {
            Lack::Layer if self.root.packaged => self.t("get_it"),
            Lack::Layer => self.tr("Centro de actualizaciones", "Central de atualizações", "Update center"),
            Lack::Folder(_) => self.tr("Elegir carpeta", "Escolher pasta", "Choose folder"),
            Lack::Agility => self.t("get_it"),
        }
    }
    fn put_right(&mut self, lack: Lack) {
        match lack {
            // An update puts it back: at once, as from Components. (Not into a build tree, whose files are its own.)
            Lack::Layer if self.root.packaged => self.get_layer(),
            Lack::Layer => (self.page, self.hub.jump) = (0, true),
            Lack::Folder(_) => self.pick_game_folder(),
            // (Its button says what it does: not asked again.)
            Lack::Agility => self.first_does(First::Dlls),
        }
    }
    /// Asks for the game's folder.
    fn pick_game_folder(&mut self) {
        self.open_browser();
    }
    /// Asks for it in Windows' own window: on a thread of its own, which `poll` hears.
    fn pick_in_windows(&mut self) {
        if self.folder_rx.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let (title, start) = (self.t("browse_desc"), self.s.get("game_dir").to_owned());
        std::thread::spawn(move || {
            let _ = tx.send(paths::pick_folder(title, &start));
        });
        self.folder_rx = Some(rx);
    }

    fn start_check(&mut self) {
        if !self.root.packaged {
            self.check = Check::Dev;
            return;
        }
        self.hub.checked = Some(std::time::Instant::now());
        let beta=self.hub.beta;
        let dir = self.root.dir.clone();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(Lookup::fetch(beta));
            crate::shared::fetch(&dir);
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
        self.offer_first();
        self.offer_saves();
        self.offer_extension_loss();
        self.offer_crash();
        self.offer_lighter();
        if self.s.get("update_check") == "on" {
            self.start_check();
        }
        ctx.request_repaint();
    }

    /// The sets of DLLs to fetch before the first start: the one it cannot do without, and what upscales on this card.
    fn first_sets(&self) -> Vec<deps::Set> {
        let files = self.display_files();
        [(deps::Set::Agility, !files.agility), (deps::Set::Fsr, !files.fsr), (deps::Set::Dlss, self.has_rtx && !files.dlss)].into_iter().filter(|(_, lacks)| *lacks).map(|(set, _)| set).collect()
    }
    /// HelixSR's heavier networks that are not here.
    fn stronger_sets(&self) -> Vec<deps::Set> {
        let files = self.display_files();
        [(deps::Set::HelixFsr, files.helix_fsr.is_none() && !self.own_fsr4()), (deps::Set::PresetK, files.helix_k.is_none())].into_iter().filter(|(_, lacks)| *lacks && !self.has_rtx).map(|(set, _)| set).collect()
    }
    /// Whether AMD's own FSR 4 runs on this card.
    fn own_fsr4(&self) -> bool {
        self.hw.as_ref().is_some_and(|hw| system::fsr4_frames(&hw.gpu))
    }
    /// Whether the full one of HelixSR's two FSR 4.1 is for this card.
    fn full_fsr4(&self) -> bool {
        !self.has_rtx && self.hw.as_ref().is_some_and(|hw| system::fsr4_full(&hw.gpu))
    }
    /// `sets`, each after what it is made from where that is not here either.
    fn with_needs(&self, sets: &[deps::Set]) -> Vec<deps::Set> {
        let files = self.display_files();
        let mut all = Vec::new();
        for &set in sets {
            let first = match set {
                deps::Set::HelixFsr if !files.fsr => Some(deps::Set::Fsr),
                deps::Set::PresetK if files.helix.is_none() => Some(deps::Set::Helixsr),
                _ => None,
            };
            for set in first.into_iter().chain([set]) {
                if !all.contains(&set) {
                    all.push(set);
                }
            }
        }
        all
    }
    /// Whether the game cannot be started yet for want of a step.
    fn first_lacks(&self) -> bool {
        let steps = self.first_steps();
        steps.contains(&First::Folder) || steps.contains(&First::Layer) || steps.contains(&First::Dlls) && !self.display_files().agility
    }
    /// What the first start still needs, and what is optional with it. (A folder that lost its `larp.exe` is repaired, not
    /// begun: [`Self::offer_repair`].)
    fn first_steps(&self) -> Vec<First> {
        let alone = self.root.alone && self.root.layer.is_none();
        if self.root.layer.is_none() && !alone {
            return Vec::new();
        }
        let files = self.display_files();
        let all = [
            (First::Folder, files.game != GameExe::Ok),
            (First::Layer, alone),
            (First::Dlls, !self.first_sets().is_empty()),
            (First::Helix, !self.has_rtx && files.helix.is_none()),
            (First::Stronger, !self.stronger_sets().is_empty()),
            (First::Native, self.extension_tier().is_some() && files.rdnative.is_none()),
        ];
        all.into_iter().filter(|(_, lacks)| *lacks).map(|(step, _)| step).collect()
    }
    /// The step under way: how far it is, and whether it can still be stopped.
    fn first_busy(&self) -> Option<(First, String, bool)> {
        if self.hub.layer_wanted {
            return Some((First::Layer, self.tr("Comprobando…", "Verificando…", "Checking…").to_owned(), false));
        }
        let task = self.task.as_ref()?;
        match &task.work {
            Work::Update(r) if self.root.layer.is_none() && !r.vista => {
                let far = task.progress.lock().map(|p| p.trim().to_owned()).unwrap_or_default();
                Some((First::Layer, far, !crate::recovery::moving() && !crate::recovery::cancelled()))
            }
            Work::Deps(sets) => {
                let has = |set| sets.contains(&set);
                let step = if has(deps::Set::PresetK) || has(deps::Set::HelixFsr) {
                    First::Stronger
                } else if has(deps::Set::Helixsr) {
                    First::Helix
                } else if has(deps::Set::Agility) || has(deps::Set::Fsr) || has(deps::Set::Dlss) {
                    First::Dlls
                } else if has(deps::Set::RdNative) {
                    First::Native
                } else {
                    return None;
                };
                Some((step, self.fetching().unwrap_or_default().trim_start_matches(['…', ' ']).to_owned(), !deps::cancelled()))
            }
            _ => None,
        }
    }
    /// LumeGX fetched for the first time: that is no update.
    fn getting_layer(&self, r: &Release) -> String {
        fmt(self.tr("Descargando {0}", "Baixando {0}", "Downloading {0}"), &[&format!("LumeGX {}", r.version_text())])
    }
    /// A step in words: what is missing, what more there is to say of it, and its button.
    fn first_says(&self, step: First) -> (String, String, &'static str) {
        let get = self.tr("Descargar", "Baixar", "Download");
        match step {
            First::Folder => {
                let chosen = !self.s.get("game_dir").trim().is_empty();
                let what = if chosen { self.tr("El juego no está en esta carpeta", "O jogo não está nesta pasta", "The game is not in this folder") } else { crate::pccheck::texts::NO_FOLDER_YET.get(self.lang) };
                (what.to_owned(), String::new(), self.tr("Elegir carpeta", "Escolher pasta", "Choose folder"))
            }
            First::Layer => (self.t("m_layer_first").split("\n\n").next().unwrap_or_default().to_owned(), String::new(), get),
            First::Dlls => {
                let names: Vec<_> = self.first_sets().iter().map(|s| match s {
                    deps::Set::Agility => "DirectX",
                    deps::Set::Fsr => "FSR",
                    _ => "DLSS",
                }).collect();
                (names.join(", "), String::new(), get)
            }
            // (No better than FSR, only another choice.)
            First::Helix => (format!("{}: {}", crate::pccheck::texts::OPTIONAL.get(self.lang), "HelixSR DLSS 3.7 Model E"), self.tr("El reescalado de NVIDIA en tarjetas sin él.", "O upscaler da NVIDIA em placas sem ele.", "NVIDIA's upscaler on cards without it.").to_owned(), get),
            First::Stronger => {
                let names: Vec<_> = self.stronger_sets().iter().map(|s| if *s == deps::Set::HelixFsr { "HelixSR FSR 4.1" } else { "DLSS 4 Preset K" }).collect();
                let what = format!("{}: {}", crate::pccheck::texts::OPTIONAL.get(self.lang), names.join(" & "));
                (what, self.tr("Modelos de mayor calidad, aunque pueden exigir más", "Modelos de qualidade superior, mas podem exigir mais", "Stronger quality models, but they can be more demanding").to_owned(), get)
            }
            First::Native => (format!("{}: {}", crate::pccheck::texts::OPTIONAL.get(self.lang), self.t("rdn_name")), crate::pccheck::texts::FILE_RDNATIVE.get(self.lang).to_owned(), get),
        }
    }
    /// What each step's part is and where it is had from, in the words Components has for it.
    fn first_tip(&self, step: First) -> String {
        use crate::pccheck::texts as words;
        let of = |what: &words::Text, from: &str| [what.get(self.lang), from].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
        let parts = |keys: &[&str]| self.game_files().into_iter().filter(|f| keys.contains(&f.key) && f.get.is_some()).map(|f| (f.name, f.tip)).collect::<Vec<_>>();
        match step {
            First::Folder => titled(words::TITLE_LOCATION.get(self.lang), &of(&words::FILE_TITLE, "")),
            First::Layer => titled("LumeGX", &of(&words::FILE_LAYER, paths::REPO_URL)),
            First::Dlls => {
                let mut all: Vec<_> = self.first_sets().iter().map(|s| match s {
                    deps::Set::Agility => format!("{NAMED}DirectX{NAMED}  {}", of(&words::FILE_AGILITY, paths::AGILITY_PAGE)),
                    deps::Set::Fsr => format!("{NAMED}FSR{NAMED}  {}", of(&words::FILE_FSR, paths::FSR_PAGE)),
                    _ => format!("{NAMED}DLSS{NAMED}  {}", of(&words::FILE_DLSS, paths::DLSS_PAGE)),
                }).collect();
                if !self.display_files().agility {
                    all.push(self.t("m_deps_first").rsplit('\u{b7}').next().unwrap_or_default().trim().to_owned());
                }
                titled(&self.first_says(First::Dlls).0, &all.join("\n\n"))
            }
            First::Helix => parts(&["st_helixsr"]).first().map_or_else(String::new, |(name, tip)| titled(name, tip)),
            First::Native => parts(&["rdn_name"]).first().map_or_else(String::new, |(name, tip)| titled(name, tip)),
            First::Stronger => match &parts(&["st_helixfsr", "st_presetk"])[..] {
                [(name, tip)] => titled(name, tip),
                all => all.iter().map(|(name, tip)| format!("{NAMED}{name}{NAMED}\n{tip}")).collect::<Vec<_>>().join("\n\n"),
            },
        }
    }
    /// A step's button: it is done, or stopped where it is under way.
    fn first_does(&mut self, step: First) {
        if let Some((busy, _, stops)) = self.first_busy()
            && busy == step
        {
            if stops && step == First::Layer {
                crate::recovery::cancel();
            } else if stops {
                deps::cancel();
            }
            return;
        }
        match step {
            First::Folder => self.pick_game_folder(),
            First::Layer => self.get_layer(),
            First::Dlls => self.start_task(Work::Deps(self.first_sets())),
            First::Helix => self.get_part(deps::Set::Helixsr),
            First::Stronger => self.start_task(Work::Deps(self.with_needs(&self.stronger_sets()))),
            First::Native => self.get_extension(),
        }
    }
    /// What the first start still needs, listed beside Components in order, each with its button. Nothing is in the way of
    /// a look around meanwhile. What is optional comes with that, never by itself.
    fn offer_first(&mut self) {
        // (One that is open goes on: [`Self::follow_first`].)
        if self.first_lacks() && !self.quick.notes.iter().any(|n| n.by_files && !n.gone) {
            let mut note = self.first_note(self.first_steps(), &[]);
            note.tips = note.first.iter().map(|&s| self.first_tip(s)).collect();
            self.put_note(note);
        }
    }
    /// The list of `steps`: those done keep their place, with a tick. `was`: its rows as they were.
    fn first_note(&self, steps: Vec<First>, was: &[FirstRow]) -> Note {
        let mut layer = self.t("m_layer_first").split("\n\n").skip(1);
        let (alone, few, name) = (layer.next().unwrap_or_default(), layer.next().unwrap_or_default(), layer.next().unwrap_or_default());
        // (The launcher alone in a folder is a way to get all of it.)
        let foot = if steps.contains(&First::Layer) { alone.to_owned() } else { String::new() };
        let (left, busy) = (self.first_steps(), self.first_busy());
        let ready = self.tr("Listo", "Pronto", "Ready");
        let rows = steps.iter().enumerate().map(|(i, &step)| {
            let (mut what, more, button) = self.first_says(step);
            // What a step brings is named as it was when the list began, however much of it is here by now.
            if !matches!(step, First::Folder | First::Layer) && let Some(was) = was.get(i) {
                what.clone_from(&was.what);
            }
            // (One short line each: no full stop.)
            let more = more.trim_end_matches(['.', '。', '।', '۔']).to_owned();
            let optional = matches!(step, First::Helix | First::Stronger | First::Native);
            let mut row = FirstRow { what, more, button, optional, ..FirstRow::default() };
            if let Some((_, far, stops)) = busy.as_ref().filter(|(s, ..)| *s == step) {
                // Under way: how far, and the way to stop it. (LumeGX is not "not found" any more.)
                if let Some(Work::Update(r)) = self.task.as_ref().map(|t| &t.work) {
                    row.what = self.getting_layer(r);
                }
                (row.more, row.button, row.can) = (far.clone(), self.tr("Cancelar", "Cancelar", "Cancel"), *stops);
            } else if !left.contains(&step) {
                row.done = if step == First::Folder { self.tr("Juego encontrado", "Jogo encontrado", "Game found") } else { ready };
                match step {
                    First::Folder => row.what = self.t("game_folder").to_owned(),
                    First::Layer => row.what = name.to_owned(),
                    _ => {}
                }
            } else {
                // One at a time. (The folder can be chosen meanwhile; all else goes into LumeGX's.)
                row.can = step == First::Folder || busy.is_none() && self.task.is_none() && (step == First::Layer || self.root.layer.is_some());
            }
            row
        }).collect();
        let text = if self.first_lacks() { few } else { self.t("ready") };
        Note { text: text.to_owned(), foot, by_files: true, first: steps, rows, busy: busy.is_some(), ..Note::default() }
    }
    /// The list follows what is done of it, in the same place. It stays as long as the player leaves it open.
    fn follow_first(&mut self) {
        let Some(i) = self.quick.notes.iter().position(|n| n.by_files && !n.gone) else { return };
        let old = &self.quick.notes[i];
        // (Something it cannot start without went missing since: that is another list.)
        let anew = self.first_lacks() && self.first_steps().iter().any(|s| matches!(s, First::Folder | First::Layer | First::Dlls) && !old.first.contains(s));
        let mut new = if anew { self.first_note(self.first_steps(), &[]) } else { self.first_note(old.first.clone(), &old.rows) };
        if !anew && !old.tips.is_empty() && (&old.rows, &old.text) == (&new.rows, &new.text) {
            return;
        }
        (new.id, new.at) = (old.id, old.at);
        new.tips = if anew || old.tips.is_empty() { new.first.iter().map(|&s| self.first_tip(s)).collect() } else { old.tips.clone() };
        self.quick.notes[i] = new;
    }

    fn offer_saves(&mut self) {
        if self.s.get("saves_import") != "ask" {
            return;
        }
        let Some((folder, count, newest)) = services::other_saves(&self.root) else { return };
        // (Nothing is lost either way, the other folder stays: a note, not a window.)
        if self.quick.notes.iter().any(|n| matches!(n.act, Some((_, NoteAct::Do(Then::Saves(Some(_))))))) {
            return;
        }
        let line = fmt(self.t("m_saves_ask_line"), &[&count.to_string(), &paths::local_time(newest)]);
        let (copy, no) = ((self.t("b_copy_them").to_owned(), NoteAct::Do(Then::Saves(Some(folder)))), (self.t("b_not_now").to_owned(), NoteAct::Do(Then::Saves(None))));
        self.put_note(Note { text: self.t("m_saves_ask").to_owned(), line, mark: Some(Mark::Know), act: Some(copy), also: Some(no), ..Note::default() });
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
            self.say_with(&fmt(self.t("m_saves_failed"), &[&format!("robocopy {code}")]), Kind::Warning, self.tr("Intentar de nuevo", "Tentar de novo", "Try again"), Then::Saves(Some(folder)));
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
            self.removal_told();
            self.logs_stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// A session left over from before the launcher opened: sent once the first check of the PC is there, whose facts go
    /// along, or without them after [`LOGS_WAIT`], or where the check died. Once, however late the check comes.
    fn send_waiting(&mut self, ctx: &egui::Context) {
        let Some(since) = self.logs_wait else { return };
        let checker = &self.quick.pc.checker;
        let over = checker.check().is_some() || (self.quick.pc.asked.is_some() && !checker.busy());
        let left = LOGS_WAIT.saturating_sub(since.elapsed());
        if over || left.is_zero() {
            self.logs_wait = None;
            self.send_logs();
        } else {
            ctx.request_repaint_after(left.min(std::time::Duration::from_secs(1)));
        }
    }

    /// Whether RDNative's removal is told to the team, with the last session's logs: by the yes to all of them alone.
    fn shares_a_removal(&self) -> bool {
        support::URL.is_some() && support::may_send(&self.s) && self.root.layer.as_ref().is_some_and(|l| support::play_log_time(l).is_some())
    }
    /// It was, or is not to be: its logs, kept for that, go too.
    fn removal_told(&mut self) {
        if self.s.get("rdnative_gone").is_empty() {
            return;
        }
        self.s.set("rdnative_gone", "");
        if let Some(layer) = self.root.layer.as_ref().filter(|l| rdnative::installed(&l.bin).is_none()) {
            rdnative::drop_logs(&layer.home.join("logs"), false);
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
        // RDNative removed: its last logs go once more, saying so. (Not where it was got again meanwhile.)
        if rdnative::installed(&layer.bin).is_some() {
            self.s.set("rdnative_gone", "");
        }
        let removed = Some(self.s.get("rdnative_gone").to_owned()).filter(|v| !v.is_empty() && support::may_send(&self.s));
        let sent = if removed.is_some() { 0 } else { self.s.get("logs_sent").parse::<i64>().unwrap_or(0) };
        let Some((log_time, reason)) = support::unsent(&layer, sent) else { return };
        if paths::game_running() {
            return;
        }
        // The intake asked to be left alone for a while (never more than `support::LATER_MOST`, whatever the file says).
        let now = paths::unix_now();
        if self.s.get("logs_later").parse::<i64>().is_ok_and(|until| until > now && until <= now + i64::from(support::LATER_MOST) * 60) {
            if support::once(&self.s) == session && !session.is_empty() {
                self.say_later(&session);
            }
            return;
        }
        // Read now: a PLAY pressed next begins the log anew.
        let ended = support::ended(&layer, sent);
        let extension = rdnative::said_in_log(&layer);
        let presets = self.presets_said();
        let hw = self.hw.clone();
        let game = self.root.version.clone();
        // The Status check's answer, or, while it still runs, the same check there.
        let swaps = self.swaps_rx.is_none().then(|| self.swaps.clone());
        let send = self.logs_send;
        // What the PC check found, if it has run: the rest of the PC is read on the upload's own thread.
        let mut checked = self.quick.pc.checker.check().map(pccheck::Check::said).unwrap_or_default();
        // The language the window is in, beside the one Windows is in: which of the translations are read.
        checked.insert("lang".into(), self.lang.code().into());
        let received: Vec<String> = self.s.get("logs_runs").split(',').filter(|run| !run.is_empty()).map(str::to_owned).collect();
        self.logs_session = session.clone();
        self.logs_gone = removed.is_some();
        self.logs_wait = None;
        let (tx, rx) = channel();
        // A flag of its own: one PLAY set stays set for the upload it stopped.
        self.logs_stop = Arc::default();
        let stop = self.logs_stop.clone();
        std::thread::spawn(move || {
            let hw = hw.unwrap_or_else(|| system::hardware(Some(&layer)));
            let (card, system) = system::report_lines(&hw);
            let mut pc = crate::pcfacts::read(&hw.gpu).said();
            pc.extend(checked);
            let dlls = deps::report_line(&swaps.unwrap_or_else(|| deps::all_swapped(&layer.bin)));
            let about = support::About { launcher: update::VISTA.to_owned(), game, card, system, extension, removed, dlls, ended, presets, pc, log_time, received };
            let done = send(&layer, &session, &install, reason, &about, &stop)
                .map(|sent| (log_time, sent))
                .map_err(|e| e.is::<support::Another>());
            let _ = tx.send(done);
        });
        self.logs_rx = Some(rx);
    }

    /// Writes the choices, with what another window of the launcher changed meanwhile.
    /// Where that fails the player is told, once until it works again: the file on the disk is still
    /// the one before, and the choices are only in this window.
    fn keep(&mut self) -> std::io::Result<()> {
        let was = self.s.clone();
        let done = play::keep(&mut self.s, &mut self.on_disk, &self.root.ini());
        self.brought_in(was);
        self.saved = self.s.clone();
        match &done {
            Ok(()) => self.unsaved = false,
            Err(e) => {
                if !std::mem::replace(&mut self.unsaved, true) {
                    self.say_with(&fmt(self.t("m_not_saved"), &[&e.to_string()]), Kind::Error, self.tr("Intentar de nuevo", "Tentar de novo", "Try again"), Then::Keep);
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
                let lacks = if play::has_agility(self.root.layer.as_ref()) { format!("\n\n{}", crate::pccheck::texts::CARD_NEEDS.get(self.lang)) } else { String::new() };
                let words = too_old.map_or_else(|| format!("{}\n\n{}{lacks}", crate::pccheck::texts::CARD_TOO_OLD.get(self.lang), self.t("m_card")), |card| system::too_old_words(&card, self.lang));
                if after { self.say_then(words, kind, Then::Nothing) } else { self.ask(format!("{words}\n\n{}", self.t("m_card_anyway")), kind, Then::Play(3)) }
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
        // (One the game starts with stands in nobody's way: a note, not a window.)
        if !found.refused && found.driver.maker == system::Maker::Amd {
            self.offer_better_driver();
            return;
        }
        // (Nor one of another maker, where the newer one is known by its number.)
        if !found.refused && let Some(wanted) = found.recommended() {
            let d = &found.driver;
            if self.quick.notes.iter().any(|n| matches!(n.act, Some((_, NoteAct::Do(Then::Page(_)))))) {
                return;
            }
            let line = fmt(self.tr("Tienes {0}. Recomendamos {1} o más nuevo.", "Você tem {0}. Recomendamos {1} ou mais novo.", "You have {0}. We recommend {1} or newer."), &[&found.version(), &wanted]);
            let act = (web(self.tr("Obtener el controlador", "Baixar o driver", "Get the driver")), NoteAct::Do(Then::Page(d.maker.page())));
            let never = (self.t("b_driver_never").to_owned(), NoteAct::Do(Then::DriverNever(d.version.clone())));
            self.put_note(Note { text: self.tr("Tu controlador gráfico es antiguo", "Seu driver de vídeo é antigo", "Your graphics driver is old").to_owned(), line, mark: Some(Mark::Better), act: Some(act), also: Some(never), ..Note::default() });
            return;
        }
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
        // Only the game's last run: after one that went on well since, it is old news. (Its log
        // is written within moments of the crash's own record; a later run writes it again.)
        if let Some(layer) = &self.root.layer
            && support::play_log_time(layer).is_some_and(|last| last > crash.when + 300)
        {
            return;
        }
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
        // What is known of it beyond its code, in a line: the whole of it is a press away.
        let line = match crash.files.as_slice() {
            [_, _, ..] => Some(fmt(self.tr("{0} archivos del juego están dañados.", "{0} arquivos do jogo estão danificados.", "{0} game files are damaged."), &[&crash.files.len().to_string()])),
            [_] => Some(self.tr("Un archivo del juego está dañado.", "Um arquivo do jogo está danificado.", "A game file is damaged.").to_owned()),
            [] => match (&crash.unopened, &crash.foreign) {
                (Some(services::Unopened::This(file) | services::Unopened::Perhaps(file)), _) => Some(fmt(self.tr("No pudo abrir {0}.", "Não conseguiu abrir {0}.", "It couldn't open {0}."), &[file])),
                (Some(_), _) => Some(self.tr("No pudo abrir uno de sus archivos.", "Não conseguiu abrir um dos arquivos dele.", "It couldn't open one of its files.").to_owned()),
                (None, _) if crash.memory.is_some() => Some(self.tr("Windows se quedó sin memoria.", "O Windows ficou sem memória.", "Windows ran out of memory.").to_owned()),
                (None, _) if crash.ram => Some(self.tr("Puede que la memoria (RAM) de este PC falle.", "A memória (RAM) deste PC pode estar com defeito.", "This PC's memory (RAM) may be faulty.").to_owned()),
                (None, Some(file)) => Some(fmt(self.tr("Estaba implicado {0}. Si vuelve a pasar, prueba sin él.", "{0} estava envolvido. Se acontecer de novo, tente sem ele.", "{0} was involved. If it happens again, try without it."), &[file])),
                _ => None,
            },
        };
        let memory = crash.files.is_empty() && crash.unopened.is_none() && crash.memory.is_some();
        let before = self.quick.notes.len();
        self.tell_crash_of(ask, &when, extension, to_send, line);
        // (Only while it is still too small: it may have been made larger since.)
        if memory && system::memory_warning(self.lang).is_some() {
            self.offer_page_file(before);
        }
    }
    /// A larger page file is what helps the crash told in note `i`: the way to it goes first. The question about the logs
    /// is in its details too.
    fn offer_page_file(&mut self, i: usize) {
        let act = (self.tr("Corregir el archivo de paginación", "Corrigir o arquivo de paginação", "Fix the page file").to_owned(), NoteAct::Do(Then::PageFile));
        if let Some(n) = self.quick.notes.get_mut(i) {
            let before = n.act.replace(act);
            n.also = n.also.take().or(before);
            n.foot = String::new();
        }
    }

    /// A crash (`when`) is said in passing, over the page's corner: nothing stops for it. Its button opens
    /// [`Self::crash_dialog`], with what is `said` of it and what there is to answer.
    #[cfg(test)]
    fn tell_crash(&mut self, said: String, when: &str, extension: bool, to_send: Option<String>) {
        self.tell_crash_of(said, when, extension, to_send, None);
    }
    /// [`Self::tell_crash`], with the `known` line of it where more than its code is known.
    fn tell_crash_of(&mut self, said: String, when: &str, extension: bool, to_send: Option<String>, known: Option<String>) {
        let short = fmt(self.tr("El juego se cerró con un error la última vez ({0}).", "O jogo fechou com um erro da última vez ({0}).", "The game closed with an error last time ({0})."), &[when]);
        let asks = to_send.is_some() && support::asks(&self.s);
        if asks {
            // The card on Home asks for the same: at the next start, not beside this.
            self.notice = false;
        }
        let label = if asks { self.tr("Enviar registros…", "Enviar logs…", "Send logs…") } else { self.tr("Detalles", "Detalhes", "Details") };
        let (line, code) = known.map(|line| (line, String::new())).or_else(|| self.reason_of(&said, None)).unwrap_or_default();
        let title = if said.contains(services::FULL_CRASH) {
            // (What the record says of it is English, for the log: the player reads this.)
            self.tr("Tu PC se reinició durante el juego.", "Seu PC reiniciou durante o jogo.", "Your PC restarted during the game.").trim_end_matches(['.', '\u{3002}'])
        } else if said.contains("0xcfffffff") || services::is_freeze(&said) { self.tr("El juego se congeló", "O jogo travou", "The game froze") } else { self.tr("El juego se cerró con un error", "O jogo fechou com um erro", "The game crashed") };
        let session = to_send.clone().filter(|_| asks);
        let whole = (label.to_owned(), NoteAct::Crash(Box::new((said, extension, to_send))));
        let details = (self.tr("Detalles", "Detalhes", "Details").to_owned(), whole.1);
        let mut n = Note { text: title.to_owned(), line, code, mark: Some(Mark::Fix), ..Note::default() };
        if let Some(session) = session {
            n.act = Some((self.tr("Enviar registros", "Enviar logs", "Send logs").to_owned(), NoteAct::Do(Then::SendOnce(session))));
            n.also = Some(details);
            n.foot = self.tr("Tus últimas sesiones, ajustes, notas de cierres y nombres de DLL sustituidas, sin tu usuario de Windows ni el nombre del PC. Se guardan 7 días.", "Suas últimas sessões, ajustes, notas de falhas e nomes de DLLs substituídas, sem o seu usuário do Windows nem o nome do PC. Ficam 7 dias.", "Your last sessions, settings, crash notes and names of replaced DLLs, without your Windows user or PC name. Kept 7 days.").to_owned();
        } else {
            n.act = Some(details);
        }
        let _ = short;
        self.put_note(n);
        self.offer_better_driver();
    }
    fn details_of(&self, title: &str, whole: String) -> (String, NoteAct) {
        (self.tr("Detalles", "Detalhes", "Details").to_owned(), NoteAct::Read(Box::new((title.to_owned(), whole))))
    }
    /// What the log's words or an exit code say of an end, for sure, in a few plain words, and the code it is known by: what
    /// happened, never why where the code does not tell. A lost card named in the log leads over the exception that came of it.
    fn reason_of(&self, said: &str, code: Option<u32>) -> Option<(String, String)> {
        let low = said.to_ascii_lowercase();
        let has = |c: u32| low.contains(&format!("{c:#010x}"));
        let known: [(u32, &'static str); 13] = [
            (0x887a_0020, self.tr("El controlador gráfico tuvo un error propio.", "O driver de vídeo teve um erro próprio.", "The graphics driver had an error of its own.")),
            (0x887a_0006, self.tr("La tarjeta gráfica dejó de responder.", "A placa de vídeo parou de responder.", "The graphics card stopped answering.")),
            (0x887a_0007, self.tr("La tarjeta gráfica se reinició.", "A placa de vídeo foi reiniciada.", "The graphics card was reset.")),
            (0x887a_0005, self.tr("El juego perdió la tarjeta gráfica.", "O jogo perdeu a placa de vídeo.", "It lost the graphics card.")),
            (0xc000_012d, self.tr("Windows se quedó sin memoria.", "O Windows ficou sem memória.", "Windows ran out of memory.")),
            (0xc000_0017, self.tr("Windows se quedó sin memoria.", "O Windows ficou sem memória.", "Windows ran out of memory.")),
            (0xc000_0135, self.tr("Falta un archivo que necesita.", "Falta um arquivo de que ele precisa.", "A file it needs is missing.")),
            (0xc000_007b, self.tr("Uno de sus archivos no es válido.", "Um dos arquivos dele não é válido.", "One of its files isn't valid.")),
            (0xc000_0374, self.tr("Sus datos en memoria se dañaron.", "Os dados dele na memória foram danificados.", "Its data in memory got damaged.")),
            (0xc000_0409, self.tr("Encontró un fallo grave y se detuvo.", "Encontrou uma falha grave e parou.", "It found a serious fault and stopped itself.")),
            (0xc000_00fd, self.tr("Una de sus tareas se quedó sin espacio.", "Uma das tarefas dele ficou sem espaço.", "One of its tasks ran out of working space.")),
            (0xcfff_ffff, self.tr("Su ventana dejó de responder.", "A janela dele parou de responder.", "Its window stopped answering.")),
            (0xc000_0005, self.tr("Usó memoria que no le correspondía.", "Usou memória que não podia usar.", "It used memory it wasn't allowed to.")),
        ];
        let text = |c: u32| known.iter().find(|k| k.0 == c).map(|k| (k.1.to_owned(), format!("0x{c:08X}")));
        if let Some((c, _)) = known.iter().find(|k| has(k.0)) {
            return text(*c);
        }
        if low.contains("device removed") || low.contains("did not reset") {
            return text(0x887a_0005);
        }
        code.and_then(text)
    }
    /// After a crash, where the driver is older than the one recommended: said beside it as worth doing, not as its cause.
    /// Nothing where it is recent, or where this is not known.
    fn offer_better_driver(&mut self) {
        let Some(d) = self.hw.as_ref().and_then(|h| h.driver.as_ref()).map(|f| f.driver.clone()).filter(|d| d.maker == system::Maker::Amd) else { return };
        let parts: Vec<u32> = d.version.split('.').filter_map(|p| p.parse().ok()).collect();
        let wanted = pccheck::limits::AMD_DRIVER;
        let told = self.s.get("driver_told") == format!("{}|never", d.version) || self.quick.notes.iter().any(|n| matches!(n.act, Some((_, NoteAct::Do(Then::Page(_))))));
        if told || parts.len() != 3 || !(19..=60).contains(&parts[0]) || parts.as_slice() >= wanted.as_slice() {
            return;
        }
        let wanted = wanted.map(|n| n.to_string()).join(".");
        let line = fmt(self.tr("Tienes {0}. Recomendamos {1} o más nuevo.", "Você tem {0}. Recomendamos {1} ou mais novo.", "You have {0}. We recommend {1} or newer."), &[&d.version, &wanted]);
        let act = (web(self.tr("Obtener el controlador", "Baixar o driver", "Get the driver")), NoteAct::Do(Then::Page(d.maker.page())));
        self.put_note(Note { text: self.tr("Tu controlador gráfico es antiguo", "Seu driver de vídeo é antigo", "Your graphics driver is old").to_owned(), line, mark: Some(Mark::Better), act: Some(act), also: Some((self.t("b_driver_never").to_owned(), NoteAct::Do(Then::DriverNever(d.version)))), ..Note::default() });
    }
    /// The one dialog after a crash: what is `said` of it; the question whether the logs may be sent, where
    /// they are still those of the crashed session `to_send` and the player has not settled that (see `support::asks`); with `extension`
    /// a box that turns RDNative off.
    fn crash_dialog(&mut self, said: String, extension: bool, to_send: Option<String>) {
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
            let labels = ["b_send_once", "b_send_always", "b_no"].map(|key| self.t(key).to_owned());
            self.ask_three(text, Kind::Warning, labels, Then::SendOnce(session), Then::SendAlways, Then::Nothing);
        } else {
            if hint {
                add(self.t("m_crash_zip"));
            }
            self.say_then(text, Kind::Warning, Then::Nothing);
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
        let told = self.s.get("full_told").split_once('|').map_or("", |(_, choices)| choices);
        let choices = told.split(',').filter(|c| !c.is_empty()).chain([now.as_str()]).collect::<Vec<_>>().join(",");
        self.s.set("full_told", format!("{when}|{choices}"));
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
        let _ = ask;
        let name = self.short_value("upscaler", &mode);
        let act = (fmt(self.tr("Usar {0}", "Usar {0}", "Use {0}"), &[&name]), NoteAct::Do(Then::Reco(vec![("upscaler", mode)])));
        let line = fmt(self.tr("{0} de {1} GB en uso. Un escalado más ligero evita los tirones.", "{0} de {1} GB em uso. Um upscaling mais leve evita as travadinhas.", "{0} of {1} GB in use. Lighter upscaling can stop the stutter."), &[&gb(used), &gb(budget)]);
        self.put_note(Note { text: self.tr("La memoria gráfica se llenó", "A memória da placa encheu", "Your graphics memory was full").to_owned(), line, mark: Some(Mark::Better), act: Some(act), ..Note::default() });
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
            // A first install: there is no version to be back on, and Home offers LumeGX as before.
            Some(Ok(version)) if version == "0.0.0" => {}
            Some(Ok(version)) => {
                let text = fmt(
                    self.tr(
                        "La actualización no terminó. Has vuelto a la {0}. Puedes actualizar de nuevo.",
                        "A atualização não terminou. Você voltou para a {0}. Dá para atualizar de novo.",
                        "The update didn't finish. You're back on {0}. You can update again.",
                    ),
                    &[&version],
                );
                self.say(text, Kind::Info);
            }
            Some(Err(e)) => {
                let text = fmt(
                    self.tr(
                        "La actualización se quedó a medias. Descarga LumeGX de nuevo y descomprímelo en esta carpeta; tus partidas y ajustes se quedan.\n\n{0}",
                        "A atualização parou no meio. Baixe o LumeGX de novo e extraia nesta pasta; seus saves e ajustes ficam.\n\n{0}",
                        "The update broke off halfway. Download LumeGX again and unpack it over this folder; your saves and settings stay.\n\n{0}",
                    ),
                    &[&format!("{e:#}")],
                );
                self.say_with(&text, Kind::Error, &web(self.tr("Descargar", "Baixar", "Download")), Then::Page(paths::RELEASE_LATEST));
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
        let files = self.display_files();
        profiles::Host {
            nvidia: self.has_nvidia,
            dlss: (files.dlss && self.has_rtx) || files.helix.is_some(),
            fsr: files.fsr,
            xess: files.xess_sr,
            vram_gb: self.hw.as_ref().map_or(0.0, |h| h.vram_gb),
            rt: self.hw.as_ref().is_some_and(|h| system::ray_queries(&h.gpu)),
        }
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
            ("fsr_version", _) if value == "helix" => Some("FSR 4.1 Lite (HelixSR)".to_owned()),
            ("fsr_version", _) if value == "helix-full" => Some("FSR 4.1 Full (HelixSR)".to_owned()),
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
        // (And the upscaler's list has a render size of its own in it, while that is the one in use.)
        let named = match key {
            "frame_generation" => Some(format!("{key}/{}/{}", self.s.get(key), self.s.get("upscaler"))),
            "upscaler" | "sharpening" => Some(format!("{key}/{}", self.s.get(key))),
            // (And these say what they come to with another setting.)
            "resolution" | "stream_budget" => Some(format!("{key}/{}", self.s.get("console"))),
            "world_lod" => Some(format!("{key}/{}", self.s.get("draw_scale"))),
            _ => None,
        };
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

    /// "F10 menu setting", with what that is: "F10 menu setting (70%)". Before the game was ever started it is 100%.
    fn as_set_in_game(&self, key: &str) -> String {
        let value = match (play::world_in_game(&self.s, self.root.layer.as_ref(), key).as_deref(), key) {
            (None | Some("default"), "world_lod") => self.draw_distance(),
            (None | Some("default"), _) => "100%".to_owned(),
            (Some(value), "world_lod") => self.name_of(key, value),
            (Some(value), _) => value.to_owned(),
        };
        format!("{} ({value})", self.t("beta_keep"))
    }
    /// The draw distance the game runs with, which the detail of what is far follows where it has no value of its own.
    fn draw_distance(&self) -> String {
        let value = match self.s.get("draw_scale") {
            "keep" => play::world_in_game(&self.s, self.root.layer.as_ref(), "draw_scale"),
            value => Some(value.to_owned()),
        };
        value.filter(|v| v != "default").unwrap_or_else(|| "100%".to_owned())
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
            "resolution" => std::iter::once(("default".to_owned(), format!("{} ({})", t("v_auto"), if self.s.get("console") == "series-s" { "1080p" } else { "4K" })))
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
                // One set on the slider under the list: where it stands among that upscaler's modes.
                let current = self.s.get("upscaler");
                if let Some((kind, size)) = self.render_size().filter(|_| !v.iter().any(|(value, _)| value == current)) {
                    let larger = |value: &str| value.split_once(' ').is_some_and(|(k, m)| k == kind && profiles::mode_percent(m).is_some_and(|n| n > size));
                    if let Some(at) = v.iter().rposition(|(value, _)| larger(value)) {
                        v.insert(at + 1, named(current.to_owned()));
                    }
                }
                v
            }
            "fsr_version" => {
                let mut v = vec![("newest".into(), t("v_newest")), ("3.1".into(), "FSR 3.1".into())];
                if play::helix_fsr_dir(self.root.layer.as_ref()).is_some() {
                    v.push(named("helix".into()));
                }
                if play::helix_fsr_full_dir(self.root.layer.as_ref()).is_some() && (self.full_fsr4() || self.s.get("fsr_version") == "helix-full") {
                    v.push(named("helix-full".into()));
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
                // The layer's default is none: one "Off", whichever of the two is kept.
                let off = if self.s.get(key) == "off" { "off" } else { "default" };
                let mut v = vec![(off.to_owned(), t("v_off_f"))];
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
                // (Where HelixSR is there without it, greyed: the row in "Components" gets it, on cards that have that row.)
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
                let series_s = self.s.get("console") == "series-s";
                let auto = self.hw.as_ref().and_then(|hw| play::auto_budget(hw.vram_gb, series_s));
                let auto = auto.map_or_else(|| t("v_auto"), |mb| format!("{} ({mb} MB)", t("v_auto")));
                let mut v = vec![("auto".into(), auto), ("default".into(), format!("{} ({} MB)", t("v_game_own"), play::own_budget(series_s)))];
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
            "audio_lock" => vec![("auto".into(), format!("{} ({})", t("v_auto"), t("v_off"))), ("on".into(), t("v_on")), ("off".into(), t("v_off"))],
            "world_lod" => vec![("keep".into(), self.as_set_in_game(key)), ("default".into(), format!("{} ({})", fmt(self.t("v_same_as"), &[self.t("world_draw")]), self.draw_distance())), named("0.5".into())],
            "draw_scale" | "crowd_density" | "traffic_density" => {
                let steps = if key == "draw_scale" { crate::settings::DRAW_STEPS } else { crate::settings::DENSITY_STEPS };
                std::iter::once(("keep".to_owned(), self.as_set_in_game(key))).chain(steps.iter().map(|s| ((*s).to_owned(), (*s).to_owned()))).collect()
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

    /// Files of two releases in the launcher's folder: asked about, until the player starts all the same.
    fn releases_in_the_way(&mut self) -> bool {
        let found = if self.mixed_ok { None } else { std::env::current_exe().ok().and_then(|me| crate::recovery::two_releases(&self.root, &me)) };
        let Some(files) = found else { return false };
        let ask = fmt(
            self.tr(
                "En esta carpeta hay archivos de dos versiones de LumeGX:\n\n{0}\n\nAsí el juego puede no iniciarse o fallar después. Descomprime de nuevo la versión completa sobre esta carpeta y deja que reemplace todos los archivos. Tus partidas y ajustes se quedan.\n\n¿Iniciar igualmente?",
                "Esta pasta tem arquivos de duas versões do LumeGX:\n\n{0}\n\nAssim o jogo pode não abrir ou falhar depois. Descompacte de novo a versão completa sobre esta pasta e deixe substituir todos os arquivos. Seus saves e ajustes ficam.\n\nAbrir mesmo assim?",
                "This folder holds files of two LumeGX releases:\n\n{0}\n\nThe game may not start like this, or may fail later. Unpack the whole release again over this folder and let it replace every file. Your saves and settings stay.\n\nStart anyway?",
            ),
            &[&files],
        );
        self.ask(ask, Kind::Warning, Then::MixedAnyway);
        true
    }

    /// The game is not whole in its folder: said, on the page where that is put right.
    fn game_in_the_way(&mut self) -> bool {
        let other = match self.game_state() {
            GameExe::Ok => return false,
            other => other,
        };
        self.page = 0;
        // (Each with the way on: the folder chosen again, or the one in the cloud opened to be kept on this PC.)
        let folder = self.tr("Elegir carpeta", "Escolher pasta", "Choose folder");
        match other {
            GameExe::Empty(n) => self.say_with(&fmt(self.t("m_game_empty"), &[&paths::format_bytes(n)]), Kind::Warning, folder, Then::PickFolder),
            GameExe::Cloud => self.say_with(self.t("m_game_cloud"), Kind::Warning, self.tr("Abrir carpeta", "Abrir pasta", "Open folder"), Then::Open(self.s.get("game_dir").trim().to_owned())),
            _ => self.say_with(self.t("m_folder"), Kind::Warning, folder, Then::PickFolder),
        }
        true
    }

    /// PLAY from its check `from` on: 0 the game's file, 1 the memory, 2 the Agility SDK and the card, 3
    /// a game already running, 4 NVIDIA's shader heap, 5 the experimental driver extension, 6 the start. A question
    /// stops it; its Yes goes on from the next check.
    fn play(&mut self, ctx: &egui::Context, from: u8) {
        if self.updating() || self.hub.restart.is_some() {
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
            let text = self.tr("Un momento. Las partidas aún se están copiando.", "Um momento. Os saves ainda estão sendo copiados.", "One moment. The saves are still being copied.");
            self.say(text, Kind::Info);
            return;
        }
        let Some(layer) = self.root.layer.clone() else { return };
        if from == 0 && (self.releases_in_the_way() || self.game_in_the_way()) {
            return;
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
            self.ask_with_files(1, ask, Then::Play(1));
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
                self.ask_with_files(bad.len(), ask, Then::FilesAnyway(crate::gamefiles::mark(&bad)));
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
                let labels = [self.tr("Desactivarlo e iniciar", "Desativar e abrir", "Turn it off and start").to_owned(), self.t("b_card_anyway").to_owned(), self.tr("Cancelar", "Cancelar", "Cancel").to_owned()];
                self.ask_three(fmt(self.t("m_mfg_missing"), &[&folder.display().to_string()]), Kind::Warning, labels, Then::MfgOff, Then::Play(1), Then::Nothing);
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
            // Windows makes no device without it: the download, not a start that must fail. (Wine
            // has a D3D12 of its own.)
            if system::on_wine() {
                self.page = 0;
                self.ask(self.t("m_agility"), Kind::Warning, Then::Play(3));
            } else {
                self.open_tab(0);
                self.offer_first();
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
        // The game reads the controls as it starts: a change of this very moment is written first.
        let dir = self.controls_dir();
        if let Err(e) = self.deck.keep(&dir, &mut self.s) {
            self.say(e.to_string(), Kind::Warning);
        }
        let _ = self.keep();
        // Nothing is sent while the game runs: an upload under way ends here, and its session
        // is sent after this one.
        self.logs_stop.store(true, std::sync::atomic::Ordering::Relaxed);
        self.logs_wait = None;
        self.end_cache_look();
        let presets = self.presets_said();
        let was = self.s.clone();
        let started = play::start(&mut self.s, &layer, self.go, Some(&presets));
        self.brought_in(was);
        // What the game's files hold now is kept with the choices.
        let _ = self.keep();
        match started {
            Ok(game) => {
                // The music makes way for the game.
                if let Some(audio) = self.audio.as_mut() {
                    audio.fade_out_and_rest(1.5);
                }
                self.hide_when_up = self.s.on("hide_on_play");
                self.quick.started_with = Some(self.play_rows());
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
                self.say_with(&fmt(self.t("m_failed"), &[&e.to_string()]), Kind::Error, self.tr("Intentar de nuevo", "Tentar de novo", "Try again"), Then::Play(0));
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
        } else if let Some(stop) = self.root.layer.as_ref().and_then(|l| rdnative::in_the_way(&l.bin)) {
            // What needs no yes is looked at before the caution is asked about.
            self.extension_refused(stop.words(), false);
        } else if !self.s.on("rdnative_agreed") {
            // In short what a yes must know; the whole of it (the first start's minutes, HDR) a press away.
            let (mut text, mut whole) = (self.t("m_rdn_warn_ask").to_owned(), self.t("m_rdn_warn").to_owned());
            if self.s.get("frame_generation").starts_with("xess ") {
                (text, whole) = (format!("{text}\n\n{}", self.t("rdn_xess")), format!("{whole}\n\n{}", self.t("rdn_xess")));
            }
            self.ask(text, Kind::Warning, Then::ExtensionOn);
            self.with_more(self.tr("Leer más", "Ler mais", "Read more"), whole);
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
            self.note(self.t("rdn_xess"));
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
                if checked.verdict == rdnative::Verdict::Warned {
                    self.say(text, Kind::Warning);
                } else if !own.is_empty() {
                    // (Something of the player's own stops counting: that is not said in passing.)
                    self.say(text, Kind::Info);
                } else {
                    // Nothing to answer: said in passing, with its check a press away.
                    let short = self.tr("RDNative activado desde el próximo inicio del juego.", "RDNative ligado a partir do próximo início do jogo.", "RDNative is on from the next start of the game.");
                    let more = self.tr("Detalles", "Detalhes", "Details");
                    self.note_with(short, more, NoteAct::Read(Box::new((self.t("rdn_name").to_owned(), text))));
                }
                return;
            }
            Ok(checked) => checked.words(),
            Err(stop) => stop.words(),
        };
        self.extension_refused(why, start);
    }

    /// It stays off, and why: with the file in its way one press away, selected in its folder.
    fn extension_refused(&mut self, why: (&'static str, String), start: bool) {
        let (key, file) = (why.0, why.1.clone());
        let why = fmt(self.t(why.0), &[&why.1]);
        self.put_extension_away();
        self.s.set("rdnative", "off");
        if start {
            self.ask(format!("{why}\n\n{}", self.t("rdn_start_without")), Kind::Warning, Then::Play(6));
        } else if let Some(bin) = self.root.layer.as_ref().map(|l| l.bin.clone()).filter(|_| matches!(key, "rdn_other" | "rdn_loader")) {
            let there = bin.join(&file);
            let then = if there.is_file() { Then::Show(there.display().to_string()) } else { Then::Open(bin.display().to_string()) };
            self.ask(why, Kind::Warning, then);
            let (yes, no) = (self.tr("Abrir la carpeta", "Abrir a pasta", "Open the folder"), self.t("b_ok").to_owned());
            self.answers(yes, Some(&no), false);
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
        // (Read before the next start: a window.)
        let key = if rdnative::waits_for_restart(&self.s) { "m_rdn_lost" } else { "m_rdn_lost_since" };
        self.say_then(self.t(key), Kind::Warning, Then::Nothing);
        true
    }

    fn remove_extension(&mut self) {
        if paths::game_running() {
            self.say(self.t("m_close_game"), Kind::Warning);
            return;
        }
        let Some(layer) = self.root.layer.clone().filter(|_| !self.extension_busy()) else { return };
        let version = rdnative::installed(&layer.bin).map(|have| have.version).filter(|_| self.shares_a_removal());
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
        let done = rdnative::remove(&layer, rdnative::data().as_deref(), rdnative::shared().as_deref());
        match (&done, version) {
            // Its logs wait for the upload that says so.
            (Ok(()), Some(version)) => self.s.set("rdnative_gone", version),
            (Ok(()), None) => rdnative::drop_logs(&layer.home.join("logs"), false),
            _ => {}
        }
        let _ = self.keep();
        self.refresh_components();
        match done {
            Ok(()) => self.say(self.t("rdn_removed"), Kind::Info),
            Err(e) => self.say(format!("{e:#}"), Kind::Warning),
        }
        self.send_logs();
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
            self.say_with(self.t("m_share_no_game"), Kind::Warning, self.tr("Elegir carpeta", "Escolher pasta", "Choose folder"), Then::PickFolder);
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
                self.say_with(self.t("m_share_no_game"), Kind::Warning, self.tr("Elegir carpeta", "Escolher pasta", "Choose folder"), Then::PickFolder);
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
        // (Nothing is shown of them either: there is nothing to do about them.)
        if r.verdict == Verdict::Note {
            self.s.set("check_seen", &settings_check::fingerprint(r));
            return;
        }
        // Nor does a variable this build does not read stand in anybody's way (one for a newer build, taken from its
        // notes): a note in the corner, which leaves it by default and can take it out. Not a window.
        let unread = settings_check::unknown_variables(r);
        if !unread.is_empty() && r.faults.iter().all(|f| matches!(f.kind, K::Unknown | K::Variable)) {
            let head = if unread.len() > 3 { format!("{} {}", unread[..3].join(", "), fmt(self.t("chk_more"), &[&(unread.len() - 3).to_string()])) } else { unread.join(", ") };
            if !self.quick.notes.iter().any(|n| n.text == head) {
                let leave = (self.t("chk_leave").to_owned(), NoteAct::Do(Then::CheckLeave(settings_check::fingerprint(r))));
                let remove = (self.t("chk_vars_remove").to_owned(), NoteAct::Do(Then::CheckFix(false, unread)));
                self.put_note(Note { text: head, line: self.t("chk_vars_only").to_owned(), mark: Some(Mark::Know), act: Some(leave), also: Some(remove), ..Note::default() });
            }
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
        // How many, in short; which of them, a press away.
        self.ask_three(
            fmt(self.t("chk_short"), &[&shown.len().to_string()]),
            Kind::Question,
            [first, second, leave],
            Then::CheckFix(first_reset, vars.clone()),
            Then::CheckFix(!first_reset, vars),
            Then::CheckLeave(hash),
        );
        self.with_more(self.tr("Mostrarlos", "Mostrar", "Show them"), lines.join("\n"));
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
        if self.task.is_some() || self.hub.restart.is_some() || self.extension_rx.is_some() {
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
                deps::begin();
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
                    let _ = tx.send(update::install(&root, &release, &p).map(|new| if new { Vec::new() } else { vec![SAME_LAUNCHER.to_owned()] }).map_err(|e| format!("{e:#}")));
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
        self.a_session_begins();
    }
    /// The logs of the one before are its own no more: what offers to send them goes.
    fn a_session_begins(&mut self) {
        self.quick.notes.retain(|n| !matches!(n.act, Some((_, NoteAct::Do(Then::SendOnce(_))))));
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
        let asked = (self.dialogs.len(), self.quick.notes.len());
        self.offer_crash();
        // (One message for one crash.)
        if (self.dialogs.len(), self.quick.notes.len()) != asked {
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
            let title = self.tr("El juego no pudo volver a abrirse", "O jogo não conseguiu abrir de novo", "The game couldn't start again");
            let whole = fmt(self.t("restart_failed"), &[&said]);
            let act = (self.tr("Intentar de nuevo", "Tentar de novo", "Try again").to_owned(), NoteAct::Do(Then::Play(0)));
            self.put_note(Note { text: title.to_owned(), line: said.chars().take(120).collect(), mark: Some(Mark::Fix), act: Some(act), also: Some(self.details_of(title, whole)), ..Note::default() });
        } else if short {
            let said = self.root.layer.as_ref().and_then(services::last_words).unwrap_or_default();
            let number = code.map(|c| c as u32);
            let code = number.map_or_else(|| "?".to_owned(), |c| format!("{c:#010x}"));
            let text = fmt(
                self.tr(
                    "El juego se cerró nada más abrirse (código {0}).\n\n{1}\n\nEl registro está en logs\\play.log.",
                    "O jogo fechou logo ao abrir (código {0}).\n\n{1}\n\nO registro está em logs\\play.log.",
                    "The game closed as soon as it opened (code {0}).\n\n{1}\n\nIts log is logs\\play.log.",
                ),
                &[&code, &said],
            );
            // (What the log says of a lost card leads over the exception that came after it.)
            let (line, shown) = self.reason_of(&said, number).unwrap_or_default();
            let title = self.tr("El juego se cerró nada más abrirse", "O jogo fechou logo ao abrir", "The game closed right after opening");
            let act = self.details_of(title, text);
            self.put_note(Note { text: title.to_owned(), line, code: if shown.is_empty() { code } else { shown }, mark: Some(Mark::Fix), act: Some(act), ..Note::default() });
            self.offer_better_driver();
        }
        self.offer_lighter();
    }

    /// The window the launcher hid for the game, back and in front. One the player brought back
    /// meanwhile is left where it is.
    fn come_back(&mut self, ctx: &egui::Context) {
        if !std::mem::take(&mut self.hidden) {
            return;
        }
        self.quick.trim_due = None;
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
        self.refresh_components();
        self.forget_cache();
        self.rebar = None;
        // (Where another window or Steam started it.)
        if let Some(layer) = &self.root.layer {
            rdnative::after_run(layer, rdnative::data().as_deref());
        }
        let was = self.s.clone();
        play::take_in_others(&mut self.s, &mut self.on_disk, &self.root.ini());
        play::sync_from_game(&mut self.s, self.root.layer.as_ref());
        self.brought_in(was);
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
                    self.quick.hide_frame = ctx.cumulative_frame_nr();
                    // Out of the game's way: nothing is drawn, and its pictures and memory are given back.
                    self.rest();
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
            if !self.game_was_running && running {
                self.a_session_begins();
            }
            if !self.game_was_running && running && let Some(audio) = self.audio.as_mut() {
                audio.fade_out_and_rest(1.5);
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

    /// Tells the player who said "Send this time" to `session` that it is sent later, once.
    fn say_later(&mut self, session: &str) {
        if !self.s.get("logs_once").ends_with(support::TOLD) {
            self.s.set("logs_once", format!("{session}{}", support::TOLD));
            self.say(self.t("m_send_later"), Kind::Info);
        }
    }

    fn poll_logs(&mut self) {
        if let Some(rx) = &self.logs_rx
            && let Ok(done) = rx.try_recv()
        {
            self.logs_rx = None;
            let once = support::once(&self.s) == self.logs_session && !self.logs_session.is_empty();
            let told = std::mem::take(&mut self.logs_gone);
            // Removed while another upload was under way: told next.
            let next = !told && done.is_ok() && !self.s.get("rdnative_gone").is_empty();
            if told && matches!(done, Ok((_, support::Sent::Received(_) | support::Sent::NotWanted))) {
                self.removal_told();
            }
            match done {
                // Received, or not needed: done either way, and not offered again.
                Ok((t, sent @ (support::Sent::Received(_) | support::Sent::NotWanted))) => {
                    self.s.set("logs_sent", t.to_string());
                    // What the intake has now is not sent again as an old log.
                    let took = matches!(sent, support::Sent::Received(_));
                    if let support::Sent::Received(runs) = sent {
                        let there = self.root.layer.as_ref().map(|l| support::runs_on_disk(&l.home)).unwrap_or_default();
                        self.s.set("logs_runs", support::remembered(self.s.get("logs_runs"), &runs, &there));
                    }
                    if once {
                        self.s.set("logs_once", "");
                        self.say(
                            if took {
                                self.tr("Registros enviados. ¡Gracias!", "Logs enviados. Obrigado!", "Logs sent. Thank you!")
                            } else {
                                self.tr("Esta vez no hacían falta los registros. ¡Gracias!", "Desta vez os logs não eram necessários. Obrigado!", "The logs weren't needed this time. Thank you!")
                            },
                            Kind::Info,
                        );
                    }
                }
                // Not now: it stays unsent, and one the player asked for is said to go later, not to have failed.
                Ok((_, held)) => {
                    if let support::Sent::Later(minutes) = held {
                        self.s.set("logs_later", (paths::unix_now() + i64::from(minutes) * 60).to_string());
                    }
                    if once {
                        let session = self.logs_session.clone();
                        self.say_later(&session);
                    }
                }
                // The yes was for the session before: over.
                Err(true) if once => {
                    self.s.set("logs_once", "");
                }
                // A failed upload is tried again when the launcher next opens, quietly: the player can do nothing about it.
                Err(_) => {}
            }
            if next {
                self.send_logs();
            }
        }
    }

    /// The card, once it has been read.
    fn take_card(&mut self) {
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
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        // Another page was opened meanwhile.
        if self.page != 0 {
            self.beckon = None;
        }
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
        self.take_card();
        self.poll_pc(ctx);
        if self.frames >= 3 {
            self.send_waiting(ctx);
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
        self.count_down(ctx);
        let finished = self.task.as_ref().and_then(|t| match t.done.try_recv(){ Ok(r)=>Some(r),Err(std::sync::mpsc::TryRecvError::Disconnected)=>Some(Err("Update worker stopped".into())),Err(_)=>None });
        if let Some(result) = finished {
            let task = self.task.take();
            if matches!(task.as_ref().map(|t| &t.work), Some(Work::Deps(_) | Work::Update(_))) {
                self.refresh_components();
            }
            match (task.map(|t| t.work), result) {
                (Some(Work::Update(rel)), Ok(said)) => {
                    self.installed(&rel);
                    if said.iter().any(|s| s == SAME_LAUNCHER) {
                        self.goes_on();
                    } else {
                        self.take_in(false);
                        // Told first: a window that closes by itself looks like one that broke.
                        self.hub.restart = Some(std::time::Instant::now() + RESTARTS_IN);
                    }
                }
                // The player's own doing: said where the button was, with nothing to answer.
                (Some(Work::Update(_)), Err(_)) if crate::recovery::cancelled() => self.hub.cancelled = true,
                // Said in passing, and kept where the update was asked for, with a way to try again.
                (Some(Work::Update(rel)), Err(e)) => {
                    let whole = fmt(self.t("m_update_bad"), &[&e]);
                    self.say_with(&whole, Kind::Warning, self.tr("Intentar de nuevo", "Tentar de novo", "Try again"), Then::Update(rel.clone()));
                    // What it did not change first; why is a press away.
                    let head = self.t("m_update_bad").split("{0}").next().unwrap_or_default().trim_end_matches([' ', ':', '\u{ff1a}', '\u{a0}', '\u{202f}']).to_owned();
                    let have = if rel.vista { update::VISTA.to_owned() } else { self.root.version.replace("-beta.", " beta ") };
                    let line = fmt(self.tr("Sigues en la {0}.", "Você continua na {0}.", "You're still on {0}."), &[&have]);
                    let details = self.details_of(&head, whole);
                    if let Some(n) = self.quick.notes.last_mut() {
                        (n.text, n.line, n.also) = (head, line, Some(details));
                    }
                    self.hub.failed = Some((rel, e));
                }
                // Its size on its row read again.
                (Some(Work::ClearCache), _) => self.forget_cache(),
                (Some(Work::ClearOld), done) => {
                    self.forget_cache();
                    // As counted, not as it was estimated.
                    if let Ok([files, gb]) = done.as_deref() {
                        self.say(fmt(self.t("m_clear_old_done"), &[files, gb]), Kind::Info);
                    }
                }
                // The player's own doing.
                (Some(Work::Deps(_)), Err(_)) if deps::cancelled() => {
                    self.swaps_rx = Self::check_swaps(&self.root);
                    self.extension_new = false;
                    self.say(self.tr("Cancelado.", "Cancelado.", "Cancelled."), Kind::Info);
                }
                (Some(Work::Deps(_)), Err(e)) => {
                    self.swaps_rx = Self::check_swaps(&self.root);
                    self.extension_not_got(e);
                }
                (Some(Work::Deps(sets)), Ok(_)) if sets.contains(&deps::Set::RdNative) && std::mem::take(&mut self.extension_new) => {
                    self.s.set("rdnative_agreed", "off");
                    self.turn_extension_on();
                }
                (Some(Work::Deps(sets)), Ok(lines)) => {
                    self.swaps_rx = Self::check_swaps(&self.root);
                    // Said in passing: where its files went is a press away.
                    // (As "Components" lists them: two of them are HelixSR's.)
                    let names: Vec<String> = sets.iter().map(|s| self.part_name(set_key(*s))).collect();
                    let said = fmt(self.t("m_deps_done"), &[&names.join(", ")]);
                    let label = self.tr("Detalles", "Detalhes", "Details");
                    self.note_with(said.clone(), label, NoteAct::Read(Box::new((said, lines.join("
")))));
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
                Some((_, Err(None))) => self.say_with(self.t("m_share_no_game"), Kind::Warning, self.tr("Elegir carpeta", "Escolher pasta", "Choose folder"), Then::PickFolder),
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
                    let was = self.s.clone();
                    let extra = settings_check::without_variables(self.s.get("extra"), &vars);
                    self.s.set("extra", extra);
                    self.s.set("check_seen", "");
                    // What the files hold now is the launcher's, so that PLAY keeps it.
                    play::sync_from_game(&mut self.s, self.root.layer.as_ref());
                    self.brought_in(was);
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

    fn keys(&mut self, ctx: &egui::Context) -> bool {
        // Nothing behind what lies over the window hears a key: not PLAY, and not the tabs.
        if self.reading.is_some() || self.quick.reader.is_some() || !self.dialogs.is_empty() || self.browser.is_some() || self.folder_rx.is_some() {
            return false;
        }
        let play_now = self.quick_keys(ctx);
        let mut play = false;
        ctx.input(|i| {
            if i.modifiers.ctrl && !i.modifiers.alt {
                let keys = [egui::Key::Num1, egui::Key::Num2, egui::Key::Num3, egui::Key::Num4, egui::Key::Num5, egui::Key::Num6, egui::Key::Num7];
                for (n, k) in keys.iter().enumerate() {
                    if i.key_pressed(*k) {
                        self.open_tab(n);
                    }
                }
                if i.key_pressed(egui::Key::PageDown) {
                    self.page = page_beside(self.page, 1);
                }
                if i.key_pressed(egui::Key::PageUp) {
                    self.page = page_beside(self.page, -1);
                }
            } else if i.events.iter().any(is_enter) {
                play = true;
            }
        });
        play_now || play && self.quick.pop.is_none() && !ctx.egui_wants_keyboard_input() && !egui::Popup::is_any_open(ctx) && self.task.is_none() && self.dialogs.is_empty() && self.folder_rx.is_none() && self.beckon.is_none()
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

/// A dialog's heading, and the rest of its words. The heading is its question where it begins with one, else
/// its first short paragraph where more follow; a single paragraph is all heading.
fn question(text: &str) -> (&str, String) {
    const LONG: usize = 140;
    let text = text.trim();
    let (first, more) = text.split_once("\n\n").unwrap_or((text, ""));
    let end = first.char_indices().find(|(_, ch)| matches!(ch, '?' | '\u{ff1f}')).map(|(i, ch)| i + ch.len_utf8());
    let short = |s: &str| s.chars().count() <= LONG && !s.contains('\n');
    if let Some((head, rest)) = end.map(|end| first.split_at(end)).filter(|(head, rest)| short(head) && !(rest.trim().is_empty() && more.is_empty())) {
        let rest = [rest.trim(), more.trim()].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join("\n\n");
        return (head, rest);
    }
    match (short(first), more.is_empty()) {
        (true, _) => (first, more.to_owned()),
        (false, _) => ("", text.to_owned()),
    }
}

/// A dialog's words under its heading: lines that begin with "- " as points, and none of it marked by a
/// drag of the mouse.
fn dialog_text(ui: &mut egui::Ui, text: &str) {
    let words = |s: &str| egui::Label::new(RichText::new(s).font(body()).color(c::TEXT())).wrap().selectable(false);
    for (i, part) in text.split("\n\n").filter(|p| !p.trim().is_empty()).enumerate() {
        if i > 0 {
            ui.add_space(8.);
        }
        for line in part.lines() {
            let line = line.trim_end();
            match line.trim_start().strip_prefix("- ") {
                Some(point) => {
                    ui.horizontal_top(|ui| {
                        ui.add(egui::Label::new(RichText::new("\u{2022}").font(body()).color(c::SUB())).selectable(false));
                        ui.add(words(point));
                    });
                }
                None => {
                    ui.add(words(line));
                }
            }
        }
    }
}

/// Where something of `size` stands beside `from`, in `room`: in the page's other half, about the middle of
/// `from`; else under or over it. None where it has room at neither.
fn beside(room: Rect, from: Rect, size: egui::Vec2) -> Option<Pos2> {
    const OFF: f32 = 24.;
    let y = (from.center().y - size.y / 2.).min(room.bottom() - size.y).max(room.top());
    if room.left() + size.x + OFF <= from.left() + 8. {
        Some(pos2(from.left() - OFF - size.x, y))
    } else if from.right() + OFF + size.x <= room.right() + 8. {
        Some(pos2(from.right() + OFF, y))
    } else {
        let x = (from.right() - size.x).max(room.left());
        [from.bottom() + 8., from.top() - 8. - size.y].into_iter().find(|y| *y >= room.top() && *y + size.y <= room.bottom()).map(|y| pos2(x, y))
    }
}

fn button(ui: &mut egui::Ui, s: &str, primary: bool, min_width: f32, height: f32) -> egui::Response {
    let enabled = ui.is_enabled();
    let (fill, stroke, color) = if primary {
        // As the kit's `main_button`: what a press goes ahead with looks the same everywhere.
        (if enabled { c::CORAL() } else { c::OFF() }, Stroke::NONE, if enabled { c::ON_CORAL() } else { c::DIM() })
    } else {
        (if enabled { c::FIELD() } else { c::FIELD_OFF() }, Stroke::new(1.0, c::FIELD_LINE()), if enabled { c::TEXT() } else { c::DIM() })
    };
    let b = egui::Button::new(RichText::new(s).color(color).font(if primary { cond(11.5) } else { body() }))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(if primary { 6 } else { 5 }))
        .min_size(vec2(min_width, height));
    let r = ui.add(b);
    // Its fill is given, and egui then keeps it for every state: the pointer over it and the press
    // are shown here.
    if enabled && (r.hovered() || r.is_pointer_button_down_on()) {
        let over = if r.is_pointer_button_down_on() { Color32::from_black_alpha(50) } else { c::haze(if primary { 38 } else { 26 }) };
        ui.painter().rect_filled(r.rect, CornerRadius::same(if primary { 6 } else { 5 }), over);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    r
}

/// An information bar (`warn`: the warning's colour and glyph).
fn banner(ui: &mut egui::Ui, s: &str, warn: bool) {
    egui::Frame::new().fill(c::CARD()).corner_radius(CornerRadius::same(12)).inner_margin(egui::Margin { left: 44, right: 16, top: 11, bottom: 11 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add(egui::Label::new(RichText::new(s).font(desc()).color(c::BANNER_TEXT())).wrap());
        let r = ui.min_rect();
        let outer = r.expand2(vec2(0.0, 11.0));
        let left = outer.left() - 44.0;
        ui.painter().rect_filled(Rect::from_min_size(pos2(left, outer.top() + 6.0), vec2(3.0, outer.height() - 12.0)), 1.0, if warn { c::WARN() } else { c::SUB() });
        paint_text(ui, pos2(left + 24.0, outer.center().y), Align2::CENTER_CENTER, if warn { "\u{E7BA}" } else { "\u{E946}" }, icon(11.0), if warn { c::WARN() } else { c::SUB() });
    });
    ui.add_space(4.0);
}


include!("highlights.rs");
include!("interior.rs");
include!("snapshots.rs");
impl eframe::App for App {
    /// What the live scenes made on the graphics card is given back with the window.
    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        if let Some(gl) = gl {
            self.sky.card.gone(gl);
            self.quick.cards_left.iter().for_each(|card| card.gone(gl));
        }
    }
    /// Nothing behind what is drawn: a rounded window's margin and corners are seen through.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.; 4]
    }
    /// Called before every drawing, and alone where Windows lost the one asked for: the page that
    /// looks at the achievements' file would then sleep until the mouse came by.
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // A minimized window is drawn as it comes back, and looks then.
        if self.page == TROPHIES && ctx.input(|i| i.viewport().minimized) != Some(true) {
            ctx.request_repaint_after(TROPHIES_LOOK);
        }
        // Minimized, only this runs: the music makes way for a game started from elsewhere, and one
        // started here is seen to end.
        if ctx.input(|i| i.viewport().minimized) == Some(true) {
            self.hold_close(ctx);
            self.look_at_game(ctx);
            // (Put to rest while the window is down already: it draws nothing that could give this back.)
            if let Some(gl) = frame.gl() {
                self.quick.cards_left.drain(..).for_each(|card| card.gone(gl));
            }
            if self.logs_wait.is_some() {
                self.take_card();
                self.poll_pc(ctx);
                self.send_waiting(ctx);
            }
            if self.audio.as_mut().is_some_and(|a| a.tick()) {
                ctx.request_repaint_after(std::time::Duration::from_millis(30));
            } else if self.game_rx.is_none() {
                ctx.request_repaint_after(GAME_LOOK);
            }
        }
        // A little after it hid for a game, what the last picture let go is given back to Windows too.
        if let Some(at) = self.quick.trim_due {
            let left = std::time::Duration::from_secs(3).saturating_sub(at.elapsed());
            if left.is_zero() {
                self.quick.trim_due = None;
                if self.hidden && ctx.input(|i| i.viewport().minimized) == Some(true) {
                    trim_memory();
                }
            } else {
                ctx.request_repaint_after(left);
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
        self.free_cards(&ctx);
        // The Enter that ends the opening is the opening's: it is not PLAY too.
        let opening = !self.intro_done;
        // A key pressed for a binding on Controls is that binding's alone.
        // Those pressed in the folder window are its own too.
        let enter = !self.deck.listening() && self.browser.is_none() && self.keys(&ctx) && !opening;
        // Hidden for a game: one empty picture, with which the card lets the window's go. Brought
        // back by the player meanwhile, it is the launcher again, and stays where it was put.
        // eframe can skip ui entirely while minimized. A later visible frame is
        // sufficient evidence of a restore, even when no minimized pass ran.
        if self.hidden && self.game_was_running
            && ctx.cumulative_frame_nr() != self.quick.hide_frame
            && ctx.input(|i| i.viewport().minimized) == Some(false)
        {
            self.come_back(&ctx);
        }
        if !(self.hidden && self.game_was_running) {
            self.shell(ui,&ctx);
        }
        if let Some(audio) = self.audio.as_mut() {
            if audio.tick() {
                ctx.request_repaint();
            } else if audio.goes_to_rest() {
                ctx.request_repaint_after(std::time::Duration::from_millis(500));
            }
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
        self.show_browser(&ctx);
        self.show_reading(&ctx);
        if let Some(then) = self.show_dialog(&ctx) {
            self.run(then, &ctx);
            ctx.request_repaint();
        }
        self.top_stays(&ctx);
        let now = ctx.input(|i| i.focused);
        let focused = now && !std::mem::replace(&mut self.focused, now);
        if focused {
            self.rebar = None;
            self.pc_seen_again(&ctx);
        }
        // (Choices that could not be saved are tried again when the player comes back to the window.)
        if self.s != self.saved || (focused && self.unsaved) {
            let _ = self.keep();
        } else if focused {
            self.refresh_components();
            // Back to this window: what another one changed meanwhile shows here.
            let was = self.s.clone();
            play::take_in_others(&mut self.s, &mut self.on_disk, &self.root.ini());
            self.brought_in(was);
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
        assert!(!tells_full("200|fsr quality,fsr balanced", 300, "fsr quality"), "told of before the last change");
    }

    /// Only the answer to its warning turns it on.
    #[test]
    fn smoother_frame_generation_is_turned_on_by_the_answer_to_its_warning() {
        let (mut app, ctx) = app("fg-queue");
        app.ask(fmt(app.t("m_fg_queue"), &[app.t("fg_queue_warn")]), Kind::Warning, Then::FgQueue);
        assert!(app.dialogs[0].text.contains("overlays") && app.dialogs[0].text.ends_with("Turn it on?"));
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
        app.tell_crash("It closed.".into(), "now", false, Some("a session".into()));
        app.note_details();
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
    /// Windows out of memory: the note leads to the page file's line in the PC check, and keeps its details.
    #[test]
    fn a_crash_for_want_of_memory_leads_to_the_page_file() {
        let (mut app, ctx) = app("page-file");
        app.quick.notes.clear();
        app.tell_crash_of("0xc000012d".into(), "2026-12-30 20:00", false, None, None);
        app.offer_page_file(0);
        let n = &app.quick.notes[0];
        assert!(matches!(&n.act, Some((_, NoteAct::Do(Then::PageFile)))));
        assert!(matches!(&n.also, Some((_, NoteAct::Crash(_)))));
        app.run(Then::PageFile, &ctx);
        assert!(app.quick.pop == Some(Pop::PcCheck) && app.quick.pc.open == Some(PcLine::Setup(pccheck::LineKind::PageFile)));
    }

    /// A note's buttons and its code stand beside each other in every language, none over the other or past its edge.
    #[test]
    fn a_notes_buttons_and_code_have_room_in_every_language() {
        let (mut app, ctx) = app("note-room");
        for lang in Lang::ALL {
            app.lang = lang;
            app.quick.notes.clear();
            app.tell_crash_of("0xc000012d".into(), "2026-12-30 20:00", false, None, None);
            app.offer_page_file(0);
            let n = app.quick.notes.remove(0);
            let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(1200., 700.));
            let mut out = None;
            for _ in 0..3 {
                let mut frame = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                    App::notice(ui.ctx(), egui::Id::unique("room"), pos2(1100., 600.), 1., &n, true, None);
                });
                frame.textures_delta.clear();
                out = Some(frame);
            }
            let at = |words: &str| {
                let shapes = &out.as_ref().unwrap().shapes;
                shapes.iter().find_map(|s| match &s.shape { egui::Shape::Text(t) if t.galley.text() == words => Some(t.galley.rect.translate(t.pos.to_vec2())), _ => None })
            };
            let (act, also, code) = (at(&n.act.as_ref().unwrap().0), at(&n.also.as_ref().unwrap().0), at(&n.code));
            let (Some(act), Some(also), Some(code)) = (act, also, code) else { panic!("{lang:?}: not all drawn") };
            assert!(act.right() + 10. < also.left() && also.right() + 6. < code.left() && code.right() < 1100., "{lang:?}: {act:?} {also:?} {code:?}");
        }
    }

    /// Files of the game missing before PLAY: how many, in short; which ones a press away; nothing starts by itself.
    #[test]
    fn missing_game_files_are_counted_and_named_a_press_away() {
        let (mut app, _ctx) = app("files-short");
        app.dialogs.clear();
        app.ask_with_files(3, "a.rpf\nb.rpf\nc.rpf".into(), Then::FilesAnyway("mark".into()));
        let d = &app.dialogs[0];
        assert!(d.text.contains(": 3") && !d.text.contains("a.rpf"), "{}", d.text);
        assert!(d.more.as_ref().is_some_and(|m| m.1.contains("a.rpf")));
        assert!(matches!((&d.yes, &d.no), (Then::FilesAnyway(_), Then::Nothing)));
    }

    /// A variable this build does not read (one for a newer build) is a note in the corner that leaves it by
    /// default, and no window; with a real fault beside it, the question as before.
    #[test]
    fn a_variable_this_build_does_not_read_is_a_note_and_no_window() {
        use settings_check::{Finding, Kind as K, Report, Verdict};
        let (mut app, _ctx) = app("unread-variable");
        app.dialogs.clear();
        app.quick.notes.clear();
        let variable = Finding { kind: K::Variable, file: String::new(), line: 0, key: "LARP_RT_STAYS_MAPPED".into(), value: "1".into() };
        let only = Report { faults: vec![variable.clone()], set: 3, untested: 0, verdict: Verdict::Clean };
        app.ask_check(&only);
        app.ask_check(&only);
        assert!(app.dialogs.is_empty(), "no window");
        assert_eq!(app.quick.notes.len(), 1, "and said once");
        let n = &app.quick.notes[0];
        assert_eq!((n.text.as_str(), n.line.as_str()), ("LARP_RT_STAYS_MAPPED", app.t("chk_vars_only")));
        assert!(matches!(&n.act, Some((word, NoteAct::Do(Then::CheckLeave(_)))) if word == app.t("chk_leave")));
        assert!(matches!(&n.also, Some((word, NoteAct::Do(Then::CheckFix(false, vars)))) if word == app.t("chk_vars_remove") && vars == &["LARP_RT_STAYS_MAPPED".to_owned()]));
        app.quick.notes.clear();
        let value = Finding { kind: K::Value, file: "settings.ini".into(), line: 4, key: "fsr".into(), value: "x".into() };
        app.ask_check(&Report { faults: vec![variable, value], set: 3, untested: 0, verdict: Verdict::Clean });
        assert!(app.dialogs.len() == 1 && app.quick.notes.is_empty(), "a value the game does not take is still asked about");
    }

    #[test]
    fn an_old_driver_is_told_of_once_and_not_in_the_way() {
        let (mut app, ctx) = app("old-driver");
        let found = |version: &str| {
            let driver = system::Driver { card: "AMD Radeon RX 5700 XT".into(), version: version.into(), maker: system::Maker::Amd, date: None };
            Some(drivers::Found::of(driver, false))
        };
        let hw = |version: &str| Hardware { gpu: "AMD Radeon RX 5700 XT".into(), vram_gb: 8., screen_w: 1920, screen_h: 1080, ram_gb: 16., cpu_name: None, card_asked: true, card_refused: false, refused: Vec::new(), too_old: None, driver: found(version) };
        (app.hw, app.frames, app.driver_waits) = (Some(hw("24.3.1")), 4, true);
        app.dialogs.clear();
        app.play_first = true;
        app.offer_driver();
        assert!(app.dialogs.is_empty(), "a start from Steam goes first");
        app.play_first = false;
        app.say_then("another", Kind::Info, Then::Nothing);
        app.offer_driver();
        assert!(app.dialogs.len() == 1 && app.driver_waits, "one thing at a time");
        app.dialogs.clear();
        // (Not over the game, should it run beside this test.)
        if paths::game_running() {
            return;
        }
        app.offer_driver();
        assert!(app.dialogs.is_empty(), "the game starts with it: nothing to answer first");
        let n = app.quick.notes.pop().unwrap();
        assert_eq!((n.act.unwrap().0.as_str(), n.also.unwrap().0.as_str()), (web("Get the driver").as_str(), "Don't tell me again"));
        assert!(n.line.contains("24.3.1") && n.line.contains("26.11.2 or newer"));
        app.driver_waits = true;
        app.offer_driver();
        assert!(app.quick.notes.is_empty(), "told already");
        app.run(Then::DriverNever("24.3.1".into()), &ctx);
        assert_eq!(app.s.get("driver_told"), "24.3.1|never");
        for (version, asks) in [("24.3.1", 0), ("26.12.1", 0), ("24.8.1", 1)] {
            (app.hw, app.driver_waits) = (Some(hw(version)), true);
            app.offer_driver();
            assert_eq!((app.dialogs.len(), app.quick.notes.len()), (0, asks), "{version}");
            app.quick.notes.clear();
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
        assert!(after.three.is_none() && after.text.contains(app.t("m_card")) && after.text.starts_with("LumeGX currently doesn't run on this card") && matches!(after.yes, Then::Nothing));
        // One that no driver helps: no word of installing one, and the start still the player's.
        app.dialogs.clear();
        app.say_refused(None, Some("AMD FirePro W5100".into()), false);
        app.say_refused(None, Some("AMD FirePro W5100".into()), true);
        let (before, after) = (&app.dialogs[0], &app.dialogs[1]);
        assert!(after.text.contains("currently doesn't run on this card") && after.text.contains("AMD FirePro W5100") && after.text.contains("Enhanced Barriers") && !after.text.contains("Install"));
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

    /// Logs the player sent that the intake had no need of were not sent, and it is not said that they were.
    #[test]
    fn logs_that_were_not_needed_are_not_said_to_be_sent() {
        let (mut app, dir) = crashed("not-needed", 600);
        let (tx, rx) = channel();
        app.logs_session = "session".into();
        app.s.set("logs_once", "session");
        tx.send(Ok((123, support::Sent::NotWanted))).unwrap();
        app.logs_rx = Some(rx);
        app.poll_logs();
        let notes = app.quick.notes.iter().map(|n| format!("{} {}", n.text, n.line)).collect::<Vec<_>>();
        std::fs::remove_dir_all(&dir).unwrap();
        let (sent, unneeded) = (app.tr("Registros enviados. ¡Gracias!", "Logs enviados. Obrigado!", "Logs sent. Thank you!"), app.tr("Esta vez no hacían falta los registros. ¡Gracias!", "Desta vez os logs não eram necessários. Obrigado!", "The logs weren't needed this time. Thank you!"));
        let start = |text: &str| text.split(['.', '!']).next().unwrap().to_owned();
        assert!(notes.iter().any(|n| n.contains(&start(unneeded))) && !notes.iter().any(|n| n.contains(&start(sent))), "{notes:?}");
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
        app.hw = Some(Hardware { gpu: "AMD Radeon RX 5700 XT".into(), vram_gb: 8., screen_w: 1920, screen_h: 1080, ram_gb: 16., cpu_name: None, card_asked: true, card_refused: false, refused: Vec::new(), too_old: None, driver: None });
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
    fn takes(layer: &paths::Layer, session: &str, install: &str, reason: support::Reason, about: &support::About, _: &std::sync::atomic::AtomicBool) -> anyhow::Result<support::Sent> {
        assert!(support::valid_id(install) && support::session(layer).as_deref() == Some(session));
        SENT.lock().unwrap().push((layer.home.clone(), support::about_text(reason, about)));
        Ok(support::Sent::Received(vec!["20261225-201010".into()]))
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
            app.quick.notes.clear();
            app.notice = notice.is_empty();
            for (key, value) in [("share_logs", share), ("logs_notice", notice), ("crash_ask", ask), ("crash_seen", "0")] {
                app.s.set(key, value);
            }
            app.offer_crash();
            // It is said in passing, whether or not there is something to answer, and opened from there.
            assert_eq!((app.dialogs.len(), app.quick.notes.len()), (0, 1));
            app.note_details();
            assert_eq!(app.dialogs.len(), 1);
            let d = &app.dialogs[0];
            assert_eq!((d.three.is_some(), d.text.contains("Send logs to help us fix it"), d.ticks.len()), (asked, asked, usize::from(asked)), "{share} {notice} {ask}");
            assert!(d.text.contains("closed with an error") && !d.text.contains("GitHub") && !d.text.contains("ZIP"));
            assert!(!(asked && app.notice), "not beside the card on Home");
            app.offer_crash();
            assert_eq!((app.dialogs.len(), app.quick.notes.len()), (1, 0), "once for each crash");
        }
        // No intake: told, and where the logs can be saved.
        app.dialogs.clear();
        app.s.set("crash_ask", "on");
        app.tell_crash("It closed.".into(), "now", false, None);
        app.note_details();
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
        app.note_details();
        let no = app.dialogs.pop_front().unwrap().no;
        app.run(no, &ctx);
        app.send_logs();
        assert!(app.logs_rx.is_none() && answers(&app) == before);
        // This time: this session, and no answer to the card.
        app.s.set("crash_seen", "0");
        app.offer_crash();
        app.note_details();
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
        app.note_details();
        let always = app.dialogs.pop_front().unwrap().three.unwrap().1;
        app.run(always, &ctx);
        assert_eq!(answers(&app), s(["on", support::ANSWERED, "", "on"]));
        assert!(settle(&mut app) && sent(&dir).len() == 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// RDNative removed with automated logs on: the last session goes once more, saying so, and only then do its logs go.
    #[test]
    fn a_removal_is_told_with_the_last_logs() {
        if paths::game_running() || support::URL.is_none() {
            return;
        }
        let gone = |app: &App| app.s.get("rdnative_gone").to_owned();
        for shares in [true, false] {
            let (mut app, dir) = crashed(if shares { "removal" } else { "removal-off" }, 600);
            app.logs_send = takes;
            app.answer_logs(shares);
            // That session was sent as it ended.
            app.s.set("logs_sent", paths::unix_now().to_string());
            let log = dir.join("logs").join("rdnative.log");
            std::fs::write(&log, "its log").unwrap();
            app.s.set("rdnative_gone", "0.9.15");
            app.send_logs();
            if !shares {
                assert!(app.logs_rx.is_none() && sent(&dir).is_empty());
                app.answer_logs(false);
                assert!(gone(&app).is_empty() && !log.exists(), "not to be told");
                let _ = std::fs::remove_dir_all(&dir);
                continue;
            }
            assert!(log.exists() && settle(&mut app));
            let said = sent(&dir);
            assert!(said.len() == 1 && said[0].contains("RDNative uninstalled: 0.9.15"), "{said:?}");
            assert!(gone(&app).is_empty() && !log.exists());
            app.send_logs();
            assert!(app.logs_rx.is_none(), "once");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// The facts of the PC each upload of this test's took along, by its folder.
    static FACTS: std::sync::Mutex<Vec<(PathBuf, bool)>> = std::sync::Mutex::new(Vec::new());
    fn takes_facts(layer: &paths::Layer, _: &str, _: &str, _: support::Reason, about: &support::About, _: &std::sync::atomic::AtomicBool) -> anyhow::Result<support::Sent> {
        FACTS.lock().unwrap().push((layer.home.clone(), about.pc.contains_key("advice")));
        // (Failed, so that the session stays unsent: whatever asked again would send it again.)
        anyhow::bail!("not from a test")
    }

    /// A log left over from before goes with what the check of the PC found; without it after the wait, or where the
    /// check died; and never twice.
    #[test]
    fn a_log_from_before_waits_for_the_check() {
        if paths::game_running() {
            return;
        }
        let ctx = egui::Context::default();
        let facts = |dir: &std::path::Path| FACTS.lock().unwrap().iter().filter(|(of, _)| of == dir).map(|(_, with)| *with).collect::<Vec<_>>();
        let ready = |name: &str| {
            let (mut app, dir) = crashed(name, 600);
            app.logs_send = takes_facts;
            app.answer_logs(true);
            app.quick.pc.asked = Some((String::new(), std::time::Instant::now()));
            app.quick.pc.checker = pccheck::Checker::waiting(None);
            (app, dir)
        };
        let there = || pccheck::Checker::holding(pccheck::samples::with(|_| {}));
        let long_ago = || std::time::Instant::now().checked_sub(LOGS_WAIT + std::time::Duration::from_secs(1));

        let (mut app, dir) = ready("wait-check");
        app.send_waiting(&ctx);
        assert!(app.logs_rx.is_none(), "not before the check");
        app.quick.pc.checker = there();
        app.send_waiting(&ctx);
        assert!(settle(&mut app) && facts(&dir) == [true]);
        app.send_waiting(&ctx);
        assert!(app.logs_rx.is_none(), "once");
        let _ = std::fs::remove_dir_all(&dir);

        // It never comes: sent all the same, once, and not again when it does come.
        let (mut app, dir) = ready("wait-never");
        app.logs_wait = long_ago();
        app.send_waiting(&ctx);
        assert!(settle(&mut app) && facts(&dir) == [false]);
        app.quick.pc.checker = there();
        app.send_waiting(&ctx);
        assert!(app.logs_rx.is_none() && facts(&dir).len() == 1);
        let _ = std::fs::remove_dir_all(&dir);

        // Its thread died.
        let (mut app, dir) = ready("wait-died");
        app.quick.pc.checker = pccheck::Checker::default();
        app.send_waiting(&ctx);
        assert!(settle(&mut app) && facts(&dir) == [false]);
        let _ = std::fs::remove_dir_all(&dir);

        // PLAY was pressed meanwhile, which ends the wait.
        let (mut app, dir) = ready("wait-play");
        app.logs_wait = None;
        app.quick.pc.checker = there();
        app.send_waiting(&ctx);
        assert!(app.logs_rx.is_none() && facts(&dir).is_empty());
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
        app.note_details();
        let once = app.dialogs.pop_front().unwrap().yes;
        play_log(&dir, 1);
        app.run(once, &ctx);
        assert!(app.logs_rx.is_none() && app.s.get("logs_once").is_empty() && sent(&dir).is_empty());
        assert!(app.dialogs.is_empty() && app.quick.notes.is_empty(), "nothing the player can do about it: not said");
        app.dialogs.clear();
        // Between the answer and the zip, as `support::send` says it.
        play_log(&dir, 600);
        app.logs_send = |_, _, _, _, _, _| Err(support::Another.into());
        app.run(Then::SendOnce(support::session(app.root.layer.as_ref().unwrap()).unwrap()), &ctx);
        assert!(settle(&mut app) && app.s.get("logs_once").is_empty());
        assert!(app.dialogs.is_empty() && app.quick.notes.is_empty(), "nothing the player can do about it: not said");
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
        app.note_details();
        assert!(app.dialogs.len() == 1 && app.dialogs[0].three.is_none() && app.dialogs[0].ticks.is_empty());
        assert!(app.dialogs[0].text.contains("closed with an error") && app.notice, "the card on Home may ask");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_send_is_kept_for_that_session_without_a_word() {
        if paths::game_running() {
            return;
        }
        let ctx = egui::Context::default();
        let (mut app, dir) = crashed("failed", 600);
        app.run(Then::SendOnce(support::session(app.root.layer.as_ref().unwrap()).unwrap()), &ctx);
        assert!(settle(&mut app));
        assert!(app.dialogs.is_empty() && app.quick.notes.is_empty(), "tried again by itself: not said");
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

    /// What the intake answers without taking the zip: a log it does not need is done, and one it does not take now
    /// is kept, the yes to it said to go later (not to have failed), and nothing asked again while it said to wait.
    #[test]
    fn a_log_not_needed_is_done_and_one_held_off_is_kept() {
        if paths::game_running() {
            return;
        }
        let ctx = egui::Context::default();
        let (mut app, dir) = crashed("later", 600);
        app.logs_send = |_, _, _, _, _, _| Ok(support::Sent::Closed);
        app.run(Then::SendOnce(support::session(app.root.layer.as_ref().unwrap()).unwrap()), &ctx);
        assert!(settle(&mut app) && app.s.get("logs_sent") == "0" && app.s.get("logs_later") == "0");
        let later = |app: &App| app.quick.notes.iter().filter(|n| !n.text.is_empty() && app.t("m_send_later").starts_with(&n.text)).count();
        assert!(app.dialogs.is_empty() && later(&app) == 1, "a note in the corner, not a window");
        app.quick.notes.clear();
        app.logs_send = |_, _, _, _, _, _| Ok(support::Sent::Later(60));
        app.send_logs();
        assert!(settle(&mut app) && app.dialogs.is_empty() && later(&app) == 0 && app.s.get("logs_sent") == "0", "said once");
        let wait = app.s.get("logs_later").parse::<i64>().unwrap() - paths::unix_now();
        assert!((3500..=3600).contains(&wait), "{wait}");
        app.logs_send = takes;
        app.send_logs();
        assert!(app.logs_rx.is_none() && sent(&dir).is_empty() && app.dialogs.is_empty(), "not asked while it waits");
        // The wait over: sent, and the yes to that session used up.
        app.s.set("logs_later", (paths::unix_now() - 1).to_string());
        app.send_logs();
        assert!(app.s.get("logs_runs").is_empty(), "nothing is remembered as received before it is");
        assert!(settle(&mut app) && sent(&dir).len() == 1 && app.s.get("logs_sent") != "0" && app.s.get("logs_once").is_empty());
        assert_eq!(app.s.get("logs_runs"), "20261225-201010");
        // Not needed: done all the same, and not offered again.
        app.answer_logs(true);
        app.s.set("logs_sent", "0");
        app.logs_send = |_, _, _, _, _, _| Ok(support::Sent::NotWanted);
        app.send_logs();
        assert!(settle(&mut app) && app.s.get("logs_sent") != "0");
        app.send_logs();
        assert!(app.logs_rx.is_none());
        // A wait no answer could have set (the clock was moved, the file edited) holds nothing off.
        app.s.set("logs_sent", "0");
        app.s.set("logs_later", (paths::unix_now() + 8 * 24 * 3600).to_string());
        app.logs_send = takes;
        app.send_logs();
        assert!(settle(&mut app) && sent(&dir).len() == 2);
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
include!("motion.rs");
include!("skin.rs");
include!("kit.rs");
include!("tips.rs");
include!("side.rs");
include!("presets_ui.rs");
include!("pccheck_ui.rs");
include!("bar.rs");
include!("sky_ui.rs");
include!("eve.rs");
include!("quick.rs");
include!("icons.rs");
include!("news.rs");
include!("lab_ui.rs");
include!("center.rs");
include!("trophies.rs");

#[path = "deck.rs"]
mod deck;
#[path = "folders.rs"]
mod folders;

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

    /// What the first start needs is listed beside Components in order, with no question in the way. The list stays as it
    /// began: what is done keeps its place and gets a tick, and the player puts it away.
    #[test]
    fn what_the_first_start_needs_is_listed_beside_its_row() {
        let (mut app, dir) = app("first-steps");
        app.hw = Some(Hardware { gpu: "AMD Radeon RX 5700 XT".into(), vram_gb: 8., screen_w: 1920, screen_h: 1080, ram_gb: 16., cpu_name: None, card_asked: true, card_refused: false, refused: Vec::new(), too_old: None, driver: None });
        let ctx = egui::Context::default();
        fonts(&ctx);
        app.has_rtx = false;
        (app.page, app.quick.files_at) = (6, Some(area(12., 400., 230., 40.)));
        let room = area(300., 60., 900., 500.);
        let mut time = 0.;
        let mut draw = |app: &mut App, events: Vec<egui::Event>| {
            time += 0.5;
            let input = egui::RawInput { focused: true, time: Some(time), screen_rect: Some(area(0., 0., 1200., 600.)), events, ..Default::default() };
            ctx.run_ui(input, |ui| app.notices(ui.ctx(), room)).textures_delta.clear();
        };
        // Each row: what, more, and its button or that it is done.
        let says = |app: &App| {
            let n = app.quick.notes.iter().find(|n| n.by_files).expect("the list");
            let end = |r: &FirstRow| if !r.done.is_empty() { format!("[{}]", r.done) } else if r.can { r.button.to_owned() } else { String::new() };
            (n.text.clone(), n.rows.iter().map(|r| format!("{}|{}|{}", r.what, r.more, end(r))).collect::<Vec<_>>())
        };
        const FEW: &str = "A few things still needed to start";
        const HELIX: &str = "Optional: HelixSR DLSS 3.7 Model E|NVIDIA's upscaler on cards without it|";
        const MORE: &str = "Optional: HelixSR FSR 4.1 & DLSS 4 Preset K|Stronger quality models, but they can be more demanding|";
        // (The last is there on a card it is for, as this one.)
        const NATIVE: &str = "Optional: RDNative Graphics API (experimental)|In-house API for LumeGX by SonicRaT|";
        let is = |app: &App, text: &str, rows: &[&str]| {
            let (said, mut list) = says(app);
            let more = rows.last().unwrap().strip_prefix(MORE).unwrap();
            assert_eq!(list.pop().unwrap(), format!("{NATIVE}{more}"));
            assert!(app.quick.notes[0].rows.iter().enumerate().all(|(i, r)| r.optional == (i > 2)));
            assert_eq!((said.as_str(), list.iter().map(String::as_str).collect::<Vec<_>>()), (text, rows.to_vec()));
        };
        // A folder that lost its larp.exe is repaired, not begun.
        let layer = app.root.layer.take();
        app.offer_first();
        assert!(app.quick.notes.is_empty());
        // The launcher alone: all of it; what goes into LumeGX's folder only after LumeGX.
        (app.root.alone, app.root.packaged, app.check) = (true, true, Check::Checking(channel().1));
        app.display_files_for_test().game = GameExe::Missing;
        app.offer_first();
        app.offer_first();
        assert!(app.dialogs.is_empty() && app.quick.notes.len() == 1 && app.quick.notes[0].foot.contains("works on its own"));
        is(&app, FEW, &["No game folder yet||Choose folder", "LumeGX Compatibility Layer not found||Download", "DirectX, FSR||", HELIX, MORE]);
        for _ in 0..3 {
            draw(&mut app, vec![]);
        }
        assert!(app.told_by_files());
        // It stands beside its row, right of the side panel, and each step has its button at its right.
        let id = egui::Id::unique(("vista_notice", app.quick.notes[0].id));
        let seen = ctx.memory(|m| m.area_rect(id)).unwrap();
        assert!(seen.left() >= room.left() && seen.top() >= room.top() && seen.bottom() <= room.bottom() && seen.y_range().contains(420.), "{seen:?}");
        let spot = |k: usize| ctx.memory(|m| m.area_rect(id.with(("spot_area", k))));
        assert!(spot(10).unwrap().bottom() < spot(11).unwrap().top() && spot(12).is_none());
        let press = |at: Pos2, pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let mut click = |app: &mut App, at: Pos2| {
            draw(app, vec![egui::Event::PointerMoved(at)]);
            draw(app, vec![press(at, true)]);
            draw(app, vec![press(at, false)]);
            draw(app, vec![egui::Event::PointerGone]);
            draw(app, vec![]);
        };
        let nowhere = pos2(5., 5.);
        // What each is, and where it comes from.
        let tips = app.quick.notes[0].tips.clone();
        assert!(tips.len() == 6 && tips[5].contains(rdnative::PAGE) && tips[5].contains("Experimental") && tips[1].contains("the program that runs the game") && tips[1].contains(paths::REPO_URL));
        assert!([paths::AGILITY_PAGE, paths::FSR_PAGE].iter().all(|from| tips[2].contains(from)) && !tips[2].contains(paths::DLSS_PAGE));
        assert!(tips[3].contains("licenses") && tips[4].contains("FSR 4.1") && tips[4].contains("Preset K") && tips[4].contains(paths::HELIXSR_PAGE));
        // The folder is found: it keeps its place.
        app.display_files_for_test().game = GameExe::Ok;
        click(&mut app, nowhere);
        is(&app, FEW, &["Game folder||[Game found]", "LumeGX Compatibility Layer not found||Download", "DirectX, FSR||", HELIX, MORE]);
        // LumeGX is looked for, then fetched, and the list says how far that is.
        click(&mut app, spot(11).unwrap().center());
        assert!(app.hub.layer_wanted && app.told_by_files() && app.page == 6);
        is(&app, FEW, &["Game folder||[Game found]", "LumeGX Compatibility Layer not found|Checking…|", "DirectX, FSR||", HELIX, MORE]);
        app.hub.layer_wanted = false;
        app.task = Some(Task { work: Work::Update(update::from_tag("v1.0.18").unwrap()), progress: Arc::new(Mutex::new("31 / 84 MB".into())), done: channel().1 });
        click(&mut app, nowhere);
        assert!(app.told_by_files());
        assert_eq!(says(&app).1[1], "Downloading LumeGX 1.0.18|31 / 84 MB|Cancel");
        // It is there: the next ones can be had.
        (app.root.layer, app.root.alone, app.task) = (layer, false, None);
        app.display_files_for_test().game = GameExe::Ok;
        click(&mut app, nowhere);
        let ready = "LumeGX Compatibility Layer||[Ready]";
        is(&app, FEW, &["Game folder||[Game found]", ready, "DirectX, FSR||Download", &format!("{HELIX}Download"), &format!("{MORE}Download")]);
        // One of its two files here: named as it began. One at a time.
        app.display_files_for_test().agility = true;
        app.display_files_for_test().game = GameExe::Ok;
        app.task = Some(Task { work: Work::Deps(vec![deps::Set::Agility, deps::Set::Fsr]), progress: Arc::new(Mutex::new("FSR: 12 / 60 MB".into())), done: channel().1 });
        click(&mut app, nowhere);
        is(&app, "Ready to play", &["Game folder||[Game found]", ready, "DirectX, FSR|FSR: 12 / 60 MB|Cancel", HELIX, MORE]);
        // All that is needed is there: what is optional is left.
        app.task = None;
        app.display_files_for_test().fsr = true;
        click(&mut app, nowhere);
        is(&app, "Ready to play", &["Game folder||[Game found]", ready, "DirectX, FSR||[Ready]", &format!("{HELIX}Download"), &format!("{MORE}Download")]);
        assert_eq!(app.quick.notes[0].tips, tips);
        // On another page, or under what was opened, it waits.
        app.page = 1;
        assert!(!app.told_by_files());
        app.page = 6;
        app.open_pop(Pop::More(More::Files), app.quick.files_at.unwrap());
        assert!(!app.told_by_files());
        app.close_pop();
        // All of it: it stays until its cross is pressed, and does not come for what is optional alone.
        let f = app.display_files_for_test();
        (f.helix, f.helix_k, f.helix_fsr) = (Some("x".into()), Some("x".into()), Some("x".into()));
        app.hw = None; // (A card RDNative is not for.)
        click(&mut app, nowhere);
        assert!(says(&app).1.iter().all(|r| r.ends_with(']')));
        let cross = spot(2).unwrap().center();
        click(&mut app, cross);
        assert!(app.quick.notes.is_empty());
        let f = app.display_files_for_test();
        (f.helix, f.fsr) = (None, false);
        app.offer_first();
        assert!(app.quick.notes.is_empty());
        // Only what is missing as it begins is on it.
        app.display_files_for_test().agility = false;
        app.offer_first();
        assert_eq!(says(&app).1.len(), 2, "{:?}", says(&app));
        let _ = std::fs::remove_dir_all(&dir);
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
                    "helixsr-fsr-full/amd_fidelityfx_loader_dx12.dll", "helixsr-fsr-full/amd_fidelityfx_upscaler_dx12.dll",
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
                    for (key, value) in kept.chain(more).chain(own).chain([("fsr_version", "helix".to_owned()), ("fsr_version", "helix-full".to_owned()), ("sharpening", "1.25".to_owned()), ("world_lod", "0.5".to_owned()), ("recording_threads", "7".to_owned())]) {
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
            app.hw = Some(Hardware { gpu: card.into(), vram_gb: 8., screen_w: 1920, screen_h: 1080, ram_gb: 16., cpu_name: None, card_asked: true, card_refused: false, refused: Vec::new(), too_old: None, driver: None });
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
        assert_eq!(shown(&app).as_deref(), Some("HelixSR 2\u{d7} (experimental): Get it under Game, Components"));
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
        app.reco_new = false;
        app.driver_waits = false;
        app.hw = Some(card("AMD Radeon RX 5700 XT"));
        (app, ctx, dir)
    }

    fn card(gpu: &str) -> Hardware {
        Hardware { gpu: gpu.into(), vram_gb: 8., screen_w: 1920, screen_h: 1080, ram_gb: 16., cpu_name: None, card_asked: true, card_refused: false, refused: Vec::new(), too_old: None, driver: None }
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
        // (In short what a yes must know; the whole of it is a press away.)
        assert!(asked.text.contains("needs a restart") && asked.text.contains("its own go along"), "{}", asked.text);
        assert!(asked.more.as_ref().is_some_and(|(_, whole)| whole.contains("RX 5000 cards only") && whole.contains("RDNative's own go along")));
        app.run(Then::Nothing, &ctx);
        assert!(!app.s.on("rdnative_agreed") && app.extension_rx.is_none());
        app.run(asked.yes, &ctx);
        assert!(!app.s.on("rdnative"), "its check first");
        wait(&mut app, &ctx);
        assert!(app.s.on("rdnative") && !dir.join("bin").join("d3d12.dll").exists());
        let told = app.quick.notes.remove(0);
        let told = match told.act { Some((_, NoteAct::Read(of))) => of.1, _ => told.text };
        assert!(told.contains("From the next time you press PLAY") && told.contains("LARP_BARYCENTRICS=1"), "{told}");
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
        assert!(app.quick.notes.iter().any(|n| n.text.contains("XeSS") && n.text.contains("RDNative")));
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
        let n = app.quick.notes.pop().unwrap();
        assert!(!app.s.on("rdnative") && app.dialogs.is_empty() && n.text.contains("doesn't work on this PC"));
        app.s.set("rdnative", "on");
        app.check_extension(rdnative::Ask::Start);
        wait(&mut app, &ctx);
        assert!(!app.s.on("rdnative") && !dir.join("bin").join("dxgi.dll").exists());
        assert!(app.dialogs[0].text.ends_with("Start without RDNative?") && matches!(app.dialogs[0].yes, Then::Play(6)));
        // Another program's file: named, and left alone.
        app.dialogs.clear();
        std::fs::write(dir.join("bin").join("dxgi.dll"), b"ReShade").unwrap();
        app.turn_extension_on();
        // (Seen before anything is asked or checked, and shown selected in its folder.)
        assert!(app.extension_rx.is_none() && matches!(app.dialogs[0].yes, Then::Show(_)));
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
            app.dialogs.pop_front()
        };
        // (From another folder's settings: the caution all the same.)
        app.s.set("rdnative_agreed", "on");
        let asked = done(&mut app, true).unwrap();
        assert!(asked.text == app.t("m_rdn_warn_ask") && asked.more.as_ref().is_some_and(|m| m.1 == app.t("m_rdn_warn")) && matches!(asked.yes, Then::ExtensionOn));
        assert!(!app.s.on("rdnative") && app.extension_rx.is_none());
        // A later one is said in passing: what was fetched is a press away.
        assert!(done(&mut app, false).is_none());
        assert!(matches!(&app.quick.notes[0], Note { text, act: Some((_, NoteAct::Read(of))), .. } if text.starts_with("RDNative") && of.1.contains("0.9.15")));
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
        play::start(&mut app.s, &layer, play::Go::default(), None).unwrap().wait().unwrap();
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
        assert_eq!(app.quick.notes.pop().unwrap().text, "RDNative removed");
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
        assert!(app.quick.notes.pop().unwrap().text.contains("0.9.15 is the newest"));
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
        app.note_details();
        assert_eq!(app.dialogs.len(), 1, "one dialog, not two in a row");
        assert_eq!(app.dialogs[0].ticks[0].0, "Turn off RDNative");
        assert!(app.dialogs[0].text.contains(app.t("rdn_was_on")) && !app.dialogs[0].ticks[0].2);
        // Left as it is: it stays on. (Enter is OK here: there is no log to send.)
        assert!(matches!(enter_key::frame(&ctx, 0.2, Some(false), || app.show_dialog(&ctx)), Some(Then::Nothing)));
        assert!(app.s.on("rdnative"));
        app.s.set("crash_seen", "0");
        app.offer_crash();
        app.note_details();
        tick(&mut app, 0);
        assert!(enter_key::frame(&ctx, 0.4, Some(false), || app.show_dialog(&ctx)).is_some());
        assert!(!app.s.on("rdnative"));
        // One without it: no such box.
        app.s.set("rdnative", "on");
        app.s.set("rdnative_ran", "0");
        app.s.set("crash_seen", "0");
        app.offer_crash();
        // Said in passing, with the whole of it a press away: nothing is put over the window.
        assert!(app.dialogs.is_empty());
        assert!(matches!(app.quick.notes[0].act, Some((_, NoteAct::Crash(_)))));
        app.note_details();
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
        assert!(app.extension_rx.is_none() && app.quick.notes[0].text.contains("has not been restarted"));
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
                // (In its own row, under what it is.)
                let under = |texts: &[String], app: &App, key: &str| texts.iter().any(|t| t.ends_with(&format!("\n{}", app.t(key))));
                let texts = shown(&mut app, &ctx);
                assert!(has(&texts, &app, if program.is_empty() { "rdn_name" } else { "rdn_use" }) && under(&texts, &app, "rdn_tried"), "{lang:?}: {texts:?}");
                assert_eq!(has(&texts, &app, "rdn_use"), !program.is_empty(), "{lang:?}");
                assert!(lang == Lang::En || app.t("m_rdn_warn") != text(Lang::En, "m_rdn_warn"), "{lang:?}");
                app.hw = Some(card("AMD Radeon RX 5600 XT"));
                let texts = shown(&mut app, &ctx);
                assert!(under(&texts, &app, "rdn_untested"), "{lang:?}");
                app.hw = Some(card("AMD Radeon RX 6700 XT"));
                let texts = shown(&mut app, &ctx);
                assert!(!has(&texts, &app, "rdn_name") && !has(&texts, &app, "rdn_use"), "{lang:?}");
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
