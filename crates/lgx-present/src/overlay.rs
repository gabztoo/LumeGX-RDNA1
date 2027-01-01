//! Panels of text the layer draws over the frame it presents: the settings
//! menu (`larp_hle::settings`) in the middle, the performance panel
//! ([`perf`]) in the top left corner, and the pipelines' progress
//! (`crate::pipeline`) in the middle of the top, and in play the small
//! notice of pipelines being made (`crate::pipeline::notice`) at the right
//! edge, or in its place the one that Windows is out of memory, each shown
//! and hidden on its own.
//! Drawn on the host side, at the output size, after the title's frame is
//! copied into the swap chain's buffer.
//!
//! This module keeps the panels and paints them on the processor; the
//! render layer copies them into its back buffer (beta2: `larp-gpu`'s
//! overlay blit). The items that blit reads ([`Place`], [`SLOTS`], [`Look`],
//! [`picture`], [`encode`], [`fit_corner`] and the places' corners) are public
//! for it until it moves here.
//!
//! A panel is opaque. It is drawn into pixels on the processor once per
//! change of its content, into an upload buffer of its own, and each
//! present while it shows copies that buffer into the back buffer
//! (`CopyTextureRegion`), on either path a picture reaches the swap chain
//! by (`Host::present`, and frame generation's own presents). With none
//! shown, the present reads one flag and nothing else is done; nothing runs
//! on the recording threads.

pub mod cpu;
mod font;
pub mod gpu;
pub mod reader;

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The colour of a span of text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Heading,
    Text,
    Dim,
    /// A value as it stands.
    Value,
    /// A value fixed elsewhere (by the environment).
    Fixed,
    /// "Takes effect at once".
    Now,
    /// "Takes effect at the next start".
    Later,
    /// A colour of its own (the performance panel's memory pools).
    Rgb([u8; 3]),
}

/// What a row is, which sets its height and its background.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Band {
    Plain,
    /// The panel's title row.
    Title,
    /// The row the cursor is on.
    Selected,
    /// A thin row with a line across.
    Rule,
    /// A bar graph across the row, oldest bar first, the newest against
    /// the right margin: each bar's height (255 the row's) and colour.
    /// Its spans are not drawn.
    Bars(Vec<(u8, Tone)>),
    /// A row of two lines' height whose first span is drawn at twice the
    /// size (each of its characters takes two columns); the other spans
    /// stand on its baseline.
    Head,
    /// A thin bar across the row, `thick` pixels high before scaling, a
    /// pixel below the row's top: a dim track, the parts laid on it from
    /// the left (each's length in 65,535ths of the track, and its colour),
    /// and a light mark across the row's height at `mark` (the same
    /// scale). The row is three pixels higher than the bar. Its spans are
    /// not drawn.
    Meter { parts: Vec<(u16, [u8; 3])>, mark: Option<u16>, thick: u8 },
    /// A row of text whose right end has a small upright bar for each of
    /// the processor's cores, against the right margin: each core's use in
    /// percent, the first `fast` of them of the faster kind and a little
    /// apart from the others ([`cpu::bars`]). Its spans keep to the first
    /// [`cpu::LABEL_COLUMNS`] columns.
    Cores { loads: Vec<u8>, fast: usize },
    /// A row of text with one thin bar from the cores' first place to the
    /// right margin, its length the percent, on a dim track. Its spans keep
    /// to the first [`cpu::LABEL_COLUMNS`] columns.
    Gauge(u8),
    /// A little empty height.
    Space,
}

/// Text at a column of the panel's grid.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub column: u16,
    pub text: String,
    pub tone: Tone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub band: Band,
    pub spans: Vec<Span>,
}

/// A panel: rows of spans on a grid `columns` characters wide (what is
/// past the edge is cut).
#[derive(Debug, Clone, PartialEq)]
pub struct Panel {
    pub columns: u16,
    pub rows: Vec<Row>,
}

/// A place a panel is drawn at, each with a panel of its own: the middle
/// of the output (the menu's, [`show`]), its top left corner
/// ([`show_in_corner`]), the middle of its top ([`show_at_top`]) and where
/// the player wants an achievement's popup ([`show_popup`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Middle = 0,
    Corner = 1,
    Top = 2,
    Popup = 3,
    /// The compact frame meter, in the top left corner too, drawn at a
    /// scale that follows the output's height (it is never shown with the
    /// performance panel, which has the corner's place).
    Meter = 4,
    /// The notice of pipelines the scene needs, at the right edge
    /// ([`notice_corner`]). Not drawn while the menu or the progress at the
    /// top shows.
    Notice = 5,
    /// The notice that Windows is out of memory, where the other stands and
    /// never with it (`crate::pipeline::notice`). Its picture is made before
    /// it is needed ([`keep_ready`]).
    Memory = 6,
}

/// Every place, in the order they are drawn: the menu lies over the popup.
pub const PLACES: [Place; 7] = [Place::Notice, Place::Memory, Place::Popup, Place::Middle, Place::Corner, Place::Top, Place::Meter];

/// A place's panel: whether it shows, and the panel with its number (one
/// more at each show, over all places).
pub struct Slot {
    pub shown: AtomicBool,
    panel: Mutex<Option<(u64, Content)>>,
}

/// Paints a picture for an output `width` x `height`: its size and its
/// pixels (RGBA in display values, rows top to bottom; the alpha is how
/// solid each pixel is over the frame), or none if it does not fit.
pub type Painter = std::sync::Arc<dyn Fn(u32, u32) -> Option<(u32, u32, Vec<[u8; 4]>)> + Send + Sync>;

