//! The small notice in play that pipelines the scene needs are being made
//! (`LARP_SHADER_NOTICE`, the `F10` menu's `shader_notice`): the picture stands, or objects are
//! missing from it, and nothing else says why. The count across the top of the picture is of the
//! holds before play alone (`super::make`, `progress`).
//!
//! A pipeline is needed from the first draw or dispatch in play that finds it not made until it is
//! ([`Need`]), whether a thread waits for it or its draws are left out. The time in which any was
//! is what decides ([`Rule`]), looked at four times a second by the thread of the pipelines'
//! progress: the notice comes once that is [`LASTED`] of the last [`WINDOW`], so one long wait
//! brings it up as many short ones in a row do, and the few milliseconds of a pipeline made again
//! from its file do not. A draw whose pipeline is made does nothing for it.
//!
//! While every thread of the title waits it presents nothing, so the notice of such a wait shows
//! with the first picture after it, and stays from there ([`STAYS`]).
//!
//! A second notice, at the same place and never at the same time, tells that Windows is out of
//! memory (`LARP_MEMORY_NOTICE`, [`Memory`]): models and menus then load seconds late, and nothing
//! else says why. Memory that runs short during a load is told of once the world is in play
//! ([`set_load_probe`]), if it is still short then; a load that does not go on for want of it is
//! told of while it stands, and that does not count as told where the load goes on after all.
//!
//! A third, in the title's menu before it loads a world, tells that little of Windows' memory was
//! left as the run began ([`AtStart`]): the time at which closing a program still helps the load.
//! Once a start, and not where the launcher has told of it ([`TOLD`]).
//!
//! And what a key of the layer's has just switched ([`tell`]), for [`TELLS`]: the player asked for it,
//! so it goes before the pipelines' and is shown whatever `shader_notice` says.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use crate::overlay::{Band, Panel, Row, Span, Tone};

/// When the notice shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Choice {
    Off = 0,
    /// While the picture or the frame waits for a pipeline.
    #[default]
    Needed = 1,
    /// Also while pipelines are made in the background.
    Always = 2,
}

static CHOICE: AtomicU8 = AtomicU8::new(Choice::Needed as u8);

/// Shows the notice as `choice` says from now on.
pub fn set(choice: Choice) {
    CHOICE.store(choice as u8, Ordering::Relaxed);
}

fn choice() -> Choice {
    match CHOICE.load(Ordering::Relaxed) {
        0 => Choice::Off,
        2 => Choice::Always,
        _ => Choice::Needed,
    }
}

/// How much of the last [`WINDOW`] something was needed before it is said.
const LASTED: u64 = 250;
const WINDOW: u64 = 1_000;
/// How long the notice stays at least, from the first picture that shows it.
const STAYS: u64 = 1_500;
/// From this many seconds on it says for how long.
const LONG: u64 = 5;

/// Pipelines needed now, and the time in which any was.
struct Need {
    /// How many (the low [`Need::COUNT`] bits), and since when any is, in microseconds.
    now: AtomicU64,
    /// Microseconds in which any was, up to when the last none was.
    total: AtomicU64,
    /// Every one ever needed.
    ever: AtomicU64,
}

impl Need {
    const COUNT: u32 = 20;
    const ONE: u64 = 1;
    const MASK: u64 = (1 << Self::COUNT) - 1;

    const fn new() -> Need {
        Need { now: AtomicU64::new(0), total: AtomicU64::new(0), ever: AtomicU64::new(0) }
    }

    fn begin(&self, at: u64) {
        self.ever.fetch_add(1, Ordering::Relaxed);
        let _ = self.now.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |now| {
            Some(if now & Self::MASK == 0 { at << Self::COUNT | Self::ONE } else { now + Self::ONE })
        });
    }

    fn end(&self, at: u64) {
        let before = self.now.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |now| (now & Self::MASK != 0).then(|| now - Self::ONE));
        if let Ok(before) = before
            && before & Self::MASK == Self::ONE
        {
            self.total.fetch_add(at.saturating_sub(before >> Self::COUNT), Ordering::Relaxed);
        }
    }

    /// How many are needed at `at`, and the microseconds in which any was so far.
    fn read(&self, at: u64) -> (u64, u64) {
        let total = self.total.load(Ordering::Relaxed);
        let now = self.now.load(Ordering::Relaxed);
        let count = now & Self::MASK;
        (count, total + if count == 0 { 0 } else { at.saturating_sub(now >> Self::COUNT) })
    }
}

/// How long [`tell`]'s lines stay.
const TELLS: u64 = 4_000;
/// The lines last given to [`tell`], and when (ms).
static KEY: Mutex<Option<(&'static [&'static str], u64)>> = Mutex::new(None);

/// Shows the lines of these message keys for some seconds, in place of those of a call before.
pub fn tell(lines: &'static [&'static str]) {
    *KEY.lock().unwrap_or_else(|e| e.into_inner()) = Some((lines, clock() / 1000));
}

