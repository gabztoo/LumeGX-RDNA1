//! The PC check: how the card, the processor and the memory do for the game, what of Windows' setup is worth a look,
//! which profile fits, and the light beside PLAY. No window here: [`Checker`] reads the PC on a thread of its own,
//! [`Check::of`] judges what was read, [`light`] puts it together with what is asked anew.
//!
//! Only read: nothing of Windows is changed and nothing of the PC is sent anywhere. What cannot be read is
//! "unidentified": it has no rating, is never counted and never keeps the game from starting.

#[path = "pccheck_texts.rs"]
pub mod texts;

use self::texts::Text;
use crate::paths::{GameExe, Layer, Root};
use crate::pcfacts::Facts;
use crate::profiles::{self, By, Fit, Host, Pc, sold_gb};
pub use crate::ratings::Rating;
use crate::settings::Settings;
use crate::system::{self, Drive, Hardware, InUse, Maker, PageFile, Rebar};
use crate::texts::{Lang, fmt, text};
use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

// =====================================================================================================================
// THE LIMITS OF THE SETUP'S LINES, all of them here and nowhere else. The card's, the processor's and the memory's
// ratings are not among them: those are the ratings file's ([`crate::ratings`]).
// =====================================================================================================================
pub mod limits {
    use super::{Drive, State};

    /// What the game takes of RAM and page file (the text `m_memory`): under this it closes. From here up to what the
    /// start asks about (`PageFile::is_enough`, 40 GB) it could be better.
    pub const RUN_GB: f64 = 30.0;
    /// Room for what grows, in GB: the page file at this size (less what it has already), LumeGX's shader cache, and what
    /// the graphics driver keeps of shaders in the player's profile. With less than their sum on a drive it could be better.
    pub const PAGE_FILE_GB: f64 = 20.0;
    pub const CACHE_GB: f64 = 10.0;
    pub const DRIVER_CACHE_GB: f64 = 5.0;
    /// Under this, or that sum where it is less, it needs fixing.
    pub const FREE_FIX_GB: f64 = 10.0;
    pub const fn drive(drive: Drive) -> State {
        match drive {
            Drive::Nvme | Drive::Ssd => State::Ok,
            Drive::Hdd => State::Better,
        }
    }
    /// AMD's oldest driver recommended (the owner's word), and the day its driver is dated.
    pub const AMD_DRIVER: [u32; 3] = [26, 11, 2];
    pub const AMD_DRIVER_DAY: [u32; 3] = [2026, 11, 17];
    /// How far under its rating the memory's speed may be, in MT/s, before it is worth a word.
    pub const RAM_UNDER_MTS: u32 = 200;
    /// The lanes from which a card's slot is no matter, though the card could use more.
    pub const LANES_ENOUGH: u32 = 8;
}

// ---------------------------------------------------------------------------------------------------------------------
// Words.

/// What fills a text's `{0}`: a number is written as the language does.
#[derive(Clone, Debug, PartialEq)]
pub enum Arg {
    Said(String),
    Number(f64),
}

/// Something for the player to read, in whatever language the window has: [`Words::text`].
#[derive(Clone, Debug, PartialEq)]
pub enum Words {
    Own(&'static Text, Vec<Arg>),
    /// A key of the launcher's own texts.
    Key(&'static str, Vec<Arg>),
    /// A name, the same in every language.
    Plain(String),
    /// Several, with this between them.
    Row(Vec<Words>, &'static str),
}

impl Words {
    fn one(text: &'static Text) -> Words {
        Words::Own(text, Vec::new())
    }

    fn key(key: &'static str) -> Words {
        Words::Key(key, Vec::new())
    }

    fn number(text: &'static Text, n: f64) -> Words {
        Words::Own(text, vec![Arg::Number(n)])
    }

    pub fn text(&self, lang: Lang) -> String {
        let fill = |template: &str, args: &[Arg]| {
            let args: Vec<String> = args.iter().map(|a| match a {
                Arg::Said(s) => s.clone(),
                Arg::Number(n) => system::n0(*n, lang),
            }).collect();
            fmt(template, &args.iter().map(String::as_str).collect::<Vec<_>>())
        };
        match self {
            Words::Own(own, args) => fill(own.get(lang), args),
            Words::Key(key, args) => fill(text(lang, key), args),
            Words::Plain(s) => s.clone(),
            Words::Row(all, between) => all.iter().map(|w| w.text(lang)).collect::<Vec<_>>().join(between),
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The parts.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PartKind {
    Card,
    Processor,
    Memory,
}

impl PartKind {
    pub fn name(self) -> &'static Text {
        match self {
            PartKind::Card => &texts::CARD,
            PartKind::Processor => &texts::PROCESSOR,
            PartKind::Memory => &texts::MEMORY,
        }
    }

    fn missing(self) -> &'static Text {
        match self {
            PartKind::Card => &texts::CARD_MISSING,
            PartKind::Processor => &texts::PROCESSOR_MISSING,
            PartKind::Memory => &texts::MEMORY_MISSING,
        }
    }
}

/// What a line's button does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// "Open setting": a page or a program of Windows', for `paths::open`. The player changes it there, never we.
    Setting(&'static str),
    /// The maker's page of drivers, for `paths::open`.
    DriverPage(Maker),
    /// "Copy name": this onto the clipboard, and no more.
    Copy(String),
}

impl Action {
    pub fn label(&self) -> Words {
        match self {
            Action::Setting(_) => Words::one(&texts::OPEN_SETTING),
            Action::DriverPage(maker) => Words::Key("b_card_page", vec![Arg::Said(maker.name().to_owned())]),
            Action::Copy(_) => Words::one(&texts::COPY_NAME),
        }
    }
}

/// One of the three parts that are rated.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub kind: PartKind,
    /// `None`: unidentified, or `refused`.
    pub rating: Option<Rating>,
    /// The game does not start on it: that is the light's to say, and no rating.
    pub refused: bool,
    pub value: Words,
    /// What it says when it is opened, a paragraph each: only where there is something to do, never of a rating.
    pub text: Vec<Words>,
    pub action: Option<Action>,
}

/// A card's or a processor's name without what every one of its maker's has.
pub fn short_name(name: &str) -> String {
    let mut n = name.replace("(R)", "").replace("(TM)", "").replace("(tm)", "");
    for tail in [" w/ ", " with ", " @ "] {
        n = n.split(tail).next().unwrap_or_default().to_owned();
    }
    let words: Vec<&str> = n.split_whitespace().collect();
    let generation = |w: &[&str], i: usize| w.get(i + 1) == Some(&"Gen") || (i > 0 && w[i] == "Gen");
    let kept: Vec<&str> = (0..words.len())
        .filter(|&i| !["AMD", "Radeon", "NVIDIA", "GeForce", "Intel", "CPU", "Processor"].contains(&words[i]) && !words[i].ends_with("-Core") && !generation(&words, i))
        .map(|i| words[i])
        .collect();
    // (A name of nothing else stays as it is.)
    if kept.iter().any(|w| w.contains(|c: char| c.is_ascii_digit())) { kept.join(" ") } else { name.trim().to_owned() }
}

/// A part with a name in Windows: by its rating, or with the name to be copied where it has none.
fn named_part(kind: PartKind, name: Option<&str>, rating: Option<Rating>) -> Part {
    let name = name.map(str::trim).filter(|n| !n.is_empty() && *n != "?");
    let unrated = name.filter(|_| rating.is_none());
    Part {
        kind,
        rating,
        refused: false,
        value: name.filter(|_| rating.is_some()).map_or(Words::one(&texts::UNIDENTIFIED), |n| Words::Plain(short_name(n))),
        text: unrated.map_or(Vec::new(), |n| vec![Words::Own(&texts::WINDOWS_NAME, vec![Arg::Said(n.to_owned())]), Words::one(&texts::NOT_RATED)]),
        action: unrated.map(|n| Action::Copy(n.to_owned())),
    }
}

/// What a refused card lacks, and what is known of its series' drivers. It is the one thing the layer refuses a card for
/// (`larp-gpu`, `host::enhanced_barriers`); of the drivers it is what the README says.
pub fn card_lacks(name: &str) -> impl Iterator<Item = &'static texts::Text> {
    let name = name.to_uppercase();
    let of = |series: &[&str]| series.iter().any(|s| name.match_indices(s).any(|(at, _)| !name[at + s.len()..].starts_with(|c: char| c.is_ascii_digit())));
    let drivers = if of(&["VEGA", "RADEON VII"]) {
        Some(&texts::SOME_DRIVERS)
    } else if of(&["RX 460", "RX 470", "RX 480", "RX 550", "RX 560", "RX 570", "RX 580", "RX 590"]) {
        Some(&texts::NO_SUCH_DRIVER)
    } else {
        None
    };
    std::iter::once(&texts::CARD_NEEDS).chain(drivers)
}

fn card_part(hw: &Hardware, rating: Option<Rating>) -> Part {
    let mut part = named_part(PartKind::Card, Some(&hw.gpu), rating);
    if hw.cannot_run().is_some() {
        let name = hw.too_old.as_deref().unwrap_or(&hw.gpu);
        let text = std::iter::once(&texts::CARD_NEVER_RAN).chain(card_lacks(name)).map(Words::one).collect();
        return Part { refused: true, value: Words::Plain(short_name(name)), text, action: None, ..part };
    }
    if rating.is_some() && hw.vram_gb.is_finite() && hw.vram_gb > 0.0 {
        part.value = Words::Row(vec![part.value, Words::number(&texts::GB, hw.vram_gb)], "  \u{b7}  ");
    }
    part
}

fn memory_part(hw: &Hardware, rating: Option<Rating>) -> Part {
    let gb = Some(hw.ram_gb).filter(|gb| gb.is_finite() && *gb > 0.0).map(sold_gb);
    let value = gb.map_or(Words::one(&texts::UNIDENTIFIED), |gb| Words::number(&texts::GB, gb));
    Part { kind: PartKind::Memory, rating, refused: false, value, text: Vec::new(), action: None }
}

// ---------------------------------------------------------------------------------------------------------------------
// Best fit: [`profiles::best_fit`]'s, the one rule there is.

/// Where the best fit comes from, for the check and for the presets' list.
pub fn fit_says(by: By) -> Words {
    Words::one(if by == By::UnknownCard { &texts::FROM_THE_MIDDLE } else { &texts::WHY_FIT })
}

// ---------------------------------------------------------------------------------------------------------------------
// The setup.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LineKind {
    PageFile,
    /// What other programs take of the memory now, and how long Windows has run.
    InUse,
    Uptime,
    Driver,
    DriveType,
    FreeSpace,
    Rebar,
    Integrity,
    /// The memory's speed against what it is rated for, and its sticks.
    RamSpeed,
    RamSticks,
    Power,
    /// The slot the card is in: its lanes.
    Lanes,
    /// Leaving LumeGX's folder out of Windows Defender's scanning.
    Defender,
}

impl LineKind {
    /// Why it is looked at: at the line's "?", however it stands.
    pub fn why(self) -> &'static Text {
        match self {
            LineKind::Rebar => &texts::WHY_REBAR,
            LineKind::PageFile => &texts::WHY_PAGEFILE,
            LineKind::FreeSpace => &texts::WHY_SPACE,
            LineKind::InUse => &texts::WHY_IN_USE,
            LineKind::Uptime => &texts::WHY_UPTIME,
            LineKind::Driver => &texts::WHY_DRIVER,
            LineKind::DriveType => &texts::WHY_DRIVE,
            LineKind::RamSpeed => &texts::WHY_SPEED,
            LineKind::RamSticks => &texts::WHY_STICKS,
            LineKind::Power => &texts::WHY_POWER,
            LineKind::Lanes => &texts::WHY_SLOT,
            LineKind::Integrity => &texts::WHY_INTEGRITY,
            LineKind::Defender => &texts::DEFENDER_SAYS,
        }
    }
}

/// How a line of the setup stands, those to look at first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    Fix,
    Better,
    /// In order as far as it can be told without the game's folder: yellow, and not counted.
    Waiting,
    Ok,
    /// Read, and not judged (NVIDIA's and Intel's drivers): no mark, not counted.
    Told,
    Unidentified,
    /// Gray, never counted, nothing to do with PLAY.
    Optional,
}

impl State {
    fn counts(self) -> bool {
        matches!(self, State::Fix | State::Better | State::Ok)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub kind: LineKind,
    pub name: Words,
    pub value: Words,
    pub state: State,
    /// What it says when it is opened, a paragraph each; none: nothing to open but its button.
    pub text: Vec<Words>,
    pub action: Option<Action>,
    /// It is judged by LumeGX's place alone: the game's is not known yet.
    pub waits: bool,
}

impl Line {
    fn new(kind: LineKind, name: &'static Text, value: Words, state: State) -> Line {
        Line { kind, name: Words::one(name), value, state, text: Vec::new(), action: None, waits: false }
    }

    fn unidentified(kind: LineKind, name: &'static Text) -> Line {
        Line::new(kind, name, Words::one(&texts::UNIDENTIFIED), State::Unidentified)
    }

    /// What its "?" says: why it is looked at, after what it waits for.
    pub fn why(&self, lang: Lang) -> String {
        let why = self.kind.why().get(lang);
        if self.waits { format!("\u{2}{}\n\n{why}", texts::WAITING.get(lang)) } else { why.to_owned() }
    }