/// What a place shows: a panel of text, or a picture painted by its owner.
#[derive(Clone)]
enum Content {
    Panel(Panel),
    Painted(Painter),
}

pub static SLOTS: [Slot; PLACES.len()] = [const { Slot { shown: AtomicBool::new(false), panel: Mutex::new(None) } }; PLACES.len()];
/// Whether any panel shows: the one thing the present reads while none does.
static SHOWN: AtomicBool = AtomicBool::new(false);
/// Held while a place's flag and [`SHOWN`] change together, so that one
/// place hiding does not clear [`SHOWN`] while the other is being shown.
static CHANGING: Mutex<()> = Mutex::new(());
static NUMBER: AtomicU64 = AtomicU64::new(0);

fn put(place: Place, panel: Panel) {
    put_content(place, Content::Panel(panel));
}

fn put_content(place: Place, panel: Content) {
    fill(place, panel);
    bring_up(place);
}

/// Gives `place` its content, shown or not.
fn fill(place: Place, panel: Content) {
    let number = NUMBER.fetch_add(1, Ordering::Relaxed) + 1;
    *SLOTS[place as usize].panel.lock().unwrap_or_else(|e| e.into_inner()) = Some((number, panel));
}

/// Shows `place` with the content it has.
fn bring_up(place: Place) {
    let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    SLOTS[place as usize].shown.store(true, Ordering::Release);
    SHOWN.store(true, Ordering::Release);
}

fn take_away(place: Place) {
    let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    SLOTS[place as usize].shown.store(false, Ordering::Release);
    SHOWN.store(SLOTS.iter().any(|s| s.shown.load(Ordering::Acquire)), Ordering::Release);
}

/// Shows `panel` in the middle from the next present on, in place of the
/// one shown there.
pub fn show(panel: Panel) {
    put(Place::Middle, panel);
}

/// Shows in the middle, from the next present on, the picture `painter`
/// paints for the output (called again on each show and output change).
pub fn show_painted(painter: Painter) {
    put_content(Place::Middle, Content::Painted(painter));
}

/// Shows no panel in the middle from the next present on.
pub fn hide() {
    take_away(Place::Middle);
}

/// Shows `panel` in the top left corner from the next present on, in place
/// of the one shown there.
pub fn show_in_corner(panel: Panel) {
    put(Place::Corner, panel);
}

/// Shows no panel in the corner from the next present on.
pub fn hide_corner() {
    take_away(Place::Corner);
}

/// Shows the compact frame meter `panel` in the top left corner from the
/// next present on, in place of the one shown there.
pub fn show_meter(panel: Panel) {
    put(Place::Meter, panel);
}

/// Shows no compact meter from the next present on.
pub fn hide_meter() {
    take_away(Place::Meter);
}

/// Shows `panel` in the middle of the top from the next present on, in
/// place of the one shown there.
pub fn show_at_top(panel: Panel) {
    put(Place::Top, panel);
}

/// Shows no panel at the top from the next present on.
pub fn hide_top() {
    take_away(Place::Top);
}

/// Shows the notice `panel` at the right edge from the next present on, in
/// place of the one shown there.
pub fn show_notice(panel: Panel) {
    put(Place::Notice, panel);
}

/// Shows no notice from the next present on.
pub fn hide_notice() {
    take_away(Place::Notice);
}

/// The output the memory notice was last made ready for ([`output_key`]);
/// [`NOT_READY`]: for none yet, 0: there is no such notice.
pub static READY_FOR: AtomicU64 = AtomicU64::new(0);
const NOT_READY: u64 = 1;

pub fn output_key((width, height, format): (u32, u32, i32)) -> u64 {
    u64::from(width) << 40 | u64::from(height & 0xFFFF) << 16 | format as u64 & 0xFFFF
}

/// Has the notice `panel` that Windows is out of memory drawn at the next
/// present, not shown: when it is ([`show_memory`]) nothing has to be made,
/// which might be refused.
pub fn keep_ready(panel: Panel) {
    fill(Place::Memory, Content::Panel(panel));
    READY_FOR.store(NOT_READY, Ordering::Release);
}

/// Shows the notice of [`keep_ready`] from the next present on.
pub fn show_memory() {
    bring_up(Place::Memory);
}

/// Shows it no more.
pub fn hide_memory() {
    take_away(Place::Memory);
}

/// Whether a notice would not be seen now, for the menu or the progress.
pub fn covers_notices() -> bool {
    [Place::Middle, Place::Top].iter().any(|&p| SLOTS[p as usize].shown.load(Ordering::Acquire))
}

/// Whether a notice is still to be made ready for `output`.
pub fn to_make_ready(output: (u32, u32, i32)) -> bool {
    let ready = READY_FOR.load(Ordering::Acquire);
    ready != 0 && ready != output_key(output)
}

/// Whether `place` is drawn while the places `shows` says show: a notice
/// gives way to the menu, which can cover the whole output, and to the
/// progress at the top, which says the same.
pub fn drawn_beside(place: Place, shows: impl Fn(Place) -> bool) -> bool {
    shows(place) && !(matches!(place, Place::Notice | Place::Memory) && (shows(Place::Middle) || shows(Place::Top)))
}