/// What is told at `now` (ms) of `last`, which goes once its time is over.
fn told_now(last: &mut Option<(&'static [&'static str], u64)>, now: u64) -> Option<Said> {
    last.take_if(|(_, at)| now.saturating_sub(*at) >= TELLS);
    last.map(|(lines, _)| Said::Key(lines))
}

static NEED: Need = Need::new();
/// Draws left out for a pipeline not made, so far.
static LEFT_OUT: AtomicU64 = AtomicU64::new(0);

/// Microseconds since the first look at the clock here.
fn clock() -> u64 {
    static FROM: OnceLock<Instant> = OnceLock::new();
    FROM.get_or_init(Instant::now).elapsed().as_micros() as u64
}

/// A draw or dispatch in play needs a pipeline that is not made ...
pub(crate) fn needed() {
    NEED.begin(clock());
}

/// ... and it is made now.
pub(crate) fn no_longer_needed() {
    NEED.end(clock());
}

/// A draw was left out: its pipeline is not made.
pub(super) fn draw_left_out() {
    LEFT_OUT.fetch_add(1, Ordering::Relaxed);
}

/// Whether something that comes and goes is shown, by how much of the time it is there: from
/// [`LASTED`] of the last [`WINDOW`] on, for [`STAYS`] at least.
#[derive(Default)]
struct Rule {
    /// Times (ms) and the time it was there up to each (us), oldest first: the last window's.
    seen: VecDeque<(u64, u64)>,
    shown: Option<Showing>,
}

struct Showing {
    /// The presents when it came up, and when a later one was seen.
    presents: u64,
    from: Option<u64>,
    /// About when what it tells of began.
    began: u64,
}

impl Rule {
    /// Whether it shows at `now` (ms), when it was there for `total` us and so many `presents`
    /// were made.
    fn step(&mut self, now: u64, total: u64, presents: u64) -> bool {
        self.seen.push_back((now, total));
        while self.seen.get(1).is_some_and(|&(at, _)| at + WINDOW <= now) {
            self.seen.pop_front();
        }
        let there = total.saturating_sub(self.seen[0].1) / 1000;
        let due = there >= LASTED;
        match &mut self.shown {
            None if due => self.shown = Some(Showing { presents, from: None, began: now.saturating_sub(there) }),
            None => {}
            Some(s) => {
                if s.from.is_none() && s.presents != presents {
                    s.from = Some(now);
                }
                if !due && s.from.is_some_and(|from| from + STAYS <= now) {
                    self.shown = None;
                }
            }
        }
        self.shown.is_some()
    }
}

/// What the notice says.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Said {
    Needed {
        count: u64,
        /// For so many seconds, if long.
        seconds: Option<u64>,
        /// Draws are left out meanwhile.
        missing: bool,
        /// Being made beside those.
        behind: u64,
    },
    /// Nothing waits for them.
    Behind(u64),
    /// Little of Windows' memory was left at the start.
    LittleLeft,
    /// What a key switched ([`tell`]).
    Key(&'static [&'static str]),
}

/// Little of it is left as the run begins under this much commit. In players' logs two of three
/// runs that began so came under 1 GB later, one of eight with up to 4 GB more, and next to none
/// with more than that.
const LITTLE_LEFT: u64 = 12 << 30;
/// Set by the launcher for a start before which it told of it.
const TOLD: &str = "LARP_MEMORY_TOLD";

/// When the notice that little memory was left at the start shows: once, in the menu before a world
/// is loaded, for [`MEMORY_STAYS`] from its first picture.
#[derive(Default)]
enum AtStart {
    #[default]
    Waits,
    /// The presents when it came up, and when a later one was seen.
    Shows(u64, Option<u64>),
    Over,
}

impl AtStart {
    /// Whether it shows at `now` (ms). `little`, whether little was left at the start and still is
    /// (`None`: not looked yet); `menu` and `playing`, whether the title is in its menu before a
    /// world, or in the world; `free`, whether nothing is in its place or over it.
    fn step(&mut self, now: u64, presents: u64, little: impl FnOnce() -> Option<bool>, [menu, playing]: [bool; 2], free: bool) -> bool {
        match self {
            AtStart::Over => {}
            _ if playing => *self = AtStart::Over,
            AtStart::Waits => match little() {
                Some(false) => *self = AtStart::Over,
                Some(true) if menu && free => *self = AtStart::Shows(presents, None),
                _ => {}
            },
            AtStart::Shows(at, from) => {
                if from.is_none() && *at != presents {
                    *from = Some(now);
                }
                if from.is_some_and(|from| from + MEMORY_STAYS <= now) {
                    *self = AtStart::Over;
                }
            }
        }
        matches!(self, AtStart::Shows(..))
    }
}

/// Whether little was left at the start and still is, if the first look was made.
fn little_left() -> Option<bool> {
    let [left, limit] = crate::commitmem::at_start();
    (limit != 0).then(|| left < LITTLE_LEFT && crate::commitmem::left() < LITTLE_LEFT && std::env::var_os(TOLD).is_none())
}