    /// Whether there is anything to open.
    #[cfg(test)]
    pub fn opens(&self) -> bool {
        !self.text.is_empty() || self.action.is_some()
    }
}

/// Windows' pages. The first is its Performance Options, whose Advanced tab leads to the page file's own; it asks for no
/// rights before something is changed. The next is an address its security app answers to.
const PERFORMANCE_OPTIONS: &str = "SystemPropertiesPerformance.exe";
const CORE_ISOLATION: &str = "windowsdefender://coreisolation/";
const STORAGE: &str = "ms-settings:storagesense";
/// Its power plans (the control panel's page, on every Windows).
const POWER_OPTIONS: &str = "powercfg.cpl";

fn page_file_line(file: Option<&PageFile>) -> Line {
    let kind = LineKind::PageFile;
    let Some(f) = file else { return Line::unidentified(kind, &texts::PAGEFILE) };
    let value = match f.file_gb {
        _ if !f.managed.is_empty() => Words::one(&texts::WINDOWS_MANAGES),
        gb if gb <= 0.0 => Words::one(&texts::NO_PAGEFILE),
        gb if gb < 1.0 => Words::number(&texts::MB_FIXED, gb * 1024.0),
        gb => Words::number(&texts::GB_FIXED, gb),
    };
    let state = match f {
        _ if f.is_enough() => State::Ok,
        _ if f.reach_gb < limits::RUN_GB => State::Fix,
        _ => State::Better,
    };
    let mut line = Line::new(kind, &texts::PAGEFILE, value, state);
    if state != State::Ok {
        line.text = vec![
            Words::number(&texts::MEMORY_SHORT, f.reach_gb),
            match f {
                _ if f.managed.is_empty() => Words::one(&texts::TICK_MANAGED),
                _ if f.by_disk => Words::Own(&texts::FREE_FOR_PAGEFILE, vec![Arg::Number(f.lacks_gb()), Arg::Said(f.managed.join(", "))]),
                _ => Words::number(&texts::SET_PAGEFILE, f.wanted_gb() * 1024.0),
            },
        ];
        line.action = Some(Action::Setting(if !f.managed.is_empty() && f.by_disk { STORAGE } else { PERFORMANCE_OPTIONS }));
    }
    line
}

/// What is taken of the memory now, judged by what is left for the game on a PC of its size, as the ratings' file has it.
fn in_use_line(now: &InUse) -> Line {
    let (used, free) = (now.used_gb(), now.free_gb);
    let state = match crate::ratings::want_free(now.ram_gb) {
        Some(wanted) if free < wanted => State::Better,
        Some(_) => State::Ok,
        None => State::Told,
    };
    let value = Words::Row(vec![Words::number(&texts::GB, used.round()), Words::number(&texts::GB_FREE, free.floor())], " \u{b7} ");
    let mut text = Vec::new();
    if state == State::Better {
        text.push(Words::one(&texts::MEMORY_TIGHT));
        text.extend(crate::ratings::restart_after_hours().filter(|most| now.up_h > *most).map(|_| Words::one(&texts::MEMORY_RESTART)));
    }
    Line { text, ..Line::new(LineKind::InUse, &texts::MEMORY_IN_USE, value, state) }
}

/// How long Windows has run: told, not judged by itself. It only counts where the memory runs short ([`in_use_line`]).
fn uptime_line(now: &InUse) -> Line {
    let hours = now.up_h.max(0.).floor();
    let value = if hours < 24. { Words::number(&texts::UP_HOURS, hours) } else { Words::Own(&texts::UP_DAYS, vec![Arg::Number((hours / 24.).floor()), Arg::Number(hours % 24.)]) };
    Line::new(LineKind::Uptime, &texts::SINCE_RESTART, value, State::Told)
}

fn driver_line(hw: &Hardware) -> Line {
    use crate::drivers::{Level, reaches};
    let kind = LineKind::Driver;
    let Some(found) = hw.driver.as_ref().filter(|f| !f.driver.version.trim().is_empty()) else { return Line::unidentified(kind, &texts::GRAPHICS_DRIVER) };
    let d = &found.driver;
    let recommended = reaches(d, limits::AMD_DRIVER, limits::AMD_DRIVER_DAY);
    // (An old one alone slows nobody down: it needs fixing where the layer refuses it.)
    let state = match (found.level, recommended) {
        _ if found.refused => State::Fix,
        (Level::TooOld | Level::Old, _) | (_, Some(false)) => State::Better,
        (Level::Recent, _) => State::Ok,
        (Level::Unknown, _) => State::Told,
    };
    let version = if system::is_rdnative(&d.version) { "RDNative" } else { d.version.trim() };
    let mut line = Line::new(kind, &texts::DRIVER, Words::Plain(version.to_owned()), state);
    line.name = Words::Own(&texts::DRIVER, vec![Arg::Said(d.maker.name().to_owned())]);
    if matches!(state, State::Fix | State::Better) {
        // (Told only in the numbers the player finds on the maker's page.)
        if d.maker == Maker::Amd {
            line.text.push(Words::Own(&texts::DRIVER_WANTED, vec![Arg::Said(limits::AMD_DRIVER.map(|n| n.to_string()).join("."))]));
        }
        line.action = Some(Action::DriverPage(d.maker));
    }
    line
}

/// The game's drive and LumeGX's, whose shader cache is on it, as one: the slower counts, and each is named where they
/// are of two kinds.
fn drive_line(game: Option<Drive>, lumegx: Option<Drive>, has_folder: bool) -> Line {
    let kind = LineKind::DriveType;
    let name = |d: Drive| match d {
        Drive::Nvme => "NVMe",
        Drive::Ssd => "SSD",
        Drive::Hdd => "HDD",
    };
    let Some(game) = game else {
        return if has_folder {
            Line { text: vec![Words::one(&texts::DRIVE_UNKNOWN)], ..Line::unidentified(kind, &texts::DRIVE_TYPE) }
        } else {
            // LumeGX's own is told meanwhile.
            let alone = lumegx.map(|d| (Words::Plain(name(d).to_owned()), limits::drive(d).min(State::Waiting)));
            let (value, state) = alone.unwrap_or((Words::one(&texts::NO_FOLDER_YET), State::Unidentified));
            let text = (state == State::Better).then(|| Words::one(&texts::HDD_LUMEGX)).into_iter().collect();
            Line { text, waits: true, ..Line::new(kind, &texts::DRIVE_TYPE, value, state) }
        };
    };
    // (One Windows says nothing of is left out.)
    let lumegx = lumegx.unwrap_or(game);
    let value = if game == lumegx { Words::Plain(name(game).to_owned()) } else { Words::Own(&texts::TWO_DRIVES, [game, lumegx].map(|d| Arg::Said(name(d).to_owned())).into()) };
    let text = match (limits::drive(game), limits::drive(lumegx)) {
        (State::Ok, State::Ok) => Vec::new(),
        (State::Ok, _) => vec![Words::one(&texts::HDD_LUMEGX)],
        _ => vec![Words::one(&texts::HDD_SAYS)],
    };
    // (The states go from the worst to the best.)
    Line { text, ..Line::new(kind, &texts::DRIVE_TYPE, value, limits::drive(game).min(limits::drive(lumegx))) }
}

/// (The game's own folder does not grow: with or without one, this is the same.)
fn space_line(free: Option<&Room>) -> Line {
    let kind = LineKind::FreeSpace;
    let Some(room) = free else { return Line::unidentified(kind, &texts::FREE_SPACE) };
    let state = room.state();
    let gb = Arg::Number(room.gb.floor());
    let value = match &room.on {
        Some(drive) => Words::Own(&texts::GB_FREE_ON, vec![gb, Arg::Said(drive.clone())]),
        None => Words::Own(&texts::GB_FREE, vec![gb]),
    };
    let mut line = Line::new(kind, &texts::FREE_SPACE, value, state);
    if matches!(state, State::Fix | State::Better) {
        line.text = vec![if room.cache_alone { Words::one(&texts::SPACE_CACHE) } else { Words::number(&texts::SPACE_GROWS, room.want.ceil()) }];
        line.action = Some(Action::Setting(STORAGE));
    }
    line
}

/// Whether ReBAR is in use (`system::rebar`), and what to do about it where it can be had. None under Wine.
/// A card that may never have it, and one the player switched it off for, are told and not judged.
fn rebar_line(rebar: Option<&Rebar>, uefi: Option<bool>) -> Option<Line> {
    let rebar = rebar?;
    let (value, state) = match rebar {
        Rebar::On => (&texts::ON, State::Ok),
        Rebar::Unchecked => (&texts::NOT_CHECKED, State::Unidentified),
        Rebar::Off | Rebar::OldCard => (&texts::OFF, State::Told),
        Rebar::DeveloperMode | Rebar::Bios | Rebar::Rx5000 | Rebar::OtherDll(_) => (&texts::OFF, State::Better),
    };
    let text = rebar.says().map(|(key, dll)| Words::Key(key, dll.map(|d| Arg::Said(d.to_owned())).into_iter().collect()));
    // Where the player can have it: what it could be worth, before how to get it. No number: one card's is not every card's.
    let worth = (state == State::Better).then(|| Words::one(&texts::REBAR_FASTER));
    // Only on a PC that is known to start the older way: there the BIOS has no ReBAR to turn on, and the way
    // out of it can keep Windows from starting, which is said before the player goes looking for the switch.
    let legacy = (state == State::Better && uefi == Some(false) && !matches!(rebar, Rebar::OtherDll(_))).then(|| Words::one(&texts::LEGACY_BOOT));
    let worth = worth.into_iter().chain(legacy);
    Some(Line {
        kind: LineKind::Rebar,
        name: Words::Plain("ReBAR".to_owned()),
        value: Words::one(value),
        state,
        text: worth.chain(text).collect(),
        action: (*rebar == Rebar::DeveloperMode).then_some(Action::Setting(system::DEVELOPER_MODE)),
        waits: false,
    })
}

/// The memory's speed, where it is known: more than [`limits::RAM_UNDER_MTS`] under what the sticks are rated for
/// could be better. On a Xeon it is only told: many of them cannot run their memory faster.
fn ram_speed_line(facts: &Facts, processor: Option<&str>) -> Option<Line> {
    let mts = facts.ram_mts?;
    let slow = facts.ram_rated.filter(|rated| mts + limits::RAM_UNDER_MTS < *rated);
    let Some(rated) = slow else { return Some(Line::new(LineKind::RamSpeed, &texts::MEMORY_SPEED, Words::Plain(format!("{mts} MT/s")), State::Ok)) };
    let value = Words::Own(&texts::RAM_OF, vec![Arg::Said(mts.to_string()), Arg::Said(rated.to_string())]);
    if processor.is_some_and(|name| name.to_ascii_uppercase().contains("XEON")) {
        return Some(Line::new(LineKind::RamSpeed, &texts::MEMORY_SPEED, value, State::Told));
    }
    Some(Line { text: vec![Words::one(&texts::RAM_SLOW)], ..Line::new(LineKind::RamSpeed, &texts::MEMORY_SPEED, value, State::Better) })
}

/// How many sticks the memory is: one alone could be better. In a laptop it is only told, where a second may have no place.
fn ram_sticks_line(facts: &Facts) -> Option<Line> {
    let sticks = facts.ram_sticks?;
    let line = |state| Line::new(LineKind::RamSticks, &texts::MEMORY_STICKS, Words::Plain(sticks.to_string()), state);
    Some(match sticks {
        1 if facts.laptop == Some(true) => line(State::Told),
        1 => Line { text: vec![Words::one(&texts::SECOND_STICK)], ..line(State::Better) },
        _ => line(State::Ok),
    })
}

/// Whether the PC saves power: by its plan, by running on its battery, or by a processor held under its full speed.
fn power_line(facts: &Facts) -> Option<Line> {
    if facts.power.is_none() && facts.battery.is_none() {
        return None;
    }
    let limited = facts.cpu_max_pct.filter(|pct| *pct < 100);
    let value = match (facts.power, facts.battery, limited) {
        (Some("saver"), ..) => Words::one(&texts::POWER_SAVER),
        (_, Some(true), _) => Words::one(&texts::ON_BATTERY),
        (_, _, Some(pct)) => Words::number(&texts::CPU_LIMITED, f64::from(pct)),
        // In order: the plan by the name Windows gives it, which says more than that it is not the saving one.
        _ => return Some(Line::new(LineKind::Power, &texts::POWER, facts.power_name.clone().map_or(Words::one(&texts::POWER_FINE), Words::Plain), State::Ok)),
    };
    Some(Line { text: vec![Words::one(&texts::POWER_SAYS)], action: Some(Action::Setting(POWER_OPTIONS)), ..Line::new(LineKind::Power, &texts::POWER, value, State::Better) })
}

/// The lanes of the slot the card is in: fewer than the card can use, and under [`limits::LANES_ENOUGH`], could be
/// better. The width alone is judged, never the link's speed, which drops while the card idles. In a laptop it is only told.
fn lanes_line(facts: &Facts) -> Option<Line> {
    let (lanes, most) = facts.lanes.zip(facts.lanes_max)?;
    if lanes >= most || lanes >= limits::LANES_ENOUGH {
        return Some(Line::new(LineKind::Lanes, &texts::CARD_SLOT, Words::Plain(format!("PCIe x{lanes}")), State::Ok));
    }
    let line = |state| Line::new(LineKind::Lanes, &texts::CARD_SLOT, Words::Plain(format!("PCIe x{lanes} / x{most}")), state);
    Some(if facts.laptop == Some(true) { line(State::Told) } else { Line { text: vec![Words::one(&texts::SLOT_SAYS)], ..line(State::Better) } })
}

/// Off is in order, with no way offered to turn it on: it costs frames, most on older processors. On, it is
/// the player's choice, with the way to Windows' switch. (What it is for is at its "?".)
fn integrity_line(on: Option<bool>) -> Line {
    let Some(on) = on else { return Line::unidentified(LineKind::Integrity, &texts::INTEGRITY) };
    if !on {
        return Line::new(LineKind::Integrity, &texts::INTEGRITY, Words::one(&texts::OFF), State::Ok);
    }
    Line {
        text: vec![Words::one(&texts::INTEGRITY_ON), Words::one(&texts::INTEGRITY_SWITCH)],
        action: Some(Action::Setting(CORE_ISOLATION)),
        ..Line::new(LineKind::Integrity, &texts::INTEGRITY, Words::one(&texts::ON), State::Optional)
    }
}

/// Always there on Windows, and always the player's choice: LumeGX's folder can be left out of Windows Defender's
/// scanning, which goes through every small shader file written. Whether it is left out already cannot be read
/// without an administrator, so it is not said. No button: it is told, not urged. `folder` is LumeGX's own; empty (Wine): no line.
fn defender_line(folder: &str) -> Option<Line> {
    (!folder.is_empty()).then(|| Line {
        text: vec![Words::one(&texts::DEFENDER_SAYS), Words::Own(&texts::DEFENDER_HOW, vec![Arg::Said(folder.to_owned())])],
        ..Line::new(LineKind::Defender, &texts::DEFENDER, Words::Plain(String::new()), State::Optional)
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// The check.

/// The free space that counts: of the drives where something grows (LumeGX's shader cache, the driver's, the page file), the
/// one with the least of what it should have.
#[derive(Clone, Debug, PartialEq)]
pub struct Room {
    pub gb: f64,
    /// The drive by its name ("C:"), where they are not all on the same one.
    pub on: Option<String>,
    /// What should be free there.
    pub want: f64,
    /// Nothing but LumeGX's shader cache is on it.
    pub cache_alone: bool,
}

impl Room {
    fn state(&self) -> State {
        match self.gb {
            gb if gb < limits::FREE_FIX_GB.min(self.want) => State::Fix,
            gb if gb < self.want => State::Better,
            _ => State::Ok,
        }
    }

    /// `places`: each one's drive (its top folder), the free space there and what is wanted, in GB; LumeGX's cache first.
    fn of(places: &[(String, f64, f64)]) -> Option<Room> {
        let mut drives: Vec<(&str, Room)> = Vec::new();
        for (i, (top, gb, want)) in places.iter().enumerate() {
            match drives.iter_mut().find(|(d, _)| d.eq_ignore_ascii_case(top)) {
                Some((_, room)) => (room.want, room.cache_alone) = (room.want + want, false),
                None => drives.push((top.as_str(), Room { gb: *gb, on: Some(top.trim_end_matches('\\').to_owned()), want: *want, cache_alone: i == 0 })),
            }
        }
        let one = drives.len() == 1;
        // (The states go from the worst to the best.)
        let least = drives.into_iter().map(|(_, r)| r).min_by(|a, b| a.state().cmp(&b.state()).then((a.gb - a.want).total_cmp(&(b.gb - b.want))))?;
        Some(Room { on: least.on.filter(|_| !one), ..least })
    }

    fn read(cache: &Path, page_file: Option<&PageFile>) -> Option<Room> {
        let at = |dir: &str, want: f64| system::top_of(dir).and_then(|top| system::room(&top).map(|(free, _)| (top, free, want)));
        let mut places = vec![at(&cache.display().to_string(), limits::CACHE_GB)?];
        if !system::on_wine() {
            places.extend(std::env::var("LOCALAPPDATA").ok().and_then(|dir| at(&dir, limits::DRIVER_CACHE_GB)));
            let drive = page_file.and_then(|f| f.managed.first().cloned()).or_else(|| std::env::var("SystemDrive").ok());
            places.extend(drive.and_then(|d| {
                // What it takes now is not free any more, nor wanted again.
                let has = std::fs::metadata(format!("{d}\\pagefile.sys")).map_or(0., |m| m.len() as f64 / f64::from(1u32 << 30));
                at(&format!("{d}\\"), (limits::PAGE_FILE_GB - has).max(0.))
            }));
        }
        Room::of(&places)
    }
}

/// What was read of the PC. Whatever could not be is `None`.
#[derive(Clone, Debug)]
pub struct Readings {
    pub hw: Hardware,
    pub page_file: Option<PageFile>,
    /// None while the game runs.
    pub in_use: Option<InUse>,
    /// The game folder these are of; empty: none chosen yet.
    pub game_dir: String,
    pub drive: Option<Drive>,
    /// The one LumeGX is on, with its shader cache; where only the launcher is there yet, the launcher's.
    pub lumegx_drive: Option<Drive>,
    pub free: Option<Room>,
    pub integrity: Option<bool>,
    /// LumeGX's own folder, where its shader files are written too; empty under Wine, and where only the launcher is:
    /// that may be a folder of downloads, which nobody should leave out of the scanning.
    pub lumegx_dir: String,
    /// The memory's sticks and speed, the power plan, the card's slot ([`crate::pcfacts`]).
    pub facts: Facts,
    /// None under Wine.
    pub rebar: Option<Rebar>,
    /// Files of two releases are in the launcher's folder ([`crate::recovery::two_releases`]).
    pub mixed: bool,
    /// [`crate::paths::graphics_textures_bad`].
    pub textures_bad: bool,
    /// The game's archives that are missing or cut short, as [`crate::gamefiles::mark`] names them; empty: none.
    pub files_bad: String,
}

impl Readings {
    /// Reads them all: seconds at times (`larp.exe adapter`, a drive asleep), so never on the window's thread. `hw` is
    /// read too where it is not given; `extra` is the player's variables.
    pub fn read(root: &Root, game_dir: &str, extra: &str, hw: Option<Hardware>) -> Readings {
        let layer: Option<&Layer> = root.layer.as_ref();
        let dir = game_dir.trim();
        let has_folder = !dir.is_empty();
        let has_game = crate::paths::game_exe(dir) == GameExe::Ok;
        let home = layer.map_or(root.dir.as_path(), |l| l.home.as_path());
        let bad = if has_game { crate::gamefiles::bad(dir) } else { Vec::new() };
        let hw = hw.unwrap_or_else(|| system::hardware(layer));
        let page_file = system::page_file();
        // (The shader cache's folder: `LARP_CACHE_DIR`, `play::environment`.)
        let free = Room::read(&home.join("cache"), page_file.as_ref());
        Readings {
            facts: crate::pcfacts::read(&hw.gpu),
            lumegx_dir: if system::on_wine() || layer.is_none() { String::new() } else { root.dir.to_string_lossy().into_owned() },
            rebar: system::rebar(layer.and_then(crate::services::log_head).as_deref(), extra, &hw.gpu),
            hw,
            page_file,
            in_use: system::in_use(),
            game_dir: dir.to_owned(),
            drive: if has_folder { system::drive_of(dir) } else { None },
            lumegx_drive: system::drive_of(&home.to_string_lossy()),
            free,
            integrity: system::memory_integrity(),
            mixed: std::env::current_exe().is_ok_and(|me| crate::recovery::two_releases(root, &me).is_some()),
            textures_bad: has_game && crate::paths::graphics_textures_bad(dir),
            files_bad: if bad.is_empty() { String::new() } else { crate::gamefiles::mark(&bad) },
        }
    }
}

/// The PC judged: all that the pop-up shows.
#[derive(Clone, Debug)]
pub struct Check {
    pub read: Readings,
    /// The card, the processor, the memory.
    pub parts: [Part; 3],
    /// The whole PC: the lowest of the parts that are rated; `None` with none, or with a card the game does not
    /// start on.
    pub rating: Option<Rating>,
    /// None only with such a card.
    pub fit: Option<Fit>,
    /// Those to look at first, what is not known last.
    pub setup: Vec<Line>,
    /// Memory integrity: never counted.
    pub optional: Vec<Line>,
}

impl Check {
    pub fn of(read: Readings) -> Check {
        let hw = &read.hw;
        let pc = Pc::of(hw);
        let [card, processor, memory] = pc.ratings();
        let parts = [card_part(hw, card), named_part(PartKind::Processor, hw.cpu_name.as_deref(), processor), memory_part(hw, memory)];
        let has_folder = !read.game_dir.is_empty();
        let mut setup = vec![
            page_file_line(read.page_file.as_ref()),
            // (With the pagefile, which grows into it.)
            space_line(read.free.as_ref()),
        ];
        setup.extend(read.in_use.as_ref().map(in_use_line));
        setup.extend([driver_line(hw), drive_line(read.drive, read.lumegx_drive, has_folder)]);
        // ReBAR before the others of its state: off where it can be had, it is the most a player may be able to change.
        setup.splice(0..0, rebar_line(read.rebar.as_ref(), read.facts.uefi));
        setup.extend(ram_speed_line(&read.facts, hw.cpu_name.as_deref()));
        setup.extend(ram_sticks_line(&read.facts));
        setup.extend(power_line(&read.facts));
        setup.extend(lanes_line(&read.facts));
        setup.extend(read.in_use.as_ref().map(uptime_line));
        // The pagefile and the free space it grows into stay together, where the one of them that is worse belongs.
        let pair = |l: &Line| matches!(l.kind, LineKind::PageFile | LineKind::FreeSpace);
        let worse = setup.iter().filter(|l| pair(l)).map(|l| l.state).min();
        setup.sort_by_key(|l| worse.filter(|_| pair(l)).unwrap_or(l.state));
        Check {
            rating: parts.iter().filter_map(|p| p.rating).min().filter(|_| !pc.refused),
            fit: profiles::best_fit(&pc),
            // (The one of Defender right under memory integrity, whatever either says.)
            optional: std::iter::once(integrity_line(read.integrity)).chain(defender_line(&read.lumegx_dir)).collect(),
            parts,
            setup,
            read,
        }
    }

    /// The game does not start on this card.
    pub fn refused(&self) -> bool {
        self.parts.iter().any(|p| p.refused)
    }

    /// Beside the whole PC's word: which parts are not in it ("card unidentified"). None where all are, or none is.
    pub fn missing(&self) -> Option<Words> {
        self.rating?;
        let name = |p: &Part| match p.kind {
            // (How much there is of it is known.)
            PartKind::Memory if self.read.hw.ram_gb > 0.0 => &texts::MEMORY_NOT_RATED,
            kind => kind.missing(),
        };
        let missing: Vec<Words> = self.parts.iter().filter(|p| p.rating.is_none()).map(|p| Words::one(name(p))).collect();
        (!missing.is_empty()).then_some(Words::Row(missing, ", "))
    }

    /// The best fit's line: the profile's name, or why there is none.
    pub fn fit_words(&self) -> Words {
        self.fit.map_or(Words::one(&texts::CARD_CANNOT_START), |fit| Words::key(profiles::profile(fit.profile).name))
    }

    /// How many of the setup's lines are in order, of those that were judged.
    pub fn done(&self) -> (usize, usize) {
        let counted = self.setup.iter().filter(|l| l.state.counts());
        (counted.clone().filter(|l| l.state == State::Ok).count(), counted.count())
    }

    /// "2 of 4 done"; none where nothing could be judged.
    pub fn done_words(&self) -> Option<Words> {
        let (done, of) = self.done();
        (of > 0).then(|| Words::Own(&texts::DONE, vec![Arg::Number(done as f64), Arg::Number(of as f64)]))
    }

    /// Whether the game's own files in `game_dir` are missing or cut short, but for those the player starts without all
    /// the same (`files_seen`): that holds until the game has `stopped` itself for want of one, as PLAY then asks again
    /// ([`crate::gamefiles::asks`]). Nothing is said of another folder than the one that was read.
    pub fn lacks_files(&self, game_dir: &str, files_seen: &str, stopped: bool) -> bool {
        let r = &self.read;
        r.game_dir == game_dir && (r.textures_bad || (!r.files_bad.is_empty() && (stopped || r.files_bad != files_seen)))
    }
    /// Whether a line needs fixing: the red mark at "Your PC" in the side panel.
    pub fn needs_fixing(&self) -> bool {
        self.setup.iter().any(|l| l.state == State::Fix)
    }

    fn state(&self, kind: LineKind) -> Option<State> {
        self.setup.iter().find(|l| l.kind == kind).map(|l| l.state)
    }

    /// What an upload's summary says of this check ([`crate::summary`]), by the names the intake knows: whether
    /// ReBAR is in use and, if not, why; a file of another program loaded beside LumeGX (its name alone); memory
    /// integrity; and, as `advice`, the lines of the setup that are not in order. With that, a PC is seen before
    /// and after its player followed one, and whether it helped.
    pub fn said(&self) -> serde_json::Map<String, serde_json::Value> {
        use crate::system::Rebar;
        let mut o = serde_json::Map::new();
        let why = match self.read.rebar.as_ref() {
            Some(Rebar::On) | Some(Rebar::Unchecked) | None => None,
            Some(Rebar::DeveloperMode) => Some("developer_mode"),
            Some(Rebar::Bios) => Some("bios"),
            Some(Rebar::Rx5000) => Some("rx5000"),
            Some(Rebar::OldCard) => Some("old_card"),
            Some(Rebar::OtherDll(_)) => Some("other_dll"),
            Some(Rebar::Off) => Some("off"),
        };
        if self.read.rebar == Some(Rebar::On) || why.is_some() {
            o.insert("rebar".into(), why.is_none().into());
        }
        o.extend(why.map(|why| ("rebar_why".to_owned(), why.into())));
        if let Some(Rebar::OtherDll(file)) = &self.read.rebar {
            let name = file.rsplit(['\\', '/']).next().unwrap_or_default();
            o.insert("beside".into(), vec![name].into());
        }
        o.extend(self.read.integrity.map(|on| ("integrity".to_owned(), on.into())));
        let word = |kind: LineKind| match kind {
            LineKind::Rebar => Some("rebar"),
            LineKind::PageFile => Some("pagefile"),
            LineKind::Driver => Some("driver"),
            LineKind::DriveType => Some("drive"),
            LineKind::FreeSpace => Some("space"),
            LineKind::RamSpeed => Some("ram_speed"),
            LineKind::RamSticks => Some("ram_sticks"),
            LineKind::Power => Some("power"),
            LineKind::Lanes => Some("lanes"),
            // (As it is after the session: what it was before is in the log's head.)
            LineKind::InUse | LineKind::Uptime => None,
            LineKind::Integrity | LineKind::Defender => None,
        };
        let advice: Vec<&str> = self.setup.iter().filter(|l| matches!(l.state, State::Fix | State::Better)).filter_map(|l| word(l.kind)).collect();
        o.insert("advice".into(), advice.into());
        o
    }
}

/// The check as the window holds it: started, taken up when it is there, started again by "Check again".
#[derive(Default)]
pub struct Checker {
    last: Option<Check>,
    coming: Option<Receiver<Check>>,
}

impl Checker {
    /// Reads the PC anew on a thread of its own and calls `wake` when it is done (a repaint). The check before stays till
    /// then. `hw` spares reading the card where the window has just done so; "Check again" gives none, and takes
    /// `check().read.hw` for its own afterwards: the driver may be another. One under way is dropped for this one.
    pub fn start(&mut self, root: &Root, game_dir: &str, extra: &str, hw: Option<Hardware>, wake: impl FnOnce() + Send + 'static) {
        let (tx, rx) = channel();
        let (root, dir, extra) = (root.clone(), game_dir.to_owned(), extra.to_owned());
        std::thread::spawn(move || {
            let _ = tx.send(Check::of(Readings::read(&root, &dir, &extra, hw)));
            wake();
        });
        self.coming = Some(rx);
    }

    /// The memory in use and the time since the last restart as they are now: what changes by itself is read again when
    /// the check is opened. (It takes no time.)
    pub fn look_again(&mut self, now: Option<InUse>) {
        if let Some(check) = self.last.take() {
            self.last = Some(Check::of(Readings { in_use: now, ..check.read }));
        }
    }

    /// Once a frame; true in the one where a new check is there.
    pub fn poll(&mut self) -> bool {
        match self.coming.as_ref().map(Receiver::try_recv) {
            Some(Ok(check)) => {
                (self.last, self.coming) = (Some(check), None);
                true
            }
            Some(Err(TryRecvError::Disconnected)) => {
                self.coming = None;
                false
            }
            Some(Err(TryRecvError::Empty)) | None => false,
        }
    }

    /// One that has `check` already.
    #[cfg(test)]
    pub fn holding(check: Check) -> Checker {
        Checker { last: Some(check), coming: None }
    }

    /// One whose next check never comes.
    #[cfg(test)]
    pub fn waiting(last: Option<Check>) -> Checker {
        let (tx, rx) = channel();
        std::mem::forget(tx);
        Checker { last, coming: Some(rx) }
    }

    pub fn busy(&self) -> bool {
        self.coming.is_some()
    }

    pub fn check(&self) -> Option<&Check> {
        self.last.as_ref()
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The light beside PLAY.

/// The game, as far as the light cares.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Running {
    #[default]
    No,
    Yes,
    /// The player let the launcher close it, and it would not (`m_running_stuck`).
    Stuck,
}

/// What the light needs beside the check, as it is now.
#[derive(Clone, Debug)]
pub struct Start {
    /// `larp.exe` is there.
    pub has_layer: bool,
    /// The game folder, empty with none chosen, and what it holds.
    pub game_dir: String,
    pub game: GameExe,
    /// [`crate::play::has_agility`].
    pub has_agility: bool,
    pub wine: bool,
    pub running: Running,
    /// [`system::little_memory_left`].
    pub little_memory: bool,
    /// [`crate::play::mfg_missing`], with an NVIDIA card.
    pub mfg_missing: bool,
    /// The upscaler chosen, where it is not here ([`crate::play::missing_upscaler`]).
    pub no_upscaler: Option<&'static str>,
    /// The player's answers of before: the files they start without all the same (`files_seen`), the driver not to be told
    /// of again (`driver_told`), and that a start with files of two releases is fine this time.
    pub files_seen: String,
    /// The game stopped itself for want of a file since that answer.
    pub files_stopped: bool,
    pub driver_told: String,
    pub mixed_ok: bool,
}

impl Start {
    /// As PLAY would find it. Looks at some files: once a second is enough, not every frame.
    pub fn look(root: &Root, s: &Settings, host: &Host, running: Running, mixed_ok: bool) -> Start {
        let layer = root.layer.as_ref();
        Start {
            has_layer: layer.is_some(),
            game_dir: s.get("game_dir").trim().to_owned(),
            game: crate::paths::game_exe(s.get("game_dir")),
            has_agility: crate::play::has_agility(layer),
            wine: system::on_wine(),
            running,
            little_memory: system::little_memory_left(),
            mfg_missing: host.nvidia && layer.is_some_and(|l| crate::play::mfg_missing(s, l).is_some()),
            no_upscaler: crate::play::missing_upscaler(s, host),
            files_seen: s.get("files_seen").to_owned(),
            files_stopped: crate::services::stopped_for_a_file(layer) > s.get("files_stop").parse().unwrap_or(0),
            driver_told: s.get("driver_told").to_owned(),
            mixed_ok,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    Green,
    Yellow,
    Red,
    /// The PC is still being read.
    Gray,
}

/// What stands in PLAY's place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Play,
    /// PLAY in grey: it would not start. Pressed, it says why, and where the launcher lets the player start anyway, that.
    Unavailable,
    // What puts it right.
    ChooseFolder,
    UpdateCenter,
    GetSdk,
    Running,
}

/// Where the light's line leads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lead {
    /// "Open the PC check", at the line it is about.
    PcCheck(LineKind),
    /// "See the fix": what the launcher says of this reason when PLAY is pressed, its message or question.
    Fix,
    /// The same of a card that nothing helps now: "Read more".
    Why,
    /// "See the files", on the Game page.
    Files,
    /// "Change": this setting's place.
    Setting(&'static str),
}

impl Lead {
    pub fn word(self) -> &'static Text {
        match self {
            Lead::PcCheck(_) => &texts::OPEN_CHECK,
            Lead::Fix => &texts::SEE_FIX,
            Lead::Why => &texts::READ_MORE,
            Lead::Files => &texts::SEE_FILES,
            Lead::Setting(_) => &texts::CHANGE,
        }
    }
}

/// The one thing the light names, those that come first before the others: the first that holds is it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Running,
    // It cannot start.
    Stuck,
    NoLayer,
    NoFolder,
    WrongFolder,
    InCloud,
    CutShort,
    NoAgility,
    CardTooOld,
    DriverTooOld,
    CardLacks,
    // It starts, and this is worth a look.
    Mixed,
    GameFiles,
    PageFile,
    MemoryLeft,
    AgilityOnWine,
    OldDriver,
    FreeSpace,
    Upscaler,
    Mfg,
    // Nothing is known against it.
    Checking,
    Ready,
}

const REASONS: [Reason; 22] = {
    use Reason::*;
    [
        Running, Stuck, NoLayer, NoFolder, WrongFolder, InCloud, CutShort, NoAgility, CardTooOld, DriverTooOld, CardLacks, Mixed, GameFiles, PageFile,
        MemoryLeft, AgilityOnWine, OldDriver, FreeSpace, Upscaler, Mfg, Checking, Ready,
    ]
};

impl Reason {
    fn holds(self, check: Option<&Check>, start: &Start) -> bool {
        let read = check.map(|c| &c.read);
        let hw = read.map(|r| &r.hw);
        // (Read of the folder chosen before: says nothing of this one.)
        let of_folder = read.filter(|r| r.game_dir == start.game_dir);
        let line = |kind| check.and_then(|c| c.state(kind));
        let is_marked = |kind| matches!(line(kind), Some(State::Fix | State::Better));
        // Without the packaged D3D12 any card is refused.
        let refused = hw.is_some_and(|h| h.card_refused) && start.has_agility;
        match self {
            Reason::Running => start.running == Running::Yes,
            Reason::Stuck => start.running == Running::Stuck,
            Reason::NoLayer => !start.has_layer,
            Reason::NoFolder => start.game == GameExe::Missing && start.game_dir.is_empty(),
            Reason::WrongFolder => start.game == GameExe::Missing,
            Reason::InCloud => start.game == GameExe::Cloud,
            Reason::CutShort => matches!(start.game, GameExe::Empty(_)),
            Reason::NoAgility => !start.has_agility && !start.wine,
            Reason::CardTooOld => refused && hw.is_some_and(|h| h.too_old.is_some()),
            Reason::DriverTooOld => refused && hw.and_then(|h| h.driver.as_ref()).is_some_and(|d| d.refused),
            Reason::CardLacks => refused,
            Reason::Mixed => !start.mixed_ok && read.is_some_and(|r| r.mixed),
            Reason::GameFiles => check.is_some_and(|c| c.lacks_files(&start.game_dir, &start.files_seen, start.files_stopped)),
            Reason::PageFile => is_marked(LineKind::PageFile),
            Reason::MemoryLeft => start.little_memory,
            Reason::AgilityOnWine => !start.has_agility,
            // As the launcher itself tells of it: one a little under what is recommended only shows in the check.
            Reason::OldDriver => hw.and_then(|h| h.driver.as_ref()).is_some_and(|d| d.tells() && start.driver_told != format!("{}|never", d.driver.version)),
            Reason::FreeSpace => of_folder.is_some() && line(LineKind::FreeSpace) == Some(State::Fix),
            Reason::Upscaler => start.no_upscaler.is_some(),
            Reason::Mfg => start.mfg_missing,
            Reason::Checking => check.is_none(),
            Reason::Ready => true,
        }
    }

    fn color(self) -> Color {
        use Reason::*;
        match self {
            Running | Ready => Color::Green,
            Stuck | NoLayer | NoFolder | WrongFolder | InCloud | CutShort | NoAgility | CardTooOld | DriverTooOld | CardLacks => Color::Red,
            Mixed | GameFiles | PageFile | MemoryLeft | AgilityOnWine | OldDriver | FreeSpace | Upscaler | Mfg => Color::Yellow,
            Checking => Color::Gray,
        }
    }

    fn words(self, start: &Start) -> Words {
        Words::one(match self {
            Reason::Running => &texts::RUNNING,
            Reason::Stuck => &texts::STUCK,
            Reason::NoLayer => &texts::NO_LAYER,
            Reason::NoFolder => &texts::NO_FOLDER,
            Reason::WrongFolder => &texts::WRONG_FOLDER,
            Reason::InCloud => &texts::IN_CLOUD,
            Reason::CutShort => &texts::CUT_SHORT,
            Reason::NoAgility => &texts::NO_AGILITY,
            Reason::CardTooOld => &texts::CARD_TOO_OLD,
            Reason::DriverTooOld => &texts::DRIVER_TOO_OLD,
            Reason::CardLacks => &texts::CARD_LACKS,
            Reason::Mixed => &texts::BUT_MIXED,
            Reason::GameFiles => &texts::BUT_FILES,
            Reason::PageFile => &texts::BUT_PAGEFILE,
            Reason::MemoryLeft => &texts::BUT_MEMORY_LEFT,
            Reason::AgilityOnWine => &texts::BUT_AGILITY,
            Reason::OldDriver => &texts::BUT_DRIVER,
            Reason::FreeSpace => &texts::BUT_SPACE,
            Reason::Upscaler => return Words::Key("ready_without", vec![Arg::Said(start.no_upscaler.unwrap_or_default().to_owned())]),
            Reason::Mfg => &texts::BUT_MFG,
            Reason::Checking => &texts::CHECKING,
            Reason::Ready => return Words::key("ready"),
        })
    }

    fn button(self) -> Button {
        match self {
            Reason::Running => Button::Running,
            Reason::NoFolder | Reason::WrongFolder => Button::ChooseFolder,
            Reason::NoLayer => Button::UpdateCenter,
            Reason::NoAgility => Button::GetSdk,
            _ if self.color() == Color::Red => Button::Unavailable,
            _ => Button::Play,
        }
    }

    fn lead(self) -> Option<Lead> {
        match self {
            Reason::PageFile => Some(Lead::PcCheck(LineKind::PageFile)),
            Reason::OldDriver => Some(Lead::PcCheck(LineKind::Driver)),
            Reason::FreeSpace => Some(Lead::PcCheck(LineKind::FreeSpace)),
            Reason::GameFiles => Some(Lead::Files),
            Reason::CardTooOld => Some(Lead::Why),
            Reason::Upscaler => Some(Lead::Setting("upscaler")),
            // (What is to be done stands in PLAY's place.)
            Reason::NoFolder | Reason::WrongFolder | Reason::NoLayer | Reason::NoAgility => None,
            _ if matches!(self.color(), Color::Red | Color::Yellow) => Some(Lead::Fix),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Light {
    pub color: Color,
    pub reason: Reason,
    pub words: Words,
    pub button: Button,
    pub lead: Option<Lead>,
}

/// The light beside PLAY: will it start, and what to look at. Nothing is read here. The setup lines that only could be
/// better do not dim it for a drive that is an HDD or getting full, nor do the optional ones or anything unidentified.
pub fn light(check: Option<&Check>, start: &Start) -> Light {
    let reason = REASONS.into_iter().find(|r| r.holds(check, start)).unwrap_or(Reason::Ready);
    Light { color: reason.color(), reason, words: reason.words(start), button: reason.button(), lead: reason.lead() }
}

/// Made-up PCs, for the tests here and the window's.
#[cfg(test)]
pub mod samples {
    use super::*;
    use crate::drivers::{Found, day};
    use crate::system::Driver;

    pub fn amd(version: &str, date: &str) -> Driver {
        Driver { card: "AMD Radeon RX 6700 XT".into(), version: version.into(), maker: Maker::Amd, date: day(date) }
    }

    /// A PC with nothing to look at.
    pub fn fine() -> Readings {
        Readings {
            hw: Hardware {
                gpu: "AMD Radeon RX 6700 XT".into(),
                vram_gb: 11.98,
                screen_w: 2560,
                screen_h: 1440,
                ram_gb: 31.9,
                cpu_name: Some("AMD Ryzen 7 5800X 8-Core Processor".into()),
                card_asked: true,
                card_refused: false,
                refused: Vec::new(),
                too_old: None,
                driver: Some(Found::of(amd("26.12.1", "12-15-2026"), false)),
            },
            page_file: Some(file(31.9, 60.0, &["C:"])),
            in_use: None,
            game_dir: r"D:\Game".into(),
            drive: Some(Drive::Ssd),
            lumegx_drive: Some(Drive::Ssd),
            free: room(212.4),
            integrity: Some(true),
            lumegx_dir: r"D:\LumeGX".into(),
            facts: Facts::default(),
            rebar: None,
            mixed: false,
            textures_bad: false,
            files_bad: String::new(),
        }
    }

    pub fn file(ram_gb: f64, file_gb: f64, managed: &[&str]) -> PageFile {
        PageFile { ram_gb, reach_gb: ram_gb + file_gb, file_gb, managed: managed.iter().map(|d| (*d).to_owned()).collect(), by_disk: false }
    }

    pub fn room(gb: f64) -> Option<Room> {
        Some(Room { gb, on: None, want: 35.0, cache_alone: false })
    }

    pub fn with(change: impl FnOnce(&mut Readings)) -> Check {
        let mut read = fine();
        change(&mut read);
        Check::of(read)
    }
}

#[cfg(test)]
mod tests {
    use super::samples::*;
    use super::*;
    use crate::drivers::Found;
    use crate::system::Driver;

    /// What an upload's summary takes of the check: ReBAR and why not, a file beside by its name alone, and the lines
    /// that are not in order.
    #[test]
    fn the_summary_takes_what_is_not_in_order() {
        use crate::system::Rebar;
        use serde_json::json;
        let said = |change: &dyn Fn(&mut Readings)| serde_json::Value::Object(with(change).said());
        assert_eq!(said(&|_| ()), json!({"integrity": true, "advice": []}), "a PC in order, ReBAR not read");
        assert_eq!(said(&|r| r.rebar = Some(Rebar::On)), json!({"rebar": true, "integrity": true, "advice": []}));
        assert_eq!(said(&|r| r.rebar = Some(Rebar::Unchecked)), json!({"integrity": true, "advice": []}), "not known is not said");
        for (rebar, why, advised) in [(Rebar::DeveloperMode, "developer_mode", true), (Rebar::Bios, "bios", true), (Rebar::Rx5000, "rx5000", true), (Rebar::OldCard, "old_card", false), (Rebar::Off, "off", false)] {
            let s = said(&|r| r.rebar = Some(rebar.clone()));
            assert_eq!((&s["rebar"], &s["rebar_why"], &s["beside"]), (&json!(false), &json!(why), &serde_json::Value::Null));
            assert_eq!(s["advice"], if advised { json!(["rebar"]) } else { json!([]) }, "{why}: only what the player can change");
        }
        let s = said(&|r| r.rebar = Some(Rebar::OtherDll(r"C:\Users\Maria\Game\dxgi.dll".into())));
        assert_eq!((&s["rebar_why"], &s["beside"]), (&json!("other_dll"), &json!(["dxgi.dll"])));
        // The other lines, each by its word; one that could not be read is not advice.
        let s = said(&|r| (r.drive, r.free, r.integrity) = (Some(Drive::Hdd), room(1.0), None));
        let advice: Vec<&str> = s["advice"].as_array().unwrap().iter().filter_map(|a| a.as_str()).collect();
        assert!(advice.contains(&"drive") && advice.contains(&"space") && !advice.contains(&"pagefile") && s.get("integrity").is_none(), "{s}");
        assert_eq!(said(&|r| (r.drive, r.page_file) = (None, None))["advice"], json!([]));
    }

    /// By what is left for the game, not by the share; nothing where the game takes it itself.
    #[test]
    fn the_memory_in_use_is_judged_by_what_is_left() {
        let of = |ram_gb: f64, used: f64, up_h: f64| with(|r| r.in_use = Some(InUse { ram_gb, free_gb: ram_gb - used, up_h }));
        for (ram, used, state) in [
            (7.9, 0.8, State::Ok), (7.9, 2., State::Better), (15.9, 3.8, State::Ok), (15.9, 4., State::Better), (23.9, 4.8, State::Ok), (23.9, 5., State::Better),
            (31.9, 5.8, State::Ok), (31.9, 6., State::Better), (63.9, 8., State::Ok), (63.9, 15.8, State::Ok), (63.9, 16., State::Better),
            // Between two sizes, and past the last: 37 of 48 GB, 96 of 128.
            (47.9, 10.8, State::Ok), (47.9, 11., State::Better), (127.9, 31.8, State::Ok), (127.9, 32., State::Better),
        ] {
            let check = of(ram, used, 1.);
            let l = line(&check, LineKind::InUse);
            assert_eq!((l.state, l.text.len()), (state, usize::from(state == State::Better)), "{used} of {ram}");
            assert!(check.said()["advice"].as_array().unwrap().is_empty());
        }
        // Windows long up is brought up with it, and only then.
        for (used, up_h, says) in [(24., 7.9, 1), (24., 8.5, 2), (5., 200., 0)] {
            assert_eq!(line(&of(31.9, used, up_h), LineKind::InUse).text.len(), says, "{used} GB, {up_h} h");
        }
        let check = of(31.9, 9.1, 76.9);
        assert_eq!((en(&line(&check, LineKind::InUse).value), en(&line(&check, LineKind::Uptime).value)), ("9 GB \u{b7} 22 GB free".into(), "3 d 4 h".into()));
        assert_eq!((en(&line(&of(31.9, 9., 5.7), LineKind::Uptime).value), line(&check, LineKind::Uptime).state), ("5 h".into(), State::Told));
        // Read again as it is opened, and gone while the game runs.
        let mut checker = Checker::holding(check);
        checker.look_again(Some(InUse { ram_gb: 31.9, free_gb: 6., up_h: 77. }));
        assert_eq!(line(checker.check().unwrap(), LineKind::InUse).state, State::Better);
        checker.look_again(None);
        assert!(!checker.check().unwrap().setup.iter().any(|l| matches!(l.kind, LineKind::InUse | LineKind::Uptime)));
    }

    fn start() -> Start {
        Start {
            has_layer: true,
            game_dir: r"D:\Game".into(),
            game: GameExe::Ok,
            has_agility: true,
            wine: false,
            running: Running::No,
            little_memory: false,
            mfg_missing: false,
            no_upscaler: None,
            files_seen: String::new(),
            files_stopped: false,
            driver_told: String::new(),
            mixed_ok: false,
        }
    }

    fn line(check: &Check, kind: LineKind) -> &Line {
        check.setup.iter().chain(&check.optional).find(|l| l.kind == kind).unwrap()
    }

    fn en(words: &Words) -> String {
        words.text(Lang::En)
    }

    #[test]
    fn every_text_is_there_in_every_language_with_its_places() {
        let marks = |s: &str| {
            let mut m: Vec<&str> = ["{0}", "{1}", "{2}"].into_iter().filter(|m| s.contains(m)).collect();
            m.sort_unstable();
            m
        };
        for (name, all) in texts::ALL {
            for lang in Lang::ALL {
                let own = all.get(lang);
                assert!(!own.trim().is_empty() && marks(own) == marks(all.get(Lang::En)), "{name} {lang:?}: {own}");
            }
        }
        // A whole sentence is the same in no two of them.
        for lang in Lang::ALL.into_iter().filter(|l| *l != Lang::En) {
            assert_ne!(texts::INTEGRITY_ON.get(lang), texts::INTEGRITY_ON.get(Lang::En), "{lang:?}");
        }
    }

    #[test]
    fn a_part_says_its_rating_or_the_name_to_copy() {
        let card = |gpu: &str, vram: f64| with(|r| (r.hw.gpu, r.hw.vram_gb) = (gpu.into(), vram)).parts[0].clone();
        let known = card("AMD Radeon RX 5700 XT", 7.98);
        assert_eq!((known.rating, en(&known.value).as_str(), known.action), (Some(Rating::Good), "RX 5700 XT  \u{b7}  8 GB", None));
        // One whose name Windows has, and too few players: as one it cannot name.
        for gpu in ["NVIDIA GeForce RTX 4060", "AMD Radeon(TM) Graphics"] {
            let not = card(gpu, 8.0);
            assert_eq!((not.rating, en(&not.value).as_str(), not.action), (None, "Unidentified", Some(Action::Copy(gpu.into()))));
            assert!(en(&not.text[0]).contains(gpu) && en(&not.text[1]).contains("You can play all the same."));
        }
        let none = card("?", 0.0);
        assert_eq!((none.rating, none.text.len(), none.action), (None, 0, None));
        let processor = with(|r| r.hw.cpu_name = Some("AMD Ryzen 7 5700G with Radeon Graphics".into())).parts[1].clone();
        assert_eq!((processor.rating, processor.action), (None, Some(Action::Copy("AMD Ryzen 7 5700G with Radeon Graphics".into()))));
        assert_eq!(en(&with(|_| {}).parts[1].value), "Ryzen 7 5800X");
    }

    #[test]
    fn sixteen_gigabytes_count_as_sixteen() {
        for (ram, sold, want) in [
            (15.9, 16., Some(Rating::Okay)), (15.36, 16., Some(Rating::Okay)), (16.0, 16., Some(Rating::Okay)), (31.9, 32., Some(Rating::Good)), (23.8, 24., Some(Rating::Okay)),
            (47.9, 48., Some(Rating::Good)), (7.9, 8., None), (11.8, 12., None),
        ] {
            let check = with(|r| r.hw.ram_gb = ram);
            assert_eq!((sold_gb(ram), check.parts[2].rating), (sold, want), "{ram}");
            // How much there is of it is said, rated or not.
            assert_eq!(en(&check.parts[2].value), format!("{sold} GB"));
            assert!(check.parts[2].text.is_empty() && check.parts[2].action.is_none(), "nothing to open");
        }
    }

    #[test]
    fn the_whole_pc_is_its_lowest_rated_part_and_says_what_is_missing() {
        let said = |c: &Check| (c.rating, c.missing().map(|m| en(&m)));
        assert_eq!(said(&with(|_| {})), (Some(Rating::Okay), None));
        let no_card = with(|r| (r.hw.gpu, r.hw.cpu_name, r.hw.ram_gb) = ("AMD Radeon(TM) Graphics".into(), Some("AMD Ryzen 5 5500".into()), 15.9));
        assert_eq!(said(&no_card), (Some(Rating::Borderline), Some("card unidentified".into())));
        let only_memory = with(|r| (r.hw.gpu, r.hw.cpu_name) = ("?".into(), None));
        assert_eq!(said(&only_memory), (Some(Rating::Good), Some("card unidentified, processor unidentified".into())));
        assert_eq!(said(&with(|r| r.hw.ram_gb = 7.9)), (Some(Rating::Okay), Some("memory not rated".into())));
        let none = with(|r| (r.hw.gpu, r.hw.cpu_name, r.hw.ram_gb) = ("?".into(), None, 0.0));
        assert_eq!(said(&none), (None, None));
        // Nothing known is no weak PC.
        assert_eq!((en(&none.fit_words()).as_str(), none.fit.unwrap().by), ("Balanced", By::UnknownCard));
    }

    /// The check's best fit is the presets' own, and says what decided it.
    #[test]
    fn the_best_fit_names_what_decides() {
        let says = |c: &Check| (en(&c.fit_words()), en(&fit_says(c.fit.unwrap().by)));
        let of = |gpu: &str, vram: f64, cpu: &str, ram: f64| with(|r| (r.hw.gpu, r.hw.vram_gb, r.hw.cpu_name, r.hw.ram_gb) = (gpu.into(), vram, Some(cpu.into()), ram));
        // With the same CPU and RAM the non-XT card ties for lowest. The XT leaves the CPU first.
        let c = of("AMD Radeon RX 5700", 7.98, "AMD Ryzen 5 3600 6-Core Processor", 15.9);
        let estimate = "Our estimate for your system, based on testing and player feedback.";
        assert_eq!((says(&c), c.fit.unwrap().by), (("Balanced".into(), estimate.into()), By::Card));
        let c = of("AMD Radeon RX 5700 XT", 7.98, "AMD Ryzen 5 3600 6-Core Processor", 15.9);
        assert_eq!((says(&c), c.fit.unwrap().by), (("Balanced".into(), estimate.into()), By::Processor));
        assert_eq!(c.fit, profiles::best_fit(&Pc::of(&c.read.hw)));
        let c = of("AMD Radeon RX 5700 XT", 7.98, "AMD Ryzen 7 1700 Eight-Core Processor", 31.9);
        assert_eq!((says(&c), c.fit.unwrap().by), (("Optimized".into(), estimate.into()), By::Processor));
        let c = of("AMD Radeon RX 9070 XT", 15.92, "AMD Ryzen 7 9800X3D 8-Core Processor", 31.9);
        assert_eq!((says(&c).0.as_str(), c.fit.unwrap().by), ("High Quality", By::AllGood));
        let c = of("NVIDIA GeForce RTX 5060", 7.96, "AMD Ryzen 5 5600 6-Core Processor", 31.9);
        assert_eq!((says(&c).0.as_str(), c.fit.unwrap().by), ("Balanced", By::UnknownCard));
    }

    /// A card the layer refuses for good has no rating, no best fit, and a red light; so has one of its kind by its
    /// name where larp.exe did not say. Where it said that it takes the card, only the rating is missing.
    #[test]
    fn a_refused_card_says_what_it_lacks() {
        let of = |gpu: &str| with(|r| (r.hw.gpu, r.hw.card_refused, r.hw.too_old) = (gpu.into(), true, Some(gpu.into()))).parts[0].text.iter().map(en).collect::<Vec<_>>();
        for (gpu, last) in [
            ("Radeon RX 580 Series", "For the RX 400 and RX 500 series"), ("AMD Radeon RX 460", "For the RX 400 and RX 500 series"), ("Radeon RX Vega 64", "On RX Vega and Radeon VII"),
            ("AMD Radeon VII", "On RX Vega and Radeon VII"), ("AMD FirePro W5100", "What it lacks"), ("AMD Radeon R7 M360", "What it lacks"),
        ] {
            let text = of(gpu);
            assert_eq!(text[0], "LumeGX currently doesn't run on this card.");
            assert!(text[1].contains("Direct3D 12 Enhanced Barriers") && text.last().unwrap().starts_with(last), "{gpu}: {text:?}");
        }
    }

    #[test]
    fn a_refused_card_is_never_rated() {
        for gpu in ["Radeon RX 580 Series", "Radeon RX 570 Series", "Radeon RX Vega", "AMD Radeon VII"] {
            let of = |refused: bool, asked: bool, too_old: bool| {
                with(|r| (r.hw.gpu, r.hw.vram_gb, r.hw.card_refused, r.hw.card_asked, r.hw.too_old) = (gpu.into(), 8.0, refused, asked, too_old.then(|| gpu.to_owned())))
            };
            for c in [of(true, true, true), of(true, true, false), of(false, false, false)] {
                assert!(c.refused() && c.parts[0].refused, "{gpu}");
                assert_eq!((c.parts[0].rating, c.rating, c.missing(), c.fit), (None, None, None, None), "{gpu}");
                assert!(!en(&c.fit_words()).contains("Balanced"));
            }
            assert_eq!(light(Some(&of(true, true, false)), &start()).color, Color::Red);
            // No larp.exe: red for that.
            assert_eq!(light(Some(&of(false, false, false)), &Start { has_layer: false, ..start() }).color, Color::Red);
            let taken = of(false, true, false);
            assert_eq!((taken.refused(), taken.parts[0].rating, en(&taken.parts[0].value).as_str()), (false, None, "Unidentified"), "{gpu}");
        }
        // A driver too old refuses a card that can: its rating stays, the driver is what needs fixing.
        let driver = with(|r| (r.hw.gpu, r.hw.vram_gb, r.hw.card_refused, r.hw.driver) = ("AMD Radeon RX 5700 XT".into(), 7.98, true, Some(Found::of(amd("21.5.2", ""), true))));
        assert_eq!((driver.refused(), driver.parts[0].rating, driver.needs_fixing()), (false, Some(Rating::Good), true));
    }

    #[test]
    fn a_page_file_too_small_needs_fixing_as_the_start_would_ask() {
        let of = |f: Option<PageFile>| with(|r| r.page_file = f);
        let small = of(Some(file(15.9, 2.0, &[])));
        let l = line(&small, LineKind::PageFile);
        assert_eq!((en(&l.value).as_str(), l.state), ("2 GB, fixed", State::Fix));
        assert!(en(&l.text[0]).contains("about 18 GB") && en(&l.text[1]).contains("Automatically manage"));
        assert_eq!(l.action, Some(Action::Setting(PERFORMANCE_OPTIONS)));
        assert!(small.needs_fixing());
        for (f, value, state) in [
            (file(15.9, 47.0, &["C:"]), "Windows manages it", State::Ok),
            (file(7.9, 24.0, &["C:"]), "Windows manages it", State::Better),
            (file(15.9, 0.5, &[]), "512 MB, fixed", State::Fix),
            (file(31.9, 0.0, &[]), "None", State::Better),
            (file(63.8, 0.0, &[]), "None", State::Ok),
            // At the limits themselves.
            (file(16.0, 13.9, &[]), "14 GB, fixed", State::Fix),
            (file(16.0, 14.0, &[]), "14 GB, fixed", State::Better),
            (file(16.0, 23.9, &[]), "24 GB, fixed", State::Better),
            (file(16.0, 24.0, &[]), "24 GB, fixed", State::Ok),
        ] {
            let c = of(Some(f));
            let l = line(&c, LineKind::PageFile);
            assert_eq!((en(&l.value).as_str(), l.state, l.text.is_empty()), (value, state, state == State::Ok));
        }
        // Full of files, the drive is what is to be looked at.
        let full = of(Some(PageFile { by_disk: true, ..file(15.9, 5.0, &["C:"]) }));
        assert!(en(&line(&full, LineKind::PageFile).text[1]).contains("Free at least 20 GB on C:"));
        assert_eq!(line(&of(None), LineKind::PageFile).state, State::Unidentified);
    }

    #[test]
    fn a_driver_is_marked_only_where_the_good_ones_are_known() {
        let of = |f: Option<Found>| with(|r| r.hw.driver = f);
        let nvidia = Driver { card: "NVIDIA GeForce RTX 4070".into(), version: "566.36".into(), maker: Maker::Nvidia, date: None };
        for (found, name, state) in [
            (Found::of(amd("26.12.1", ""), false), "AMD driver", State::Ok),
            (Found::of(amd("26.11.2", ""), false), "AMD driver", State::Ok),
            (Found::of(amd("26.9.1", ""), false), "AMD driver", State::Better),
            (Found::of(amd("24.3.1", ""), false), "AMD driver", State::Better),
            // Old, and the game starts with it: never more than that.
            (Found::of(amd("21.5.2", ""), false), "AMD driver", State::Better),
            (Found::of(amd("21.5.2", ""), true), "AMD driver", State::Fix),
            (Found::of(nvidia.clone(), false), "NVIDIA driver", State::Told),
            (Found::of(nvidia, true), "NVIDIA driver", State::Fix),
        ] {
            let c = of(Some(found.clone()));
            let l = line(&c, LineKind::Driver);
            assert_eq!((en(&l.name).as_str(), l.state, l.action.is_some()), (name, state, matches!(state, State::Fix | State::Better)), "{found:?}");
        }
        let better = of(Some(Found::of(amd("26.9.1", ""), false)));
        assert_eq!(line(&better, LineKind::Driver).action.as_ref().map(|a| en(&a.label())).as_deref(), Some("AMD driver page"));
        assert_eq!(en(&line(&better, LineKind::Driver).text[0]), "26.11.2 or newer is recommended.");
        assert_eq!(line(&of(None), LineKind::Driver).state, State::Unidentified);
        // RDNative's own number: read, and not taken for a new driver.
        for date in ["", "12-15-2026"] {
            let own = of(Some(Found::of(amd("35.0.65535.65535", date), false)));
            assert_eq!((en(&line(&own, LineKind::Driver).value).as_str(), line(&own, LineKind::Driver).state), ("RDNative", State::Told));
            assert_eq!(own.done(), (3, 3));
        }
    }

    #[test]
    fn only_judged_lines_are_counted_and_the_optional_ones_never() {
        let said = |c: &Check| c.done_words().map(|w| en(&w));
        let all = with(|_| {});
        assert_eq!(said(&all).as_deref(), Some("4 of 4 done"));
        assert_eq!((said(&with(|r| r.drive = None)).as_deref(), with(|r| r.drive = None).setup.last().unwrap().kind), (Some("3 of 3 done"), LineKind::DriveType));
        let two = with(|r| {
            r.page_file = Some(file(15.9, 2.0, &[]));
            r.hw.driver = Some(Found::of(amd("26.9.1", ""), false));
        });
        assert_eq!(said(&two).as_deref(), Some("2 of 4 done"));
        assert_eq!(two.setup.iter().map(|l| l.kind).collect::<Vec<_>>(), [LineKind::PageFile, LineKind::FreeSpace, LineKind::Driver, LineKind::DriveType]);
        // Whatever the optional ones say, all else stays as it was.
        for integrity in [None, Some(true), Some(false)] {
            let c = with(|r| r.integrity = integrity);
            let l = &c.optional[0];
            assert_eq!((l.state, l.action.is_some()), match integrity { None => (State::Unidentified, false), Some(true) => (State::Optional, true), Some(false) => (State::Ok, false) });
            assert_eq!((said(&c), c.rating, c.needs_fixing()), (said(&all), all.rating, false));
            assert_eq!(light(Some(&c), &start()).reason, Reason::Ready);
        }
        let bare = with(|r| {
            (r.page_file, r.drive, r.free, r.hw.driver) = (None, None, None, None);
        });
        assert_eq!((said(&bare), bare.needs_fixing()), (None, false));
        assert_eq!(light(Some(&bare), &start()).color, Color::Green, "nothing unidentified dims it");
    }

    /// ReBAR could be better only where the player can have it; it never dims the light.
    #[test]
    fn rebar_is_told_with_what_to_do_about_it() {
        for (rebar, value, state, says) in [
            (Rebar::On, "On", State::Ok, ""),
            (Rebar::Unchecked, "Not checked yet", State::Unidentified, ""),
            (Rebar::Off, "Off", State::Told, ""),
            (Rebar::OldCard, "Off", State::Told, "may not support it"),
            (Rebar::Bios, "Off", State::Better, "in the BIOS"),
            (Rebar::Rx5000, "Off", State::Better, "registry value"),
            (Rebar::DeveloperMode, "Off", State::Better, "Developer Mode"),
            (Rebar::OtherDll("dxgi.dll".into()), "Off", State::Better, "dxgi.dll"),
        ] {
            let c = with(|r| r.rebar = Some(rebar.clone()));
            let l = line(&c, LineKind::Rebar);
            assert_eq!((en(&l.value).as_str(), l.state, l.text.is_empty()), (value, state, says.is_empty()), "{rebar:?}");
            assert!(l.text.last().is_none_or(|w| en(w).contains(says)), "{rebar:?}: {:?}", l.text);
            // Where the player can have it: what it could be worth comes first, with no number in it.
            let worth = "Turning it on could make the game noticeably faster.";
            assert_eq!(l.text.first().map(en).as_deref() == Some(worth), state == State::Better, "{rebar:?}");
            assert_eq!(l.text.len(), if state == State::Better { 2 } else { usize::from(!says.is_empty()) });
            assert!(!l.text.iter().any(|w| en(w).contains('%')), "{rebar:?}");
            assert_eq!(l.action.is_some(), rebar == Rebar::DeveloperMode);
            assert_eq!((light(Some(&c), &start()).color, c.needs_fixing()), (Color::Green, false));
        }
        assert!(with(|_| {}).setup.iter().all(|l| l.kind != LineKind::Rebar), "none under Wine");
        // A PC that starts in legacy mode: said where ReBAR is to be had in the BIOS, and nowhere else.
        let legacy = "Your PC starts in legacy mode (CSM), so Resizable BAR cannot be turned on as it is.";
        for (rebar, uefi, told) in [
            (Rebar::Bios, Some(false), true),
            (Rebar::Rx5000, Some(false), true),
            (Rebar::DeveloperMode, Some(false), true),
            (Rebar::Bios, Some(true), false),
            (Rebar::Bios, None, false),
            (Rebar::OtherDll("dxgi.dll".into()), Some(false), false),
            (Rebar::On, Some(false), false),
            (Rebar::OldCard, Some(false), false),
            (Rebar::Off, Some(false), false),
            (Rebar::Unchecked, Some(false), false),
        ] {
            let c = with(|r| (r.rebar, r.facts.uefi) = (Some(rebar.clone()), uefi));
            let texts: Vec<String> = line(&c, LineKind::Rebar).text.iter().map(en).collect();
            assert_eq!(texts.iter().any(|t| t.starts_with(legacy)), told, "{rebar:?} {uefi:?}: {texts:?}");
            assert!(!told || (texts.len() == 3 && texts[1].starts_with(legacy) && texts[1].contains("only if you know how")), "{texts:?}");
        }
        // Off where it can be had, it is the first of the lines that could be better; what needs fixing stays before it.
        let c = with(|r| (r.rebar, r.drive, r.free) = (Some(Rebar::Bios), Some(Drive::Hdd), room(1.0)));
        let kinds: Vec<LineKind> = c.setup.iter().filter(|l| l.state != State::Ok).map(|l| l.kind).collect();
        assert_eq!(kinds, [LineKind::FreeSpace, LineKind::Rebar, LineKind::DriveType]);
    }

    /// Leaving LumeGX's folder out of Defender's scanning is offered always, right under memory integrity, as the
    /// player's choice: gray, never counted, never advice, and nothing to do with PLAY.
    #[test]
    fn defenders_exclusion_is_always_offered_and_never_judged() {
        for integrity in [None, Some(true), Some(false)] {
            let c = with(|r| r.integrity = integrity);
            let kinds: Vec<LineKind> = c.optional.iter().map(|l| l.kind).collect();
            assert_eq!(kinds, [LineKind::Integrity, LineKind::Defender], "{integrity:?}");
            let l = &c.optional[1];
            assert_eq!((en(&l.name).as_str(), en(&l.value).as_str(), l.state, &l.action), ("Windows Defender", "", State::Optional, &None));
            let text: Vec<String> = l.text.iter().map(en).collect();
            assert!(text[0] == "LumeGX writes thousands of small shader files, and Windows Defender scans each one.", "{text:?}");
            assert!(text[1] == r"Excluding the LumeGX folder (D:\LumeGX) can lower that load, but Defender then no longer checks it. Entirely optional and at your own risk.", "{text:?}");
            assert!(c.setup.iter().all(|l| l.kind != LineKind::Defender));
            assert_eq!((light(Some(&c), &start()).color, c.needs_fixing(), &c.said()["advice"]), (Color::Green, false, &serde_json::json!([])));
        }
        // A PC with things to fix is told of it the same, and counts no more for it.
        let (with_it, without) = (with(|r| r.free = room(1.0)), with(|r| (r.free, r.lumegx_dir) = (room(1.0), String::new())));
        assert_eq!((with_it.optional.len(), without.optional.len()), (2, 1), "none under Wine");
        assert_eq!((with_it.needs_fixing(), light(Some(&with_it), &start())), (without.needs_fixing(), light(Some(&without), &start())));
    }

    /// The memory's speed and sticks, the power and the card's slot: said as what could or often helps, judged only
    /// where the player can do something, and not shown at all where they could not be read.
    #[test]
    fn more_of_the_pc_is_worth_a_look_where_it_could_be_better() {
        use crate::pcfacts::Facts;
        let kinds = [LineKind::RamSpeed, LineKind::RamSticks, LineKind::Power, LineKind::Lanes];
        assert!(with(|_| {}).setup.iter().all(|l| !kinds.contains(&l.kind)), "nothing read: no line, and nothing guessed");
        let of = |facts: Facts| with(|r| r.facts = facts.clone());
        let said = |c: &Check, kind| {
            let l = line(c, kind);
            (en(&l.value), l.state, l.text.iter().map(en).collect::<Vec<_>>().join(" "), l.action.is_some())
        };
        let none = String::new();
        // In order: told as it is, with nothing to open.
        let fine = of(Facts { ram_mts: Some(3600), ram_rated: Some(3600), ram_sticks: Some(2), power: Some("balanced"), battery: Some(false), cpu_max_pct: Some(100), lanes: Some(16), lanes_max: Some(16), ..Facts::default() });
        assert_eq!(said(&fine, LineKind::RamSpeed), ("3600 MT/s".into(), State::Ok, none.clone(), false));
        assert_eq!(said(&fine, LineKind::RamSticks), ("2".into(), State::Ok, none.clone(), false));
        assert_eq!(said(&fine, LineKind::Power), ("Not saving power".into(), State::Ok, none.clone(), false));
        // With the plan's name from Windows, that name; and it is not among what is sent.
        let named = Facts { power: Some("other"), power_name: Some("AMD Ryzen Balanced".into()), battery: Some(false), cpu_max_pct: Some(100), ..Facts::default() };
        assert!(!named.said().values().any(|v| v.as_str().is_some_and(|s| s.contains("Ryzen"))));
        assert_eq!(said(&of(named), LineKind::Power), ("AMD Ryzen Balanced".into(), State::Ok, none.clone(), false));
        assert_eq!(said(&fine, LineKind::Lanes), ("PCIe x16".into(), State::Ok, none.clone(), false));
        assert_eq!(fine.said()["advice"], serde_json::json!([]));

        // The memory: more than 200 MT/s under its rating, and a stick alone.
        let slow = of(Facts { ram_mts: Some(2133), ram_rated: Some(3200), ram_sticks: Some(1), ..Facts::default() });
        assert_eq!(said(&slow, LineKind::RamSpeed), ("2133 of 3200 MT/s".into(), State::Better, "Your memory runs slower than it can. Turning on XMP, EXPO or DOCP in the BIOS often helps.".into(), false));
        assert_eq!(said(&slow, LineKind::RamSticks), ("1".into(), State::Better, "A second stick of the same kind often makes games smoother.".into(), false));
        assert_eq!(slow.said()["advice"], serde_json::json!(["ram_speed", "ram_sticks"]));
        assert_eq!(line(&of(Facts { ram_mts: Some(3000), ram_rated: Some(3200), ..Facts::default() }), LineKind::RamSpeed).state, State::Ok, "200 under is no matter");
        assert_eq!(line(&of(Facts { ram_mts: Some(2133), ..Facts::default() }), LineKind::RamSpeed).state, State::Ok, "no rating known: not judged slow");
        // A Xeon: the speed is shown and not judged, as many cannot run it faster. A laptop's one stick the same.
        let xeon = with(|r| (r.facts, r.hw.cpu_name) = (Facts { ram_mts: Some(1866), ram_rated: Some(2400), ..Facts::default() }, Some("Intel(R) Xeon(R) CPU E5-2650 v2 @ 2.60GHz".into())));
        assert_eq!(said(&xeon, LineKind::RamSpeed), ("1866 of 2400 MT/s".into(), State::Told, none.clone(), false));
        assert_eq!(line(&of(Facts { ram_sticks: Some(1), laptop: Some(true), ..Facts::default() }), LineKind::RamSticks).state, State::Told);

        // Power: the saver plan, the battery, a processor held back; each with the way to Windows' page.
        let saying = "Your PC is saving power, which can slow the game down.";
        for (facts, value) in [
            (Facts { power: Some("saver"), battery: Some(false), cpu_max_pct: Some(100), ..Facts::default() }, "Power saver"),
            (Facts { power: Some("balanced"), battery: Some(true), cpu_max_pct: Some(100), ..Facts::default() }, "On battery"),
            (Facts { power: Some("other"), battery: Some(false), cpu_max_pct: Some(85), ..Facts::default() }, "Processor limited to 85%"),
        ] {
            let c = of(facts);
            assert_eq!(said(&c, LineKind::Power), (value.into(), State::Better, saying.into(), true));
            assert_eq!(line(&c, LineKind::Power).action, Some(Action::Setting(POWER_OPTIONS)));
            assert_eq!(c.said()["advice"], serde_json::json!(["power"]));
        }
        assert_eq!(line(&of(Facts { power: Some("other"), ..Facts::default() }), LineKind::Power).state, State::Ok, "a plan of the maker's own is no saving");

        // The slot: fewer lanes than the card can use, and under eight. The width alone.
        for (lanes, most, value, state) in [(4, 16, "PCIe x4 / x16", State::Better), (8, 16, "PCIe x8", State::Ok), (4, 4, "PCIe x4", State::Ok), (1, 8, "PCIe x1 / x8", State::Better)] {
            let c = of(Facts { lanes: Some(lanes), lanes_max: Some(most), ..Facts::default() });
            let text = if state == State::Better { texts::SLOT_SAYS.get(Lang::En) } else { "" };
            assert_eq!(said(&c, LineKind::Lanes), (value.into(), state, text.into(), false), "{lanes} of {most}");
            assert_eq!(c.said()["advice"], if state == State::Better { serde_json::json!(["lanes"]) } else { serde_json::json!([]) });
        }
        assert_eq!(line(&of(Facts { lanes: Some(4), lanes_max: Some(8), laptop: Some(true), ..Facts::default() }), LineKind::Lanes).state, State::Told);
        // None of them is a promise, and none keeps the game from starting or turns the light.
        let all = of(Facts { ram_mts: Some(2133), ram_rated: Some(3200), ram_sticks: Some(1), power: Some("saver"), battery: Some(true), cpu_max_pct: Some(50), lanes: Some(4), lanes_max: Some(16), ..Facts::default() });
        assert_eq!((light(Some(&all), &start()).color, all.needs_fixing()), (Color::Green, false));
        for kind in kinds {
            let l = line(&all, kind);
            assert!(l.state == State::Better && l.text.iter().all(|w| ["could", "often", "can ", "may "].iter().any(|soft| en(w).contains(soft))), "{kind:?}: {:?}", l.text);
        }
    }

    #[test]
    fn the_games_drive_is_judged_by_its_kind_and_room() {
        let of = |drive, free| with(|r| (r.drive, r.free) = (Some(drive), room(free)));
        let states = |c: &Check| [line(c, LineKind::DriveType).state, line(c, LineKind::FreeSpace).state];
        assert_eq!(states(&of(Drive::Nvme, 30.0)), [State::Ok, State::Better]);
        assert_eq!(states(&of(Drive::Nvme, 35.0)), [State::Ok, State::Ok]);
        assert_eq!(states(&of(Drive::Hdd, 34.9)), [State::Better, State::Better]);
        let full = of(Drive::Ssd, 9.99);
        assert_eq!((states(&full)[1], en(&line(&full, LineKind::FreeSpace).value).as_str()), (State::Fix, "9 GB free"));
        assert!(!line(&full, LineKind::FreeSpace).text.is_empty() && !line(&of(Drive::Hdd, 99.0), LineKind::DriveType).text.is_empty());
        // Without a folder it is no failing of Windows'.
        let none = with(|r| (r.game_dir, r.drive, r.lumegx_drive, r.free) = (String::new(), None, None, None));
        assert_eq!(en(&line(&none, LineKind::DriveType).value), "No game folder yet");
        assert!(!line(&none, LineKind::DriveType).opens());
        // LumeGX's own place is judged meanwhile: in order it is yellow and waits, with nothing to open; bad it is bad.
        let of = |drive, free| with(|r| (r.game_dir, r.drive, r.lumegx_drive, r.free) = (String::new(), None, Some(drive), room(free)));
        let c = of(Drive::Nvme, 212.4);
        // (The free space waits for nothing: what grows is not in the game's folder.)
        assert_eq!(states(&c), [State::Waiting, State::Ok]);
        assert!(!line(&c, LineKind::FreeSpace).why(Lang::En).contains("Waiting"));
        assert_eq!(en(&line(&none, LineKind::FreeSpace).value), en(&Line::unidentified(LineKind::FreeSpace, &texts::FREE_SPACE).value));
        for (kind, value) in [(LineKind::DriveType, "NVMe")] {
            let l = line(&c, kind);
            assert_eq!((en(&l.value).as_str(), l.opens()), (value, false));
            assert!(l.why(Lang::En).trim_start_matches('\u{2}').starts_with("Waiting for the game's location") && l.why(Lang::En).ends_with(kind.why().get(Lang::En)));
        }
        assert_eq!((c.done().1, &c.said()["advice"]), (with(|_| {}).done().1 - 1, &serde_json::json!([])));
        assert_eq!(states(&of(Drive::Hdd, 5.0)), [State::Better, State::Fix]);
        assert!(!line(&with(|_| {}), LineKind::DriveType).why(Lang::En).contains("Waiting"));
    }

    /// The pagefile and the free space are one matter: always one under the other, whichever is worse.
    #[test]
    fn the_pagefile_and_the_free_space_stay_together() {
        for small in [false, true] {
            for (folder, free) in [(true, room(212.4)), (true, room(20.0)), (true, room(1.0)), (true, None), (false, room(212.4)), (false, None)] {
                let c = with(|r| {
                    r.free = free.clone();
                    r.hw.driver = None;
                    if small {
                        r.page_file = Some(file(15.9, 2.0, &[]));
                    }
                    if !folder {
                        (r.game_dir, r.drive) = (String::new(), None);
                    }
                });
                let at = |kind| c.setup.iter().position(|l| l.kind == kind).unwrap();
                assert_eq!(at(LineKind::FreeSpace), at(LineKind::PageFile) + 1, "{small} {folder} {free:?}");
            }
        }
    }

    /// LumeGX's drive counts as the game's does: the slower of the two is the line's state.
    #[test]
    fn the_games_drive_and_lumegxs_are_judged_together() {
        let of = |game, lumegx| with(|r| (r.drive, r.lumegx_drive) = (game, lumegx));
        for (game, lumegx, says, state) in [
            (Some(Drive::Nvme), Some(Drive::Nvme), "NVMe", State::Ok),
            (Some(Drive::Nvme), Some(Drive::Ssd), "Game NVMe, LumeGX SSD", State::Ok),
            (Some(Drive::Nvme), Some(Drive::Hdd), "Game NVMe, LumeGX HDD", State::Better),
            (Some(Drive::Hdd), Some(Drive::Nvme), "Game HDD, LumeGX NVMe", State::Better),
            (Some(Drive::Hdd), Some(Drive::Hdd), "HDD", State::Better),
            (Some(Drive::Nvme), None, "NVMe", State::Ok),
        ] {
            let check = of(game, lumegx);
            let l = line(&check, LineKind::DriveType);
            assert_eq!((en(&l.value).as_str(), l.state, l.text.len()), (says, state, usize::from(state == State::Better)));
        }
        let check = of(Some(Drive::Nvme), Some(Drive::Hdd));
        assert!(en(&line(&check, LineKind::DriveType).text[0]).starts_with("LumeGX is on a hard drive"));
        assert_eq!(line(&of(None, Some(Drive::Nvme)), LineKind::DriveType).state, State::Unidentified);
    }

    /// 20 GB for the page file and 15 for shaders, each on the drive where it grows; the drive that lacks most is told of.
    #[test]
    fn the_free_space_is_that_where_something_grows() {
        let of = |places: &[(&str, f64, f64)]| Room::of(&places.iter().map(|(top, gb, want)| ((*top).to_owned(), *gb, *want)).collect::<Vec<_>>()).unwrap();
        let named = |on: Option<&str>, gb, want, cache_alone| Room { gb, on: on.map(str::to_owned), want, cache_alone };
        assert_eq!(limits::PAGE_FILE_GB + limits::CACHE_GB + limits::DRIVER_CACHE_GB, 35.0);
        // All on one drive: together, and it needs no name.
        assert_eq!(of(&[(r"C:\", 47.0, 10.0), (r"c:\", 47.0, 5.0), (r"C:\", 47.0, 20.0)]), named(None, 47.0, 35.0, false));
        // LumeGX on another drive.
        let two = |lumegx, windows| of(&[(r"D:\", lumegx, 10.0), (r"C:\", windows, 5.0), (r"C:\", windows, 20.0)]);
        assert_eq!(two(200.0, 18.0), named(Some("C:"), 18.0, 25.0, false));
        assert_eq!(two(6.0, 24.0), named(Some("D:"), 6.0, 10.0, true));
        assert_eq!(two(12.0, 26.0).state(), State::Ok);
        // A page file that is as large already wants no more; what is left is still judged.
        assert_eq!(of(&[(r"D:\", 50.0, 10.0), (r"C:\", 4.0, 5.0), (r"C:\", 4.0, 0.0)]).state(), State::Fix);
        assert_eq!(of(&[(r"D:\", 50.0, 10.0), (r"C:\", 6.0, 5.0), (r"C:\", 6.0, 0.0)]).state(), State::Ok);
        for (room, value, says) in [(two(200.0, 18.4), "18 GB free on C:", "Aim for at least 25 GB free."), (two(6.0, 90.0), "6 GB free on D:", "Free some space for it.")] {
            let c = with(|r| r.free = Some(room.clone()));
            let l = line(&c, LineKind::FreeSpace);
            assert_eq!(en(&l.value), value);
            assert!(en(&l.text[0]).ends_with(says), "{}", en(&l.text[0]));
        }
    }

    #[test]
    fn the_light_is_red_only_where_the_game_cannot_start() {
        let check = with(|_| {});
        let of = |change: fn(&mut Start)| {
            let mut s = start();
            change(&mut s);
            let l = light(Some(&check), &s);
            (l.color, l.reason, l.button)
        };
        use Button::{ChooseFolder, Play, Unavailable};
        assert_eq!(of(|_| {}), (Color::Green, Reason::Ready, Play));
        assert_eq!(of(|s| s.has_layer = false), (Color::Red, Reason::NoLayer, Button::UpdateCenter));
        assert_eq!(of(|s| (s.game, s.game_dir) = (GameExe::Missing, String::new())), (Color::Red, Reason::NoFolder, ChooseFolder));
        assert_eq!(of(|s| s.game = GameExe::Missing), (Color::Red, Reason::WrongFolder, ChooseFolder));
        assert_eq!(of(|s| s.game = GameExe::Cloud), (Color::Red, Reason::InCloud, Unavailable));
        assert_eq!(of(|s| s.game = GameExe::Empty(3)), (Color::Red, Reason::CutShort, Unavailable));
        assert_eq!(of(|s| s.has_agility = false), (Color::Red, Reason::NoAgility, Button::GetSdk));
        assert_eq!(of(|s| (s.has_agility, s.wine) = (false, true)), (Color::Yellow, Reason::AgilityOnWine, Play));
        assert_eq!(of(|s| s.running = Running::Stuck), (Color::Red, Reason::Stuck, Unavailable));
        assert_eq!(of(|s| s.running = Running::Yes), (Color::Green, Reason::Running, Button::Running));
        assert_eq!(of(|s| s.little_memory = true), (Color::Yellow, Reason::MemoryLeft, Play));
        assert_eq!(of(|s| s.mfg_missing = true), (Color::Yellow, Reason::Mfg, Play));

        let refused = |r: &mut Readings| (r.hw.card_refused, r.hw.driver) = (true, None);
        assert_eq!(light(Some(&with(refused)), &start()).reason, Reason::CardLacks);
        let old_driver = with(|r| (r.hw.card_refused, r.hw.driver) = (true, Some(Found::of(amd("21.5.2", ""), true))));
        assert_eq!(light(Some(&old_driver), &start()).reason, Reason::DriverTooOld);
        assert_eq!(light(Some(&old_driver), &start()).button, Unavailable);
        let old_card = with(|r| (r.hw.card_refused, r.hw.too_old) = (true, Some("Radeon RX 580 Series".into())));
        let told = light(Some(&old_card), &start());
        assert_eq!((told.reason, told.lead.map(|l| l.word().0[0])), (Reason::CardTooOld, Some("Read more")));
        // Refused for want of the SDK: that is what is told.
        assert_eq!(light(Some(&old_card), &Start { has_agility: false, ..start() }).reason, Reason::NoAgility);
    }

    #[test]
    fn the_light_is_yellow_where_it_starts_and_one_thing_is_worth_a_look() {
        let of = |change: fn(&mut Readings), start: &Start| {
            let l = light(Some(&with(change)), start);
            assert_eq!(l.button, Button::Play);
            (l.color, l.reason, l.lead)
        };
        let yellow = |reason, lead| (Color::Yellow, reason, Some(lead));
        let green = (Color::Green, Reason::Ready, None);
        let s = start();
        assert_eq!(of(|r| r.page_file = Some(file(15.9, 2.0, &[])), &s), yellow(Reason::PageFile, Lead::PcCheck(LineKind::PageFile)));
        // A driver the launcher tells of; not one a little under what is recommended, nor one never to be told of again.
        let old = yellow(Reason::OldDriver, Lead::PcCheck(LineKind::Driver));
        assert_eq!(of(|r| r.hw.driver = Some(Found::of(amd("24.3.1", ""), false)), &s), old);
        assert_eq!(of(|r| r.hw.driver = Some(Found::of(amd("26.9.1", ""), false)), &s), green);
        assert_eq!(of(|r| r.hw.driver = Some(Found::of(amd("24.3.1", ""), false)), &Start { driver_told: "24.3.1|never".into(), ..start() }), green);
        // An old driver the layer did not refuse still starts.
        assert_eq!(of(|r| r.hw.driver = Some(Found::of(amd("21.5.2", ""), false)), &s), old);
        assert_eq!(of(|r| r.free = room(3.0), &s), yellow(Reason::FreeSpace, Lead::PcCheck(LineKind::FreeSpace)));
        assert_eq!(of(|r| r.mixed = true, &s), yellow(Reason::Mixed, Lead::Fix));
        assert_eq!(of(|r| r.mixed = true, &Start { mixed_ok: true, ..start() }), green);
        assert_eq!(of(|r| r.textures_bad = true, &s), yellow(Reason::GameFiles, Lead::Files));
        assert_eq!(of(|r| r.files_bad = "ab".into(), &s), yellow(Reason::GameFiles, Lead::Files));
        let none = Start { no_upscaler: Some("FSR"), ..start() };
        assert_eq!(of(|_| {}, &none), yellow(Reason::Upscaler, Lead::Setting("upscaler")));
        assert_eq!(en(&light(Some(&with(|_| {})), &none).words), "Ready to play, without FSR");
        // Answered before, or read of another folder.
        assert_eq!(of(|r| r.files_bad = "ab".into(), &Start { files_seen: "ab".into(), ..start() }), green);
        // The game stopped for want of a file since that answer: PLAY asks again, and so says the light.
        assert_eq!(of(|r| r.files_bad = "ab".into(), &Start { files_seen: "ab".into(), files_stopped: true, ..start() }), yellow(Reason::GameFiles, Lead::Files));
        assert_eq!(of(|r| (r.textures_bad, r.free) = (true, room(3.0)), &Start { game_dir: r"E:\Other".into(), ..start() }), green);
        // An HDD or a drive getting full cannot be helped before every start.
        assert_eq!(of(|r| (r.drive, r.free) = (Some(Drive::Hdd), room(20.0)), &s), green);
        // Of several, the first.
        let several = with(|r| (r.page_file, r.free) = (Some(file(15.9, 2.0, &[])), room(3.0)));
        assert_eq!(en(&light(Some(&several), &s).words), "Ready, but the pagefile is small");
    }

    #[test]
    fn the_light_is_not_green_before_the_pc_was_read() {
        let l = light(None, &start());
        assert_eq!((l.color, l.reason, l.button), (Color::Gray, Reason::Checking, Button::Play));
        assert_eq!(light(None, &Start { has_layer: false, ..start() }).color, Color::Red);
        assert_eq!(en(&light(Some(&with(|_| {})), &start()).words), "Ready to play");
    }

    #[test]
    fn names_are_shortened_to_what_tells_them_apart() {
        for (name, short) in [
            ("AMD Radeon RX 5600 XT", "RX 5600 XT"),
            ("AMD Radeon(TM) RX 7900 XTX", "RX 7900 XTX"),
            ("NVIDIA GeForce RTX 4070 Ti SUPER", "RTX 4070 Ti SUPER"),
            ("Intel(R) Arc(TM) B580 Graphics", "Arc B580 Graphics"),
            ("AMD Radeon VII", "AMD Radeon VII"),
            ("AMD Ryzen 5 3600 6-Core Processor", "Ryzen 5 3600"),
            ("AMD Ryzen 7 7840HS w/ Radeon 780M Graphics", "Ryzen 7 7840HS"),
            ("Intel(R) Core(TM) i7-9700K CPU @ 3.60GHz", "Core i7-9700K"),
            ("12th Gen Intel(R) Core(TM) i5-12400F", "Core i5-12400F"),
            ("Intel(R) Core(TM) Ultra 7 265K", "Core Ultra 7 265K"),
        ] {
            assert_eq!(short_name(name), short);
        }
    }

    #[test]
    fn a_check_comes_from_a_thread_and_the_one_before_stays_till_then() {
        let root = Root { dir: std::path::PathBuf::new(), layer: None, packaged: false, alone: false, version: "0.0.0".into() };
        let mut checker = Checker::default();
        for _ in 0..2 {
            let (tx, rx) = channel();
            checker.start(&root, "", "", Some(fine().hw), move || tx.send(()).unwrap());
            assert!(checker.busy());
            rx.recv_timeout(std::time::Duration::from_secs(60)).unwrap();
            assert!(checker.poll() && !checker.busy() && !checker.poll());
            assert!(checker.check().is_some());
        }
    }

    /// This PC, printed: `cargo test ... -- --ignored --nocapture this_pc`. `PCCHECK_GAME` is the game folder and
    /// `PCCHECK_ROOT` the launcher's.
    #[test]
    #[ignore = "reads the PC it runs on"]
    fn this_pc_is_read() {
        let root = std::env::var("PCCHECK_ROOT").map_or_else(|_| Root::find(), |d| Root::at(std::path::Path::new(&d)));
        let game = std::env::var("PCCHECK_GAME").unwrap_or_else(|_| r"C:\".into());
        let began = std::time::Instant::now();
        let read = Readings::read(&root, &game, "", None);
        println!("{read:#?}\nread in {:?}\n", began.elapsed());
        for d in b'A'..=b'Z' {
            let top = format!("{}:\\", d as char);
            if let Some((free, _)) = system::room(&top) {
                println!("{top} {:?}, {free:.0} GB free", system::drive_of(&top));
            }
        }
        let c = Check::of(read);
        println!("\nYour PC: {:?} {}", c.rating, c.missing().map(|m| en(&m)).unwrap_or_default());
        for p in &c.parts {
            println!("  {:<22}{:<28}{:?}", p.kind.name().get(Lang::En), en(&p.value), p.rating);
        }
        println!("  {:<22}{} ({})", "Best fit", en(&c.fit_words()), c.fit.map(|f| en(&fit_says(f.by))).unwrap_or_default());
        println!("  {}", c.done_words().map(|w| en(&w)).unwrap_or_default());
        for l in c.setup.iter().chain(&c.optional) {
            println!("  {:<22}{:<28}{:?} {:?}\n      {}", en(&l.name), en(&l.value), l.state, l.action, l.text.iter().map(en).collect::<Vec<_>>().join(" | "));
        }
        println!("little memory left: {}", system::little_memory_left());
    }
}