/// The top left corner of the notice, `w` x `h`, on the output, `inset` from
/// its right edge: a third of the way down, under the title's money and
/// weapon and the popup in that corner, over its phone and buttons.
pub fn notice_corner((width, height): (u32, u32), (w, h): (u32, u32), inset: u32) -> (u32, u32) {
    (width.saturating_sub(w + inset), (height / 3).min(height.saturating_sub(h + inset)))
}

/// Where on the output the popup stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PopupAt {
    /// The middle of its foot.
    #[default]
    Bottom,
    Top,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

static POPUP_AT: Mutex<PopupAt> = Mutex::new(PopupAt::Bottom);

/// Shows at `at`, from the next present on, the picture `painter` paints for
/// the output, in place of the one shown there.
pub fn show_popup(at: PopupAt, painter: Painter) {
    *POPUP_AT.lock().unwrap_or_else(|e| e.into_inner()) = at;
    put_content(Place::Popup, Content::Painted(painter));
}

/// Shows no popup from the next present on.
pub fn hide_popup() {
    take_away(Place::Popup);
}

/// The top left corner of the popup's picture, `w` x `h`, on the output. The
/// picture has 48 pixels of a 1080 high output around what is seen of it, so
/// that at its edges it stands that far in. The title's own things are kept
/// clear: at the top the compass, the health and the money, at the foot the
/// map, the subtitles and the buttons.
pub fn popup_corner(at: PopupAt, (width, height): (u32, u32), (w, h): (u32, u32)) -> (u32, u32) {
    let px = |at_1080: u32| height * at_1080 / 1080;
    let from_foot = |inset: u32| height.saturating_sub(h + px(inset));
    let x = match at {
        PopupAt::Bottom | PopupAt::Top => width.saturating_sub(w) / 2,
        PopupAt::TopLeft | PopupAt::BottomLeft => 0,
        PopupAt::TopRight | PopupAt::BottomRight => width.saturating_sub(w),
    };
    let y = match at {
        PopupAt::Top | PopupAt::TopLeft | PopupAt::TopRight => px(62).min(height.saturating_sub(h)),
        PopupAt::Bottom | PopupAt::BottomRight => from_foot(86),
        PopupAt::BottomLeft => from_foot(172),
    };
    (x, y)
}

pub fn popup_at(output: (u32, u32), size: (u32, u32)) -> (u32, u32) {
    popup_corner(*POPUP_AT.lock().unwrap_or_else(|e| e.into_inner()), output, size)
}

/// Whether a panel is to be drawn on an output `width` x `height` of `format`.
pub fn wanted(width: u32, height: u32, format: i32) -> bool {
    SHOWN.load(Ordering::Acquire) || to_make_ready((width, height, format))
}

/// Whether a panel is to be drawn.
pub fn shown() -> bool {
    SHOWN.load(Ordering::Acquire)
}

/// A cell of the grid before scaling: the smoothed glyph (10 x 18) and a
/// pixel of space on either side and below it.
const CELL_W: u32 = 12;
const GLYPH_H: u32 = 18;
/// Rows' heights before scaling, and the panel's margin.
const ROW_H: u32 = 26;
const TITLE_H: u32 = 34;
const RULE_H: u32 = 12;
const MARGIN: u32 = 20;

/// How a panel is drawn: the scale of its pixels, and its spacing before
/// scaling.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// Pixels of the picture for one before scaling; need not be whole.
    scale: f32,
    /// Around the rows, and between the panel's sides and its text.
    margin: u32,
    /// A plain row's height.
    row: u32,
    /// A line around the panel.
    border: bool,
}

impl Look {
    /// The settings menu's, at a whole scale.
    pub fn menu(scale: u32) -> Look {
        Look { scale: scale as f32, margin: MARGIN, row: ROW_H, border: true }
    }

    /// The corner panel's: closer set, with no line around it.
    pub fn corner(scale: f32) -> Look {
        Look { scale, margin: 12, row: 22, border: false }
    }

    /// A length before scaling, in the picture's pixels.
    pub fn px(&self, v: u32) -> u32 {
        (v as f32 * self.scale).round() as u32
    }
}

const BACKGROUND: [u8; 3] = [16, 18, 24];
const BORDER: [u8; 3] = [58, 74, 102];
const TITLE_BAND: [u8; 3] = [26, 32, 46];
const SELECTED_BAND: [u8; 3] = [36, 54, 86];
const RULE: [u8; 3] = [46, 54, 70];
const MARK: [u8; 3] = [238, 241, 246];

fn tone(tone: Tone) -> [u8; 3] {
    match tone {
        Tone::Heading => [238, 241, 246],
        Tone::Text => [214, 220, 230],
        Tone::Dim => [128, 138, 152],
        Tone::Value => [146, 210, 255],
        Tone::Fixed => [228, 182, 100],
        Tone::Now => [132, 204, 148],
        Tone::Later => [212, 170, 112],
        Tone::Rgb(colour) => colour,
    }
}

fn row_height(band: &Band, look: &Look) -> u32 {
    match band {
        Band::Title => TITLE_H,
        Band::Rule => RULE_H,
        Band::Bars(_) | Band::Head => 2 * look.row,
        Band::Meter { thick, .. } => u32::from(*thick) + 3,
        Band::Space => 5,
        Band::Plain | Band::Selected | Band::Cores { .. } | Band::Gauge(_) => look.row,
    }
}

/// Where the first row starts before scaling: a title row against the
/// border, any other a margin below it.
fn top(panel: &Panel, look: &Look) -> u32 {
    if panel.rows.first().is_some_and(|r| r.band == Band::Title) { 1 } else { look.margin }
}