/// How long the memory notice stays from the first picture that shows it, and how long after it
/// came up it does not come again.
const MEMORY_STAYS: u64 = 15_000;
const MEMORY_APART: u64 = 300_000;
/// How long after memory ran short it is still told of: it waits so long for the other notice to go.
const MEMORY_RECENT: u64 = 30_000;
/// Memory found short during a load is not told of with more commit left than this (bytes) once
/// the world is in play.
const MEMORY_ENOUGH: u64 = 2 << 30;

static LOAD_OVER: OnceLock<fn() -> bool> = OnceLock::new();

/// The front end's answer to whether the world is in play: the title's load is over and the
/// player's camera runs. Asked at each look.
pub fn set_load_probe(probe: fn() -> bool) {
    let _ = LOAD_OVER.set(probe);
}

/// When the memory notice shows, look by look (times in ms).
#[derive(Default)]
struct Memory {
    /// Times the memory was found short so far, and when that last rose.
    times: u64,
    short_at: Option<u64>,
    /// It is noted from before play: whether it still is short is asked before it is told of.
    before_play: bool,
    /// When it last came up.
    came: Option<u64>,
    /// While it shows: the presents when it came up, and when a later one was seen.
    shown: Option<(u64, Option<u64>)>,
    /// It came up in a load that does not go on.
    in_load: bool,
}

impl Memory {
    /// Whether it shows at `now`: Windows' memory was found short `times` so far; `playing`, whether
    /// the world is in play; `stuck`, whether a load does not go on for want of it; `free`, whether nothing is in its place or over it; `left`, the commit
    /// left now, in bytes.
    fn step(&mut self, now: u64, presents: u64, times: u64, [playing, stuck]: [bool; 2], free: bool, left: impl FnOnce() -> u64) -> bool {
        let in_load = !playing;
        let playing = playing || stuck;
        if times != self.times {
            (self.times, self.short_at, self.before_play) = (times, Some(now), false);
        }
        if !playing && self.short_at.is_some_and(|at| now - at < MEMORY_RECENT) {
            // Kept for as long as the load takes.
            (self.short_at, self.before_play) = (Some(now), true);
        }
        if playing && self.before_play {
            self.before_play = false;
            if left() > MEMORY_ENOUGH {
                self.short_at = None;
            }
        }
        match &mut self.shown {
            Some((at, from)) => {
                if from.is_none() && *at != presents {
                    *from = Some(now);
                }
                if !playing && self.in_load {
                    self.came = None;
                }
                if !playing || from.is_some_and(|from| from + MEMORY_STAYS <= now) {
                    self.shown = None;
                }
            }
            None => {
                let recent = self.short_at.is_some_and(|at| now - at < MEMORY_RECENT);
                if playing && free && recent && self.came.is_none_or(|came| came + MEMORY_APART <= now) {
                    (self.came, self.in_load) = (Some(now), in_load);
                    self.shown = Some((presents, None));
                }
            }
        }
        self.shown.is_some()
    }
}

/// Whether memory is told of (`LARP_MEMORY_NOTICE`): not under Wine unless asked, whose figures
/// and page file are not Windows'.
fn tells_of_memory() -> bool {
    use crate::caps::Switch;
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| match Switch::from_env_or("LARP_MEMORY_NOTICE", Switch::Auto) {
        Switch::Off => false,
        Switch::On => true,
        Switch::Auto => !crate::host::on_wine(),
    })
}

/// The memory notice's lines.
pub(crate) const MEMORY: [&str; 4] =
    ["overlay.memory_short", "overlay.memory_late", "overlay.memory_programs", "overlay.memory_page_file"];

/// The lines of the one in the menu.
pub(crate) const MEMORY_LOW: [&str; 4] =
    ["overlay.memory_low", "overlay.memory_low_load", "overlay.memory_low_close", "overlay.memory_low_or"];

/// The memory notice, its lines by `text`.
pub(crate) fn memory_panel(text: impl Fn(&str) -> String) -> Panel {
    lines_panel(&MEMORY, text)
}

fn lines_panel(keys: &[&str], text: impl Fn(&str) -> String) -> Panel {
    let rows: Vec<Row> = keys
        .iter()
        .enumerate()
        .map(|(i, key)| Row {
            band: Band::Plain,
            spans: vec![Span { column: 0, text: text(key), tone: if i == 0 { Tone::Text } else { Tone::Dim } }],
        })
        .collect();
    let columns = rows.iter().map(|r| larp_core::i18n::display_width(&r.spans[0].text) as u16).max().unwrap_or(0);
    Panel { columns: columns.min(COLUMNS), rows }
}

/// The counts at one look.
#[derive(Clone, Copy, Default, Debug)]
struct Look {
    /// Milliseconds.
    now: u64,
    presents: u64,
    /// Needed now, the microseconds in which any was, and every one ever needed.
    needed: u64,
    needed_us: u64,
    ever: u64,
    left_out: u64,
    /// Queued or being made, the needed ones too.
    waiting: u64,
}

/// What decides on the notice and on the meter's count, look by look.
#[derive(Default)]
struct Notice {
    need: Rule,
    making: Rule,
    /// The microseconds in which any pipeline was queued or being made, as far as the looks saw.
    making_us: u64,
    last: Option<Look>,
    left_out_at: Option<u64>,
    /// The counts last said of either kind: they stand while the notice stays on after the last.
    count: u64,
    seconds: Option<u64>,
    behind: u64,
}

impl Notice {
    /// What to show at `look`, and the count for the meter (0: none).
    fn step(&mut self, look: Look, choice: Choice) -> (Option<Said>, u64) {
        let last = self.last.replace(look).unwrap_or(look);
        // (there at two looks in a row: a single one says nothing of the time between)
        if look.waiting != 0 && last.waiting != 0 {
            self.making_us += (look.now - last.now) * 1000;
        }
        if look.left_out != last.left_out {
            self.left_out_at = Some(look.now);
        }
        let need = self.need.step(look.now, look.needed_us, look.presents);
        let making = self.making.step(look.now, self.making_us, look.presents);
        if look.waiting != 0 {
            self.behind = look.waiting;
        }
        let meter = if making || need { self.behind.max(look.needed) } else { 0 };
        let Some(began) = self.need.shown.as_ref().map(|s| s.began) else {
            (self.count, self.seconds) = (0, None);
            let said = (choice == Choice::Always && making).then_some(Said::Behind(self.behind));
            return (said, meter);
        };
        if look.needed != 0 {
            self.count = look.needed;
            self.seconds = Some((look.now - began) / 1000).filter(|&s| s >= LONG);
        } else if self.count == 0 {
            self.count = (look.ever - last.ever).max(1);
        }
        let said = Said::Needed {
            count: self.count,
            seconds: self.seconds,
            missing: self.left_out_at.is_some_and(|at| look.now - at < WINDOW),
            behind: look.waiting.saturating_sub(look.needed),
        };
        ((choice != Choice::Off).then_some(said), meter)
    }
}

/// The count for the compact meter: pipelines being made, once that lasts; else 0.
static METER: AtomicU64 = AtomicU64::new(0);

pub(crate) fn for_the_meter() -> u64 {
    METER.load(Ordering::Relaxed)
}

/// The same count by the same rule for the Vulkan layer, which has `waiting` pipelines queued or being made in play.
/// Asked as often as [`look`] looks.
pub(crate) fn meter_of(waiting: u64) -> u64 {
    static OF: Mutex<Option<Notice>> = Mutex::new(None);
    let look = Look { now: clock() / 1000, presents: crate::overlay::perf::presents(), needed: 0, needed_us: 0, ever: 0, left_out: 0, waiting };
    OF.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().step(look, Choice::Off).1
}

/// One look, four times a second: `playing`, whether the title is in play and not held, `menu`,
/// whether it is in its menu before that and not held, and so many pipelines `waiting`, queued or
/// being made.
pub(super) fn look(playing: bool, menu: bool, waiting: u64) {
    struct Looks {
        notice: Option<Notice>,
        shown: Option<Said>,
        memory: Memory,
        at_start: AtStart,
        memory_shown: bool,
        /// The language the memory notice was last made ready in.
        ready_in: Option<&'static str>,
    }
    static STATE: Mutex<Looks> = Mutex::new(Looks {
        notice: None,
        shown: None,
        memory: Memory { times: 0, short_at: None, before_play: false, came: None, shown: None, in_load: false },
        at_start: AtStart::Waits,
        memory_shown: false,
        ready_in: None,
    });
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Looks { notice, shown, memory, at_start, memory_shown, ready_in } = &mut *state;
    let (said, meter) = if playing {
        let at = clock();
        let (needed, needed_us) = NEED.read(at);
        let look = Look {
            now: at / 1000,
            presents: crate::overlay::perf::presents(),
            needed,
            needed_us,
            ever: NEED.ever.load(Ordering::Relaxed),
            left_out: LEFT_OUT.load(Ordering::Relaxed),
            waiting,
        };
        notice.get_or_insert_default().step(look, choice())
    } else {
        *notice = None;
        (None, 0)
    };
    METER.store(meter, Ordering::Relaxed);
    let mut tells = false;
    if tells_of_memory() {
        // Made while there is memory for it; when it is shown only a flag changes.
        let language = larp_core::i18n::language();
        if *ready_in != Some(language) && !*memory_shown {
            *ready_in = Some(language);
            crate::overlay::keep_ready(memory_panel(|key| larp_core::i18n::text(key).to_owned()));
        }
        let [times, left, limit] = crate::commitmem::short();
        let free = said.is_none() && !crate::overlay::covers_notices();
        let first = memory.came.is_none();
        let in_world = LOAD_OVER.get().is_none_or(|probe| probe()) && playing;
        let stuck = playing && crate::pager::pressure::held_for_commit();
        tells = memory.step(clock() / 1000, crate::overlay::perf::presents(), times, [in_world, stuck], free, crate::commitmem::left);
        if tells && first {
            tracing::warn!(
                "memory notice: shown for the first time, Windows is out of memory: {left} MB of commit left of a limit of \
                 {limit} MB; models and menus load late (LARP_MEMORY_NOTICE=0 shows none)"
            );
        }
    }
    // One after the other: the shaders' waits while the memory's stands.
    let mut said = said.filter(|_| !tells);
    if tells_of_memory() {
        let free = !tells && !crate::overlay::covers_notices();
        if at_start.step(clock() / 1000, crate::overlay::perf::presents(), little_left, [menu, playing], free) {
            if *shown != Some(Said::LittleLeft) {
                let [left, limit] = crate::commitmem::at_start().map(|b| b >> 20);
                tracing::warn!(
                    "memory notice: shown in the menu, Windows had {left} MB of commit left of a limit of {limit} MB at the start \
                     (under {} MB; LARP_MEMORY_NOTICE=0 shows none)",
                    LITTLE_LEFT >> 20
                );
            }
            said = Some(Said::LittleLeft);
        }
    }
    if let Some(key) = told_now(&mut KEY.lock().unwrap_or_else(|e| e.into_inner()), clock() / 1000).filter(|_| !tells) {
        said = Some(key);
    }
    if said != *shown {
        match &said {
            Some(said) => crate::overlay::show_notice(panel(said)),
            None => crate::overlay::hide_notice(),
        }
        *shown = said;
    }
    if tells != *memory_shown {
        if tells { crate::overlay::show_memory() } else { crate::overlay::hide_memory() }
        *memory_shown = tells;
    }
}