/// The panel's size in pixels before scaling.
pub fn size(panel: &Panel, look: &Look) -> (u32, u32) {
    let width = 2 * look.margin + u32::from(panel.columns) * CELL_W;
    let height = top(panel, look) + look.margin + panel.rows.iter().map(|r| row_height(&r.band, look)).sum::<u32>();
    (width, height)
}

/// The largest whole scale at which the menu's panel fits the output, from
/// one for each 1080 rows of it; 0 if it does not fit at 1.
pub fn scale(panel: &Panel, width: u32, height: u32) -> u32 {
    let (w, h) = size(panel, &Look::menu(1));
    let mut s = (height / 1080).max(1);
    while s > 0 && (w * s > width || h * s > height) {
        s -= 1;
    }
    s
}

/// Between the corner's panel and the output's edges, before scaling.
pub const CORNER_INSET: u32 = 16;

/// The DPI of the monitor `window` is on, and the height of the window's client area in pixels. Asked as a thread that
/// knows each monitor's DPI, whatever the process declared of itself (one that declared nothing is told 96 and a client
/// area scaled to match).
pub fn shown_dpi(window: usize) -> Option<(u32, u32)> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetThreadDpiAwarenessContext(context: isize) -> isize;
    }
    #[link(name = "shcore")]
    unsafe extern "system" {
        fn GetDpiForMonitor(monitor: *mut std::ffi::c_void, kind: u32, x: *mut u32, y: *mut u32) -> i32;
    }
    /// `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`.
    const PER_MONITOR: isize = -4;
    /// `MDT_EFFECTIVE_DPI`.
    const EFFECTIVE: u32 = 0;
    let hwnd = HWND(window as *mut _);
    if hwnd.0.is_null() {
        return None;
    }
    // SAFETY: plain queries of a window of this process; the thread's
    // context is put back as it was.
    unsafe {
        let was = SetThreadDpiAwarenessContext(PER_MONITOR);
        let (mut x, mut y) = (0u32, 0u32);
        let asked = GetDpiForMonitor(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST).0, EFFECTIVE, &mut x, &mut y);
        let mut client = RECT::default();
        let sized = GetClientRect(hwnd, &mut client);
        if was != 0 {
            SetThreadDpiAwarenessContext(was);
        }
        (asked >= 0 && y > 0 && sized.is_ok() && client.bottom > client.top).then(|| (y, (client.bottom - client.top) as u32))
    }
}

/// The scale the corner's panel is drawn at: the monitor's scale for
/// text (its DPI over 96) times how much the picture is stretched into
/// the window, so that the panel is as large on the screen as the
/// system's setting asks of text. At 96 DPI it is 3/4: the font's lines
/// are 18 pixels, a little above the system's own text. In eighths, so
/// that the panel's edges fall the same from one drawing to the next.
/// `shown`: what [`shown_dpi`] says of the window.
pub fn corner_scale(back_height: u32, shown: Option<(u32, u32)>) -> f32 {
    const AT_96_DPI: f32 = 0.75;
    let (dpi, client_height) = shown.unwrap_or((96, back_height));
    let stretch = if client_height > 0 { back_height as f32 / client_height as f32 } else { 1.0 };
    let by_dpi = (dpi as f32 / 96.0 * AT_96_DPI * stretch * 8.0).round() / 8.0;
    // Never smaller than the output's height asks (3/4 at 1080 rows, so 1.5 at 2160), so that
    // the panels read at 4K on a screen whose text setting is the smallest.
    let by_height = (back_height as f32 / 1080.0 * AT_96_DPI * 8.0).round() / 8.0;
    by_dpi.max(by_height).clamp(0.5, 4.0)
}

/// The look `panel` has at `place` on a `width` x `height` output in `window`; `None` if it does not fit.
pub fn look_at(place: Place, panel: &Panel, (width, height): (u32, u32), window: usize) -> Option<Look> {
    match place {
        Place::Middle => {
            let s = scale(panel, width, height);
            (s > 0).then(|| Look::menu(s))
        }
        Place::Corner | Place::Top | Place::Popup | Place::Meter | Place::Notice | Place::Memory => {
            fit_corner(panel, corner_scale(height, shown_dpi(window)), width, height)
        }
    }
}

/// How far a panel drawn as `look` stands in from the output's edges at `place` (a painted picture has no look: 0).
pub fn inset_at(place: Place, look: Option<&Look>) -> u32 {
    match look {
        Some(look) if !matches!(place, Place::Middle | Place::Popup) => look.px(CORNER_INSET),
        _ => 0,
    }
}

/// Where the picture of `size` at `place` has its top left corner on `output`; `None` if it does not fit.
pub fn corner_at(place: Place, output: (u32, u32), size: (u32, u32), inset: u32) -> Option<(u32, u32)> {
    if size.0 + inset > output.0 || size.1 + inset > output.1 {
        return None;
    }
    Some(match place {
        Place::Middle => ((output.0 - size.0) / 2, (output.1 - size.1) / 2),
        Place::Corner | Place::Meter => (inset, inset),
        Place::Top => ((output.0 - size.0) / 2, inset),
        Place::Notice | Place::Memory => notice_corner(output, size, inset),
        Place::Popup => popup_at(output, size),
    })
}

#[cfg(test)]
mod place_tests {
    use super::*;

    #[test]
    fn panels_stand_in_their_places() {
        assert_eq!(corner_at(Place::Middle, (1920, 1080), (800, 600), 0), Some((560, 240)));
        assert_eq!(corner_at(Place::Meter, (1920, 1080), (88, 60), 12), Some((12, 12)));
        assert_eq!(corner_at(Place::Meter, (90, 60), (88, 60), 12), None);
        assert_eq!(corner_at(Place::Top, (640, 480), (641, 100), 0), None);
    }

    /// With no word of the window's monitor, as at 96 DPI: 3/4, and more where the output's height asks for it.
    #[test]
    fn the_corners_scale_goes_by_the_monitor_and_the_height() {
        assert_eq!([720, 1080, 2160].map(|h| corner_scale(h, None)), [0.75, 0.75, 1.5]);
        assert_eq!(corner_scale(1080, Some((144, 1080))), 1.125);
        // A 1080 picture shown in a window of half its height is drawn twice as large.
        assert_eq!(corner_scale(1080, Some((96, 540))), 1.5);
        assert_eq!(shown_dpi(0), None);
    }
}

/// The look of a corner panel, or `None` if it cannot be shown whole: at the
/// scale asked for, then smaller by an eighth at a time (to a half) until it
/// fits in `width` x `height` with its distance from the edges.
pub fn fit_corner(panel: &Panel, mut scale: f32, width: u32, height: u32) -> Option<Look> {
    while scale >= 0.5 {
        let look = Look::corner(scale);
        let (w, h) = size(panel, &look);
        if look.px(w + 2 * CORNER_INSET) <= width && look.px(h + 2 * CORNER_INSET) <= height {
            return Some(look);
        }
        scale -= 0.125;
    }
    None
}

/// A panel drawn: `width` x `height` pixels, RGB, rows top to bottom.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[u8; 3]>,
    /// A painted picture's own pixels with their alpha: blended over the
    /// frame where the pass for it can be made (`blend`).
    pub rgba: Option<Vec<[u8; 4]>>,
}