/// The widest the notice gets, in characters: a third of a 16:9 output with its margins.
pub(crate) const COLUMNS: u16 = 44;

/// `n` with its thousands apart, as the language shown writes it.
fn thousands(n: u64) -> String {
    let apart = match larp_core::i18n::language() {
        "de" | "es" | "pt-BR" | "tr" => '.',
        "fr" | "pl" => ' ',
        _ => ',',
    };
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, d) in digits.chars().enumerate() {
        if i != 0 && (digits.len() - i) % 3 == 0 {
            out.push(apart);
        }
        out.push(d);
    }
    out
}

/// The notice: what is made, and under it what is missing meanwhile or how many more are made.
fn panel(said: &Said) -> Panel {
    use larp_core::i18n::{display_width, format, text};
    let (first, second) = match *said {
        Said::Needed { count, seconds, missing, behind } => {
            let count = thousands(count);
            let first = match seconds {
                None => format("overlay.shaders_needed", &[&count]),
                Some(s) => format("overlay.shaders_needed_long", &[&count, &s]),
            };
            let second = if missing {
                Some(text("overlay.shaders_missing").to_owned())
            } else {
                (behind != 0).then(|| format("overlay.shaders_behind", &[&thousands(behind)]))
            };
            (first, second)
        }
        Said::LittleLeft => return lines_panel(&MEMORY_LOW, |key| text(key).to_owned()),
        Said::Key(lines) => return lines_panel(lines, |key| text(key).to_owned()),
        Said::Behind(count) => (format("overlay.shaders_background", &[&thousands(count)]), None),
    };
    let row = |text: String, tone| Row { band: Band::Plain, spans: vec![Span { column: 0, text, tone }] };
    let columns = [Some(&first), second.as_ref()].into_iter().flatten().map(|t| display_width(t) as u16).max().unwrap_or(0);
    let tone = if matches!(said, Said::Behind(_)) { Tone::Dim } else { Tone::Text };
    let rows = std::iter::once(row(first, tone)).chain(second.map(|t| row(t, Tone::Dim))).collect();
    Panel { columns: columns.min(COLUMNS), rows }
}