/// Draws `panel` as `look` has it. An edge is its place before scaling
/// times the look's scale, rounded to a pixel. A glyph's pixels are laid
/// over the picture by how much of each of the picture's they cover, so
/// text keeps its shape at a scale that is not whole; at a whole scale
/// every pixel is covered wholly or not at all.
pub fn raster(panel: &Panel, look: Look) -> Picture {
    let (w, h) = size(panel, &look);
    let px = |v: u32| look.px(v);
    let (width, height) = (px(w).max(1), px(h).max(1));
    let one = px(1).max(1);
    let mut pixels = vec![BACKGROUND; (width * height) as usize];
    let mut fill = |x0: u32, y0: u32, x1: u32, y1: u32, colour: [u8; 3]| {
        let (x0, x1) = (x0.min(width), x1.min(width));
        for y in y0..y1.min(height) {
            let row = (y * width) as usize;
            if x0 < x1 {
                pixels[row + x0 as usize..row + x1 as usize].fill(colour);
            }
        }
    };
    if look.border {
        fill(0, 0, width, one, BORDER);
        fill(0, height - one, width, height, BORDER);
        fill(0, 0, one, height, BORDER);
        fill(width - one, 0, width, height, BORDER);
    }
    let mut y = top(panel, &look);
    // Text, drawn once the bands are down: column, top before scaling, the
    // glyphs' size (1, or 2 for a head row's first span), text, colour.
    let mut texts: Vec<(u32, u32, u32, &str, [u8; 3])> = Vec::new();
    for row in &panel.rows {
        let rh = row_height(&row.band, &look);
        let (y0, y1) = (px(y), px(y + rh));
        match &row.band {
            Band::Title => fill(one, y0, width - one, y1, TITLE_BAND),
            Band::Selected => fill(px(look.margin / 2), y0, width - px(look.margin / 2), y1, SELECTED_BAND),
            Band::Rule => {
                let line = px(y + rh / 2);
                fill(px(look.margin), line, width - px(look.margin), line + one, RULE);
            }
            Band::Bars(bars) => {
                // A baseline, and the bars standing on it in slots of three
                // (two of bar, one of gap) before scaling.
                let (left, right) = (look.margin, w - look.margin);
                let base = y + rh - 1;
                fill(px(left), px(base), px(right), y1, RULE);
                let shown = bars.len().min(((right - left) / 3) as usize);
                let mut x = right - shown as u32 * 3;
                for &(tall, tone_of) in &bars[bars.len() - shown..] {
                    let bar = (u32::from(tall) * (rh - 2) / 255).max(u32::from(tall > 0));
                    fill(px(x), px(base - bar), px(x + 2), px(base), tone(tone_of));
                    x += 3;
                }
                y += rh;
                continue;
            }
            Band::Meter { parts, mark, thick } => {
                let (left, right) = (px(look.margin), px(w - look.margin));
                let (top, bottom) = (px(y + 1), px(y + 1 + u32::from(*thick)));
                let bottom = bottom.max(top + 1);
                fill(left, top, right, bottom, RULE);
                let along = |at: u64| left + (at * u64::from(right - left) / u64::from(u16::MAX)) as u32;
                let mut at = 0u64;
                for &(len, colour) in parts {
                    let next = (at + u64::from(len)).min(u64::from(u16::MAX));
                    fill(along(at), top, along(next), bottom, colour);
                    at = next;
                }
                if let Some(mark) = mark {
                    let x = along(u64::from(*mark)).min(right - one);
                    fill(x, y0, x + one, y1, MARK);
                }
                y += rh;
                continue;
            }
            Band::Cores { loads, fast } => {
                // As high as the text's capitals, on its baseline (a
                // glyph's rows 1 to 14), each on a dim track.
                let glyphs = y + rh.saturating_sub(GLYPH_H) / 2;
                let (top, base) = (px(glyphs), px(glyphs + 14));
                let right = px(w - look.margin);
                let room = right.saturating_sub(px(look.margin + u32::from(cpu::LABEL_COLUMNS) * CELL_W));
                let (quick, slow) = loads.split_at((*fast).min(loads.len()));
                if let Some(b) = cpu::bars(quick.len(), slow.len(), room, look.scale) {
                    let mut x = right - b.width;
                    for kind in [quick, slow] {
                        for cores in kind.chunks(b.each) {
                            let load = cores.iter().copied().max().unwrap_or(0).min(100);
                            let tall = (u32::from(load) * (base - top)).div_ceil(100);
                            fill(x, top, x + b.bar, base, RULE);
                            fill(x, base - tall, x + b.bar, base, tone(cpu::tone(load)));
                            x += b.step;
                        }
                        x += b.split;
                    }
                }
            }
            Band::Gauge(percent) => {
                // In the middle of the text's capitals (a glyph's rows 1 to 14).
                let top = y + rh.saturating_sub(GLYPH_H) / 2 + 5;
                let (top, bottom) = (px(top), px(top + 5));
                let (left, right) = (px(look.margin + u32::from(cpu::LABEL_COLUMNS) * CELL_W), px(w - look.margin));
                fill(left, top, right, bottom, RULE);
                let long = (u32::from(*percent).min(100) * right.saturating_sub(left)).div_ceil(100);
                fill(left, top, left + long, bottom, tone(Tone::Value));
            }
            Band::Plain | Band::Head | Band::Space => {}
        }
        // Glyphs sit in the middle of their row. In a head row the first
        // span's are twice the size and the others stand on its baseline (a
        // glyph's is 14 of its 18 rows down).
        let head = row.band == Band::Head;
        let first = y + rh.saturating_sub(GLYPH_H * if head { 2 } else { 1 }) / 2;
        for (n, span) in row.spans.iter().enumerate() {
            let (big, at) = match (head, n) {
                (true, 0) => (2, first),
                (true, _) => (1, first + 14),
                (false, _) => (1, first),
            };
            texts.push((u32::from(span.column), at, big, span.text.as_str(), tone(span.tone)));
        }
        y += rh;
    }
    let is_zh_tw = larp_core::i18n::language() == "zh-TW";
    for (column, top, big, text, colour) in texts {
        let mut col = column;
        for c in text.chars() {
            let cw = larp_core::i18n::char_width(c) as u32 * big;
            if col + cw > u32::from(panel.columns) {
                break;
            }
            if c == ' ' {
                col += cw;
                continue;
            }
            if c.is_ascii() {
                let glyph = font::glyph(c);
                let left = look.margin + col * CELL_W + big;
                // The picture's pixels for one of the glyph's.
                let k = look.scale * big as f32;
                let (x0, y0) = (px(left), px(top));
                let x1 = px(left + glyph[0].len() as u32 * big).min(width);
                let y1 = px(top + GLYPH_H * big).min(height);
                for y in y0..y1 {
                    let (v0, v1) = ((y - y0) as f32 / k, (y + 1 - y0) as f32 / k);
                    for x in x0..x1 {
                        let (u0, u1) = ((x - x0) as f32 / k, (x + 1 - x0) as f32 / k);
                        let mut cover = 0.0f32;
                        for gy in (v0 as usize)..glyph.len().min(v1.ceil() as usize) {
                            let tall = v1.min(gy as f32 + 1.0) - v0.max(gy as f32);
                            for gx in (u0 as usize)..glyph[gy].len().min(u1.ceil() as usize) {
                                if glyph[gy][gx] {
                                    cover += tall * (u1.min(gx as f32 + 1.0) - u0.max(gx as f32));
                                }
                            }
                        }
                        let cover = (cover / ((u1 - u0) * (v1 - v0))).clamp(0.0, 1.0);
                        if cover > 0.0 {
                            let at = (y * width + x) as usize;
                            let under = pixels[at];
                            pixels[at] = std::array::from_fn(|n| {
                                (f32::from(under[n]) + (f32::from(colour[n]) - f32::from(under[n])) * cover).round() as u8
                            });
                        }
                    }
                }
            } else {
                let left = look.margin + col * CELL_W;
                let (x0, y0) = (px(left), px(top));
                let cell_w_px = px(cw * CELL_W).max(1);
                let cell_h_px = px(GLYPH_H * big).max(1);
                if let Some(mask) = font::rasterize_unicode(c, cell_w_px, cell_h_px, is_zh_tw) {
                    let x1 = (x0 + cell_w_px).min(width);
                    let y1 = (y0 + cell_h_px).min(height);
                    for y in y0..y1 {
                        let my = (y - y0) as usize;
                        for x in x0..x1 {
                            let mx = (x - x0) as usize;
                            let alpha = mask[my * cell_w_px as usize + mx];
                            if alpha > 0 {
                                let cover = f32::from(alpha) / 255.0;
                                let at = (y * width + x) as usize;
                                let under = pixels[at];
                                pixels[at] = std::array::from_fn(|n| {
                                    (f32::from(under[n]) + (f32::from(colour[n]) - f32::from(under[n])) * cover).round()
                                        as u8
                                });
                            }
                        }
                    }
                }
            }
            col += cw;
        }
    }
    Picture {
        width,
        height,
        pixels,
        rgba: None,
    }
}

/// How a back buffer's texel is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Texel {
    Rgba8,
    Bgra8,
    Rgb10a2,
    /// As [`Texel::Rgb10a2`] for an HDR10 output: PQ values in BT.2020, white at the paper white.
    Rgb10a2Pq,
    /// Four half floats; the colours are made linear.
    Rgba16f,
}

impl Texel {
    pub fn bytes(self) -> usize {
        if self == Texel::Rgba16f { 8 } else { 4 }
    }
}

/// An sRGB colour as PQ values in BT.2020 with white at `white` nits (SMPTE ST 2084; planes.frag does the same).
fn pq2020(rgb: [u8; 3], white: f32) -> [f32; 3] {
    let [r, g, b] = rgb.map(|v| (f32::from(v) / 255.0).powf(2.2) * white / 10000.0);
    let wide = [
        0.6274 * r + 0.3293 * g + 0.0433 * b,
        0.0691 * r + 0.9195 * g + 0.0114 * b,
        0.0164 * r + 0.0880 * g + 0.8956 * b,
    ];
    wide.map(|y| {
        let p = y.clamp(0.0, 1.0).powf(0.1593017578125);
        ((0.8359375 + 18.8515625 * p) / (1.0 + 18.6875 * p)).powf(78.84375)
    })
}

#[cfg(test)]
#[test]
fn sdr_colours_on_an_hdr_screen() {
    assert!(pq2020([0; 3], 203.0).iter().all(|&v| v < 0.001));
    // ITU-R BT.2408: 203 nits of white is 58 % of the PQ signal.
    assert!(pq2020([255; 3], 203.0).iter().all(|&v| (v - 0.58).abs() < 0.002));
    // Pure BT.709 red has some green and blue in BT.2020.
    let red = pq2020([255, 0, 0], 203.0);
    assert!(red[0] > red[1] && red[1] > red[2] && red[2] > 0.05);
}

/// An f32 in [0, 1] as an IEEE half (normal values and zero only).
fn half(v: f32) -> u16 {
    if v <= 0.0 {
        return 0;
    }
    let bits = v.to_bits();
    let exp = ((bits >> 23) & 0xFF) as i32 - 127 + 15;
    if exp <= 0 {
        return 0;
    }
    ((exp as u16) << 10) | ((bits >> 13) & 0x3FF) as u16
}