/// The notice at its fullest, for the overlay's tests.
#[cfg(test)]
pub(crate) fn examples() -> Vec<(&'static str, Panel)> {
    let needed = |count, seconds, missing, behind| Said::Needed { count, seconds, missing, behind };
    [
        ("needed", needed(3, None, false, 0)),
        ("missing", needed(3, None, true, 1240)),
        ("long", needed(128, Some(12), false, 91_240)),
        ("background", Said::Behind(1240)),
    ]
    .map(|(name, said)| (name, panel(&said)))
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Looks four times a second at a play in which the pipelines of `needs` (from, to, in ms) are
    /// needed; a picture is presented at each look but between `frozen`. What was said at each.
    fn played(needs: &[(u64, u64)], frozen: (u64, u64), until: u64, choice: Choice) -> Vec<(u64, Option<Said>, u64)> {
        let need = Need::new();
        let mut events: Vec<(u64, bool)> = needs.iter().flat_map(|&(a, b)| [(a, true), (b, false)]).collect();
        events.sort();
        let mut events = events.into_iter().peekable();
        let (mut notice, mut presents, mut out) = (Notice::default(), 0, Vec::new());
        for now in (0..=until).step_by(250) {
            while let Some((at, begins)) = events.next_if(|e| e.0 <= now) {
                if begins { need.begin(at * 1000) } else { need.end(at * 1000) }
            }
            presents += u64::from(now < frozen.0 || now >= frozen.1);
            let (needed, needed_us) = need.read(now * 1000);
            let ever = need.ever.load(Ordering::Relaxed);
            let (said, meter) = notice.step(Look { now, presents, needed, needed_us, ever, left_out: 0, waiting: needed }, choice);
            out.push((now, said, meter));
        }
        out
    }

    /// The first and the last look it showed at.
    fn shown(looks: &[(u64, Option<Said>, u64)]) -> Option<(u64, u64)> {
        let mut at = looks.iter().filter(|l| l.1.is_some()).map(|l| l.0);
        let first = at.next()?;
        Some((first, at.next_back().unwrap_or(first)))
    }

    /// The memory notice at looks four times a second up to `until`: from when to when it showed.
    /// `short`, when memory was found short; `other`, when the shaders' notice stands or the menu is
    /// over it; `frozen`, when nothing is presented.
    fn told(short: &[u64], other: (u64, u64), frozen: (u64, u64), until: u64) -> Vec<(u64, u64)> {
        told_after_load(short, NEVER, 0, other, frozen, until)
    }

    /// As [`told`], with a load from and to `load` and `left` bytes of commit left whenever asked.
    fn told_after_load(short: &[u64], load: (u64, u64), left: u64, other: (u64, u64), frozen: (u64, u64), until: u64) -> Vec<(u64, u64)> {
        let (mut memory, mut presents, mut out) = (Memory::default(), 0, Vec::<(u64, u64)>::new());
        let mut was = false;
        for now in (0..=until).step_by(250) {
            presents += u64::from(now < frozen.0 || now >= frozen.1);
            let times = short.iter().filter(|&&at| at <= now).count() as u64;
            let playing = now < load.0 || now >= load.1;
            let shows = memory.step(now, presents, times, [playing, false], now < other.0 || now >= other.1, || left);
            match (was, shows) {
                (false, true) => out.push((now, now)),
                (_, true) => out.last_mut().unwrap().1 = now,
                _ => {}
            }
            was = shows;
        }
        out
    }

    #[test]
    fn short_memory_is_told_of_for_15_seconds_and_once_in_5_minutes() {
        assert_eq!(told(&[], NEVER, NEVER, 60_000), []);
        assert_eq!(told(&[10_000], NEVER, NEVER, 900_000), [(10_000, 25_000)]);
        // Short all the time: again 5 minutes after it came up, not before.
        let always: Vec<u64> = (10..700).map(|s| s * 1000).collect();
        assert_eq!(told(&always, NEVER, NEVER, 699_000), [(10_000, 25_000), (310_000, 325_000), (610_000, 625_000)]);
        // Short a second time a minute later, and well again: not told of late.
        assert_eq!(told(&[10_000, 70_000], NEVER, NEVER, 900_000).len(), 1);
    }

    #[test]
    fn the_memory_notice_waits_for_the_other_and_for_a_picture() {
        assert_eq!(told(&[10_000], (9_000, 20_000), NEVER, 60_000)[0].0, 20_000);
        // Too long after it to be of use.
        assert_eq!(told(&[10_000], (9_000, 45_000), NEVER, 90_000), []);
        // Up already, the other waits and it stays its time.
        assert_eq!(told(&[10_000], (12_000, 20_000), NEVER, 60_000), [(10_000, 25_000)]);
        // Nothing presented for 23 s: its time counts from the first picture after them.
        assert_eq!(told(&[10_000], NEVER, (10_000, 33_000), 90_000), [(10_000, 47_750)]);
    }

    /// When it shows in the menu: held by the pipelines up to 10 s, a world from `world` on, and the
    /// first look at the memory at 4 s says `little`.
    fn in_menu(little: bool, world: u64, other: (u64, u64)) -> Option<(u64, u64)> {
        let mut s = AtStart::default();
        let shows: Vec<u64> = (0..200_000)
            .step_by(250)
            .filter(|&now| {
                let place = [(10_000..world).contains(&now), now >= world];
                s.step(now, now, || (now >= 4_000).then_some(little), place, now < other.0 || now >= other.1)
            })
            .collect();
        shows.first().map(|&first| (first, *shows.last().unwrap()))
    }

    #[test]
    fn little_memory_at_the_start_is_told_of_once_in_the_menu() {
        assert_eq!(in_menu(false, 100_000, NEVER), None);
        assert_eq!(in_menu(true, 100_000, NEVER), Some((10_000, 25_000)));
        // The progress is over it for a while.
        assert_eq!(in_menu(true, 100_000, (0, 20_000)), Some((20_000, 35_000)));
        // It goes with the menu, and is not shown late in the world.
        assert_eq!(in_menu(true, 15_000, NEVER), Some((10_000, 14_750)));
        assert_eq!(in_menu(true, 15_000, (0, 16_000)), None);
        assert_eq!(in_menu(true, 10_000, NEVER), None);
    }

    #[test]
    fn the_memory_notice_goes_with_play() {
        let mut m = Memory::default();
        assert!(!m.step(0, 1, 1, [false; 2], true, || 0), "not before play");
        assert!(m.step(250, 2, 1, [true, false], true, || 0));
        assert!(!m.step(500, 3, 1, [false; 2], true, || 0));
        assert!(!m.step(750, 4, 2, [true, false], true, || 0), "nor again at once");
    }

    #[test]
    fn a_load_that_does_not_go_on_for_want_of_memory_is_told_of_in_it() {
        // Short from 1 s on in a load up to 100 s that stands from 20 s to `until`: when it shows.
        let told = |until: u64| -> Vec<u64> {
            let mut m = Memory::default();
            let playing = |now: u64| [now >= 100_000, (20_000..until).contains(&now)];
            (0..130_000).step_by(250).filter(|&now| m.step(now, now, now / 1000, playing(now), true, || 0)).collect()
        };
        // It stood long enough for the whole notice, which is not told again in play so soon.
        let long = told(90_000);
        assert_eq!((long[0], *long.last().unwrap()), (20_000, 35_000));
        // It went on after 2 s: told of in play, whole.
        let short = told(22_000);
        assert!(short.contains(&20_000) && !short.contains(&22_000) && !short.contains(&99_750));
        assert!(short.contains(&100_000) && short.contains(&115_000));
    }

    #[test]
    fn memory_short_during_a_load_is_told_of_in_play_if_it_still_is() {
        const LOAD: (u64, u64) = (0, 120_000);
        let told = |short: &[u64], left, other, frozen| told_after_load(short, LOAD, left, other, frozen, 400_000);
        // Its whole time from the first picture in play, however long ago the shortage was.
        assert_eq!(told(&[10_000], MEMORY_ENOUGH, NEVER, NEVER), [(120_000, 135_000)]);
        assert_eq!(told(&[10_000], MEMORY_ENOUGH, NEVER, (110_000, 130_000)), [(120_000, 144_750)]);
        // Enough of it by then.
        assert_eq!(told(&[10_000], MEMORY_ENOUGH + 1, NEVER, NEVER), []);
        // Short again in play: told of whatever is left at that moment.
        assert_eq!(told(&[10_000, 150_000], MEMORY_ENOUGH + 1, NEVER, NEVER), [(150_000, 165_000)]);
        // Something else is in its place as play begins.
        assert_eq!(told(&[10_000], 0, (100_000, 125_000), NEVER)[0].0, 125_000);
        // Short well before a load, and not in it: too long ago.
        assert_eq!(told_after_load(&[10_000], (60_000, 90_000), 0, (0, 60_000), NEVER, 200_000), []);
    }

    /// Its lines are whole at the widest it gets, in every language.
    #[test]
    fn the_memory_notices_lines_fit_in_every_language() {
        for (language, _) in larp_core::i18n::languages() {
            let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../locales/{language}.json"));
            let file = std::fs::read_to_string(&file).unwrap();
            for key in MEMORY.into_iter().chain(MEMORY_LOW).chain(["controls.on_foot.on", "controls.on_foot.on_hint", "controls.on_foot.off"]) {
                let line = file.lines().find_map(|l| l.trim().strip_prefix(&format!("\"{key}\": \""))).unwrap_or_else(|| panic!("{language}: {key}"));
                let text = line.trim_end_matches(',').trim_end_matches('"');
                assert!(larp_core::i18n::display_width(text) <= COLUMNS.into(), "{language}: {text}");
            }
        }
    }

    #[test]
    fn what_a_key_switched_is_told_for_four_seconds_the_last_one_only() {
        const ON: &[&str] = &["controls.on_foot.on"];
        const OFF: &[&str] = &["controls.on_foot.off"];
        let mut last = Some((ON, 1_000));
        assert_eq!(told_now(&mut last, 1_000), Some(Said::Key(ON)));
        assert_eq!(told_now(&mut last, 4_999), Some(Said::Key(ON)));
        last = Some((OFF, 4_999));
        assert_eq!(told_now(&mut last, 5_100), Some(Said::Key(OFF)));
        assert_eq!((told_now(&mut last, 9_000), last), (None, None));
    }

    const NEVER: (u64, u64) = (u64::MAX, u64::MAX);

    #[test]
    fn one_pipeline_is_told_of_once_it_lasts_and_for_a_second_and_a_half() {
        // From the first one on; it goes about a second after the last.
        assert_eq!(shown(&played(&[(1000, 4000)], NEVER, 9000, Choice::Needed)), Some((1250, 4750)));
        // A wait that ends between two looks is told of all the same, and does not flash.
        let looks = played(&[(1010, 1400)], NEVER, 9000, Choice::Needed);
        let (from, to) = shown(&looks).expect("shown");
        assert!(from <= 1500 && to - from >= STAYS && to - from <= STAYS + 500, "{from} {to}");
        assert!(matches!(looks.iter().find_map(|l| l.1), Some(Said::Needed { count: 1, seconds: None, missing: false, behind: 0 })));
    }

    #[test]
    fn what_is_made_in_a_moment_is_not_told_of() {
        assert_eq!(shown(&played(&[(1000, 1200)], NEVER, 5000, Choice::Needed)), None);
        // Pipelines made again from their files, 5 ms each, one after the other.
        let small: Vec<_> = (0..40).map(|n| (1000 + n * 100, 1005 + n * 100)).collect();
        assert_eq!(shown(&played(&small, NEVER, 9000, Choice::Needed)), None);
        // As many of 60 ms are a stutter.
        let long: Vec<_> = (0..40).map(|n| (1000 + n * 100, 1060 + n * 100)).collect();
        assert!(shown(&played(&long, NEVER, 9000, Choice::Needed)).is_some_and(|(from, to)| from <= 1500 && to >= 5000));
    }

    /// With every thread of the title waiting nothing is presented: it stays from the first
    /// picture after the wait on.
    #[test]
    fn after_a_freeze_it_stays_long_enough_to_be_read() {
        let looks = played(&[(1000, 3000)], (1000, 3000), 9000, Choice::Needed);
        let (_, to) = shown(&looks).expect("shown");
        assert!((3000 + STAYS - 250..=3000 + STAYS).contains(&to), "{to}");
    }

    #[test]
    fn a_long_one_says_for_how_long() {
        let looks = played(&[(1000, 9000), (2000, 7000)], NEVER, 12_000, Choice::Needed);
        let at = |t: u64| looks.iter().find(|l| l.0 == t).unwrap().1;
        assert!(matches!(at(5500), Some(Said::Needed { count: 2, seconds: None, .. })), "{:?}", at(5500));
        assert!(matches!(at(6500), Some(Said::Needed { count: 2, seconds: Some(5), .. })), "{:?}", at(6500));
        // What was said last stands until it goes.
        assert!(matches!(at(9500), Some(Said::Needed { count: 1, seconds: Some(7), .. })), "{:?}", at(9500));
    }

    #[test]
    fn the_choice_says_whether_and_the_background_only_where_asked() {
        assert_eq!(shown(&played(&[(1000, 4000)], NEVER, 6000, Choice::Off)), None);
        let background = |choice| {
            let mut notice = Notice::default();
            (0..8)
                .map(|n| notice.step(Look { now: n * 250, presents: n, waiting: if n < 6 { 1240 } else { 0 }, ..Look::default() }, choice))
                .collect::<Vec<_>>()
        };
        assert!(background(Choice::Needed).iter().all(|s| s.0.is_none()));
        assert_eq!(background(Choice::Always)[1..], [(Some(Said::Behind(1240)), 1240); 7]);
        // The meter's count does not go by the choice.
        assert!(background(Choice::Off)[1..].iter().all(|s| *s == (None, 1240)));
    }

    #[test]
    fn objects_are_missing_only_while_draws_are_left_out() {
        let mut notice = Notice::default();
        let missing: Vec<bool> = (0..16u64)
            .map(|n| {
                let look = Look { now: n * 250, presents: n, needed: 1, needed_us: n * 250_000, ever: 1, left_out: n.min(6), waiting: 11 };
                matches!(notice.step(look, Choice::Needed).0, Some(Said::Needed { missing: true, behind: 10, .. }))
            })
            .collect();
        // (looks 1 to 6 saw more of them; a second after the last it is no longer said)
        assert_eq!(missing, (0..16).map(|n| (1..10).contains(&n)).collect::<Vec<_>>());
    }

    #[test]
    fn needs_that_overlap_count_the_time_once() {
        let need = Need::new();
        need.begin(1_000);
        need.begin(2_000);
        assert_eq!(need.read(3_000), (2, 2_000));
        need.end(4_000);
        need.end(6_000);
        assert_eq!(need.read(9_000), (0, 5_000));
        // One end too many is none.
        need.end(9_500);
        need.begin(10_000);
        assert_eq!(need.read(10_500), (1, 5_500));
    }

    /// Each language's lines at their longest fit the notice.
    #[test]
    fn every_languages_lines_fit() {
        for file in ["de", "en", "es", "fr", "pl", "pt-BR", "tr", "zh-CN", "zh-TW"] {
            let path = format!("{}/../../locales/{file}.json", env!("CARGO_MANIFEST_DIR"));
            let all = std::fs::read_to_string(path).expect("the catalog");
            for key in ["needed", "needed_long", "missing", "behind", "background"] {
                let line = all.lines().find(|l| l.contains(&format!("\"overlay.shaders_{key}\""))).unwrap_or_else(|| panic!("{file}: {key}"));
                let text = line.split('"').nth(3).expect("a text").replace("{0}", "91,240").replace("{1}", "120");
                assert!(larp_core::i18n::display_width(&text) <= usize::from(COLUMNS), "{file}: {text}");
            }
        }
    }
}