/// Writes `picture` into `to`, rows `pitch` bytes apart, as `texel`s.
/// The colours are display values: stored as they are in the eight- and
/// ten-bit formats (which the title's frame fills with display values),
/// made linear for the float one.
///
/// # Safety
/// `to` must be writable for `pitch * picture.height` bytes, and `pitch`
/// at least `picture.width * texel.bytes()`.
pub unsafe fn encode(picture: &Picture, texel: Texel, to: *mut u8, pitch: usize) {
    let linear = |v: u8| {
        let c = f32::from(v) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let white = if texel == Texel::Rgb10a2Pq { crate::hdr::paper_white() } else { 0.0 };
    for y in 0..picture.height as usize {
        let row = &picture.pixels[y * picture.width as usize..(y + 1) * picture.width as usize];
        // SAFETY: inside the caller's rows.
        let out = unsafe { to.add(y * pitch) };
        for (x, &[r, g, b]) in row.iter().enumerate() {
            // SAFETY: as above; `x` is below the width.
            unsafe {
                match texel {
                    Texel::Rgba8 => out
                        .add(4 * x)
                        .cast::<[u8; 4]>()
                        .write_unaligned([r, g, b, 255]),
                    Texel::Bgra8 => out
                        .add(4 * x)
                        .cast::<[u8; 4]>()
                        .write_unaligned([b, g, r, 255]),
                    Texel::Rgb10a2 => {
                        let ten = |v: u8| u32::from(v) * 1023 / 255;
                        let v = ten(r) | ten(g) << 10 | ten(b) << 20 | 3 << 30;
                        out.add(4 * x).cast::<u32>().write_unaligned(v);
                    }
                    Texel::Rgb10a2Pq => {
                        let [r, g, b] = pq2020([r, g, b], white).map(|v| (v * 1023.0 + 0.5) as u32);
                        let v = r | g << 10 | b << 20 | 3 << 30;
                        out.add(4 * x).cast::<u32>().write_unaligned(v);
                    }
                    Texel::Rgba16f => {
                        let v = [half(linear(r)), half(linear(g)), half(linear(b)), half(1.0)];
                        out.add(8 * x).cast::<[u16; 4]>().write_unaligned(v);
                    }
                }
            }
        }
    }
}

/// The panel to draw at `place`: its number, its picture and the look it
/// was drawn with (`look_of` gives it, or none if the panel does not fit;
/// a picture its owner paints for the `output` has none),
/// unless it is the one numbered `drawn`. Drawn outside the place's lock,
/// which [`show`] takes.
pub fn picture(
    place: Place,
    drawn: u64,
    output: (u32, u32),
    look_of: impl FnOnce(&Panel) -> Option<Look>,
) -> Option<(u64, Picture, Option<Look>)> {
    let (number, panel) = {
        let panel = SLOTS[place as usize].panel.lock().unwrap_or_else(|e| e.into_inner());
        let (number, panel) = panel.as_ref()?;
        if *number == drawn {
            return None;
        }
        (*number, panel.clone())
    };
    match panel {
        Content::Panel(panel) => {
            let look = look_of(&panel)?;
            Some((number, raster(&panel, look), Some(look)))
        }
        Content::Painted(paint) => {
            let (width, height, pixels) = paint(output.0, output.1)?;
            if width == 0 || height == 0 || pixels.len() != (width * height) as usize {
                return None;
            }
            let rgb = pixels.iter().map(|&[r, g, b, _]| [r, g, b]).collect();
            Some((number, Picture { width, height, pixels: rgb, rgba: Some(pixels) }, None))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A panel as tall as the full performance panel gets (all its pools and rows) fits at 720p,
    /// by a smaller scale if need be; the compact meter and the panel keep their scale at 4K.
    #[test]
    fn a_tall_corner_panel_is_scaled_down_to_fit_and_not_dropped() {
        let row = || Row { band: Band::Plain, spans: Vec::new() };
        let mut rows = vec![Row { band: Band::Head, spans: Vec::new() }, Row { band: Band::Bars(Vec::new()), spans: Vec::new() }];
        rows.extend((0..44).map(|_| row()));
        let panel = Panel { columns: 36, rows };
        for (w, h) in [(1280u32, 720u32), (1024, 768), (1366, 768)] {
            let look = fit_corner(&panel, 0.75, w, h).expect("fits");
            let (pw, ph) = size(&panel, &look);
            assert!(look.px(pw + 32) <= w && look.px(ph + 32) <= h, "{w}x{h}");
            assert!(look.scale >= 0.5);
        }
        assert_eq!(fit_corner(&panel, 1.5, 3840, 2160).map(|l| l.scale), Some(1.5));
        // One that cannot fit at a half is not drawn.
        let huge = Panel { columns: 36, rows: (0..200).map(|_| row()).collect() };
        assert!(fit_corner(&huge, 0.75, 1280, 720).is_none());
    }

    /// The classic menu's panel (76 columns, a title, 14 rows of options and the lines under them)
    /// is drawn whole at every output down to 720 rows and 1024 columns.
    #[test]
    fn the_classic_menu_panel_fits_small_outputs() {
        let row = |band| Row { band, spans: Vec::new() };
        let mut rows = vec![row(Band::Title), row(Band::Plain), row(Band::Rule)];
        rows.extend((0..14).map(|_| row(Band::Plain)));
        rows.push(row(Band::Rule));
        rows.extend((0..5).map(|_| row(Band::Plain)));
        rows.extend([row(Band::Rule), row(Band::Plain)]);
        let panel = Panel { columns: 76, rows };
        for (w, h) in [(1280u32, 720u32), (1024, 768), (1366, 768), (1920, 1080), (3840, 2160)] {
            let s = scale(&panel, w, h);
            assert!(s >= 1, "{w}x{h}");
            let (pw, ph) = size(&panel, &Look::menu(s));
            assert!(pw * s <= w && ph * s <= h);
        }
    }

    /// The cores' bars end at the right margin, stay clear of the text and are in the row's colours.
    #[test]
    fn the_cores_bars_are_drawn_between_the_text_and_the_margin() {
        let mut loads = vec![0u8; 24];
        loads[0] = 100;
        loads[23] = 50;
        for s in [0.5f32, 0.75, 1.0, 1.5] {
            let look = Look::corner(s);
            let p = raster(&Panel { columns: 18, rows: vec![cpu::row(None, &loads, 8)] }, look);
            let near = |c: [u8; 3]| {
                let at = p.pixels.iter().enumerate().filter(|(_, q)| **q == c).map(|(n, _)| n as u32 % p.width);
                (at.clone().min().expect("drawn"), at.max().expect("drawn"))
            };
            let (left, right) = (look.px(12 + 9 * CELL_W), look.px(12 + 18 * CELL_W));
            let (full, calm) = (near(tone(cpu::tone(100))), near(tone(cpu::tone(50))));
            assert!(full.0 >= left && full.1 < calm.0, "{s}: {full:?} {calm:?}");
            assert_eq!(calm.1, right - 1, "{s}");
        }
    }

    /// The card's bar begins where the cores' do, ends at the margin at 100%, and is of one colour
    /// at any use; without a figure there is the track alone.
    #[test]
    fn the_cards_bar_is_as_long_as_its_use_and_never_a_warning() {
        for s in (4..=32).map(|n| n as f32 / 8.0) {
            let look = Look::corner(s);
            let (left, right) = (look.px(12 + 9 * CELL_W), look.px(12 + 18 * CELL_W));
            let columns = |busy: Option<u8>, colour: [u8; 3]| {
                let p = raster(&Panel { columns: 18, rows: vec![gpu::row(busy)] }, look);
                let row = p.pixels.chunks(p.width as usize).max_by_key(|r| r.iter().filter(|q| **q == colour).count()).unwrap();
                let at = |q: &[u8; 3]| *q == colour;
                (row[..left as usize].iter().filter(|q| at(q)).count(), row[left as usize..].iter().filter(|q| at(q)).count() as u32, p.width)
            };
            let calm = tone(Tone::Value);
            assert_eq!(columns(Some(100), calm).1, right - left, "{s}");
            assert_eq!(columns(Some(100), calm).2, look.px(24 + 18 * CELL_W), "{s}");
            assert_eq!(columns(Some(50), calm).1, (right - left).div_ceil(2), "{s}");
            assert_eq!(columns(None, RULE).1, right - left, "{s}");
            for warning in [tone(cpu::tone(75)), tone(cpu::tone(100))] {
                assert_eq!(columns(Some(99), warning), (0, 0, look.px(24 + 18 * CELL_W)), "{s}");
            }
        }
    }
}
