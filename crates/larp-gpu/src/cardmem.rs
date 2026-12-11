//! The card's memory as one budget for the whole layer: what the system
//! allows, what the layer aims to stay under, and what each pool may be
//! asked to give up for it.
//!
//! The system accounts a budget of the card's own memory to the process and
//! does not refuse what goes past it: it moves the excess to the PC's
//! memory, the card then reads it from there, and frames take seconds until
//! the device is removed (two release runs on a card with a budget of
//! 7.1 GB, as a Series S: 11.8 and 13.6 GB in use at the removal). Nothing
//! of the title's sizes itself by the host's card (its budgets are constants
//! by console), so the bound is the layer's to keep. `crate::hostmem` is
//! the account of what each pool holds; this module is what is done with it.
//!
//! **The figures.** The system's budget and use ([`figures`]) are asked once
//! a frame and held: every reader in a frame goes by the same figures, and
//! a copy made on a title thread costs no call into the system. The launch
//! may name a lower budget (`larp run --card-budget`, [`ask`]): for a
//! card other programs share, and for a run on a large card that is to
//! behave as a small one.
//!
//! **The target** is the budget less a margin ([`Figures::target`]): the
//! system's budget moves by hundreds of MB while a title runs, and what no
//! pool names (the runtime's and the driver's own) grows with it. The layer
//! aims to keep the use at or under the target.
//!
//! **The classes.** A pool is of one class ([`Class`]), which says what is
//! done with it when the use nears the target, in this order:
//! - a cache is dropped (the kept mip textures, `crate::mips` `Store::trim`;
//!   free space of the layer's heaps);
//! - what can be placed in the PC's memory instead is placed there
//!   ([`may_place`], asked when a copy is made);
//! - the title's own demand is left to the title, which bounds it by its
//!   stream budget: that budget stepped down while the world ran had the
//!   title retry refused loads tens of thousands of times a frame and shed
//!   slowly, so nothing here moves it; the player can ask for coarser
//!   streamed textures (the texture detail, [`ask_texture_drop`]), which the
//!   title then streams by its own level choice; on a card that stays full,
//!   or stalls near its budget (the layer waiting on it while the system
//!   pages its memory, [`NEAR`]), the layer takes a level off by itself, for
//!   the run ([`second`]);
//! - the rest is required and is never refused.
//!
//! What was given up is counted in every build and said with the account's
//! line ([`line`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::hostmem::Pool;

/// What may be done with a pool's memory when the use nears the target
/// (module comment), in the order it is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Class {
    /// Held to save work, made again from what the title or the layer still
    /// has: dropped first.
    Cache = 0,
    /// On the card for speed, with a variant in the PC's memory.
    Placeable,
    /// What the title streams, bounded by its own stream budget.
    TitleDemand,
    /// What the title's frame cannot do without.
    Required,
}

/// Every class, in [`Class`]'s order, with its name in the line.
pub(crate) const CLASSES: [(Class, &str); 4] = [
    (Class::Cache, "cache"),
    (Class::Placeable, "placeable"),
    (Class::TitleDemand, "the title's streaming"),
    (Class::Required, "required"),
];

/// The class of `pool`'s memory on the card. The streamed textures are two
/// classes in one pool: the kept ones are a cache, counted apart by the
/// caller (`crate::mips::kept_bytes`).
pub(crate) fn class(pool: Pool) -> Class {
    match pool {
        Pool::Streamed | Pool::Geometry => Class::TitleDemand,
        Pool::Copies | Pool::Bind => Class::Placeable,
        Pool::Textures
        | Pool::FedHeap
        | Pool::RayTracing
        | Pool::FrameGen
        | Pool::Sharpen
        | Pool::Upload
        | Pool::ReadBack
        | Pool::Diagnostics
        | Pool::AliasPool => Class::Required,
    }
}

/// The budget the launch asked for, in bytes; 0: the system's.
static ASKED: AtomicU64 = AtomicU64::new(0);

/// The launch names a budget of the card's memory (`larp run
/// --card-budget`), in bytes: it takes the place of the system's where it
/// is lower. Call before the title runs.
pub fn ask(budget: Option<u64>) {
    ASKED.store(budget.unwrap_or(0), Relaxed);
    if let Some(b) = budget {
        tracing::info!("card memory: budget {} MB (--card-budget); the lower of it and the system's holds", b >> 20);
    }
}

/// The card's memory as the layer goes by it, in bytes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Figures {
    /// The budget: the system's, or the launch's where that is lower.
    pub(crate) budget: u64,
    /// The system's own budget.
    pub(crate) system: u64,
    /// The card's own memory in use, by the system's count.
    pub(crate) used: u64,
}

impl Figures {
    /// What the layer aims to stay under: the budget less a sixteenth of
    /// it, at least [`MARGIN_LEAST`].
    pub(crate) fn target(&self) -> u64 {
        self.budget.saturating_sub((self.budget / 16).max(MARGIN_LEAST))
    }

    /// The free space the streamed textures' heaps are held at while the
    /// use is near the target (`crate::mips` `Store::trim`): what the
    /// textures of the next frames take with no heap made. A sixteenth of
    /// the budget, between [`RESERVE_LEAST`] and [`RESERVE_MOST`].
    pub(crate) fn reserve(&self) -> u64 {
        (self.budget / 16).clamp(RESERVE_LEAST, RESERVE_MOST)
    }
}

/// The least margin between the budget and the target.
const MARGIN_LEAST: u64 = 256 << 20;
/// The bounds of [`Figures::reserve`].
const RESERVE_LEAST: u64 = 256 << 20;
const RESERVE_MOST: u64 = 1 << 30;

/// How long figures are held when no frame begins (a load).
const HELD: Duration = Duration::from_millis(50);

/// The last look at the system: the frame and the time of it, what it
/// gave, and the bytes of the streamed textures' heaps then.
struct Look {
    frame: u64,
    at: Option<Instant>,
    figures: Option<Figures>,
    heaps: u64,
}

static LOOK: Mutex<Look> = Mutex::new(Look { frame: 0, at: None, figures: None, heaps: 0 });

/// The card's room under the target at the last look, with the count of
/// looks it is from, in one word ([`room`]): the count in the high 32 bits,
/// the room in the low 32 in [`ROOM_UNIT`]s, [`NO_FIGURES`] where the system
/// reports none. One word, so a reader never pairs one look's count with
/// another look's room: two words, however ordered, let a reader take the
/// count of one look and the room of the next. Before a look: count 0, no
/// figures.
static ROOM_LOOK: AtomicU64 = AtomicU64::new(NO_FIGURES as u64);
/// The room's unit in [`ROOM_LOOK`]: the pager's own (it counts its use in
/// 64 KiB). A room is rounded down to it, never up past what the look gave.
const ROOM_UNIT: u64 = 64 << 10;
const NO_FIGURES: u32 = u32::MAX;

/// A look that gave `room` (`None`: no figures), published in `word` in one
/// store with the next count of looks (wrapping at 32 bits; a count is only
/// compared with another for change).
fn publish_room(word: &AtomicU64, room: Option<u64>) {
    let units = room.map_or(NO_FIGURES, |r| (r / ROOM_UNIT).min(u64::from(NO_FIGURES - 1)) as u32);
    let _ = word.fetch_update(std::sync::atomic::Ordering::Release, Relaxed, |w| {
        Some(((w >> 32).wrapping_add(1) & 0xFFFF_FFFF) << 32 | u64::from(units))
    });
}

/// The count of looks and the room (`None`: no figures) in `word`, both of
/// one look ([`publish_room`]).
fn read_room(word: &AtomicU64) -> (u64, Option<u64>) {
    let w = word.load(std::sync::atomic::Ordering::Acquire);
    let units = w as u32;
    (w >> 32, (units != NO_FIGURES).then(|| u64::from(units) * ROOM_UNIT))
}

/// The card's room under the target as of the last look ([`ROOM_LOOK`]),
/// `None` where the system reports no figures, with the count of looks it
/// is from: without a look, for a caller under a lock of the title's, which
/// a look (this module's lock, the system's figures, the heaps' count)
/// must not be taken under (`crate::pager`'s loan). The room is the card's
/// free memory under the target past everything on it now, whoever's.
pub(crate) fn room() -> (u64, Option<u64>) {
    read_room(&ROOM_LOOK)
}

/// A look at the card that gave `room` (`None`: no figures), for tests.
#[cfg(test)]
pub(crate) fn set_room(room: Option<u64>) {
    publish_room(&ROOM_LOOK, room);
}


/// The figures of this frame and the streamed textures' heaps' bytes at the
/// look that gave them; the system is asked at the first call of a frame
/// (and after [`HELD`] where none begins). `None`: the system reports none.
fn look() -> (Option<Figures>, u64) {
    let frame = crate::frame::current();
    let mut l = LOOK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if l.at.is_some_and(|at| l.frame == frame && at.elapsed() < HELD) {
        return (l.figures, l.heaps);
    }
    let asked = ASKED.load(Relaxed);
    l.figures = crate::host::host().and_then(|h| h.video_memory()).map(|[system, used, ..]| Figures {
        budget: if asked == 0 { system } else { system.min(asked) },
        system,
        used,
    });
    l.heaps = crate::texheap::bytes().map_or(0, |[heaps, _]| heaps);
    publish_room(&ROOM_LOOK, l.figures.map(|f| f.target().saturating_sub(f.used)));
    PLACED_SINCE.store(0, Relaxed);
    (l.frame, l.at) = (frame, Some(Instant::now()));
    add(LOOKS, 1);
    if l.figures.is_some_and(|f| f.used > f.target()) {
        add(LOOKS_OVER, 1);
    }
    (l.figures, l.heaps)
}

/// The card's memory as the layer goes by it this frame; `None`: the
/// system reports no figures.
pub(crate) fn figures() -> Option<Figures> {
    look().0
}

/// The texture detail the player asked for (`larp_game` `settings.rs`
/// `Target::TextureDetail`): how many levels below the title's choice every
/// streamed texture is asked for, 0 to 2. The title's own band choice is
/// replaced whole by one that takes this many bands off its answer
/// (`apps/larp` `hooks.rs` `stream_band`); the title then drops the
/// levels through its own jobs and sets its own views. Textures loaded
/// whole with their resource have no bands and keep every level.
static TEXTURE_DROP: AtomicU64 = AtomicU64::new(0);

/// Whether the title's band choice is the layer's (`stream_band` placed).
static TEXTURE_DROP_PLACED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The player's texture detail: `levels` below the title's choice.
pub fn ask_texture_drop(levels: u32) {
    let levels = levels.min(MOST_TEXTURE_DROP);
    if TEXTURE_DROP.swap(u64::from(levels), Relaxed) != u64::from(levels) {
        tracing::info!("card memory: streamed textures {levels} levels below the title's choice");
    }
}

/// The most levels [`ask_texture_drop`] takes: the bands are four, and the
/// coarsest stays.
const MOST_TEXTURE_DROP: u32 = 2;

/// The levels below the title's choice, the player's and those the layer
/// took off by itself for a full card ([`second`]); read at every band the
/// title chooses.
pub fn texture_drop() -> u32 {
    ((TEXTURE_DROP.load(Relaxed) + AUTO_DROP.load(Relaxed)) as u32).min(MOST_TEXTURE_DROP)
}

/// The levels the layer took off by itself this run, past the player's
/// ([`second`]). Never given back in the run: the textures that come back
/// with a level fill the card again, and each change is streamed anew.
static AUTO_DROP: AtomicU64 = AtomicU64::new(0);

/// Whether the card is full now ([`Watch::full`]), for the panel.
static FULL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The use this far past the system's budget is a full card. The system
/// moves what is past its budget to the PC's memory, and how far past
/// decides the frame: on an RX 5700 XT of 8 GB (LumeGX-RDNA1 issue 2) 20 and
/// 37 MB past ran as under it (16 to 21 frames a second), 193 MB past ran at
/// 4 to 5 with 150 to 190 ms of the card's time a frame.
const FULL_PAST: u64 = 128 << 20;
/// The seconds in a row past it that make a full card: a load passes it for
/// a moment and comes back.
const FULL_SECONDS: u32 = 5;
/// The seconds a level taken off is given to show in the use, before
/// another is: the title drops the levels through its own jobs.
const SETTLE_SECONDS: u32 = 30;

/// A card that pages before its use is past the budget: the use this close to it, or past
/// it, with the layer waiting on the card [`STALL_WAIT_MS`] of a second. The system starts
/// to move memory near the budget, and the card then waits on the PC's memory. The user's
/// device removal of 2026-12-11 (RX 5700 XT, 13:11 local): the waits on the card were 0.0 ms
/// a frame for the whole session, then 32 to 39 ms a frame for 15 s with the use 75 to 123
/// MB under the budget (streamed textures 86 to 1,180 MB in two minutes), the use passed the
/// budget by 10 MB and the device was removed 6 s later, a full card never seen.
const NEAR: u64 = 160 << 20;
/// Milliseconds of a second the layer waited on the card that make a stalled second (the
/// user's stall: 32 to 39 ms a frame at 9 to 12 frames a second, 300 to 450 ms).
const STALL_WAIT_MS: u64 = 250;
/// Stalled seconds in a row that make a full card: a heavy scene that waits on the card for
/// a moment near the budget is not one.
const STALL_SECONDS: u32 = 2;

/// Whether a card that stalls near its budget counts as full ([`NEAR`];
/// `LARP_TEXTURE_AUTO_STALL`, on unless `0` / `off`).
fn stall_asked() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool(&ON, "LARP_TEXTURE_AUTO_STALL", "a card that stalls near its budget counts as full")
}

/// Microseconds the layer waited on the card since the last [`second`] (`crate::host`).
static WAITED_US: AtomicU64 = AtomicU64::new(0);

/// The layer waited `us` microseconds on the card (a submission's lists to finish).
pub(crate) fn waited_on_card(us: u64) {
    WAITED_US.fetch_add(us, Relaxed);
}

/// The watch on a full card, a step a second ([`Watch::step`]).
#[derive(Debug, Default)]
struct Watch {
    /// Seconds in a row the card stalled near its budget ([`NEAR`]).
    stalled: u32,
    /// Seconds in a row the use was [`FULL_PAST`] past the budget.
    past: u32,
    /// Seconds left of [`SETTLE_SECONDS`].
    settle: u32,
    /// Whether this full card was said with nothing left to take off; again
    /// once the use was back under the budget.
    said: bool,
}

/// What a second of the watch asks for.
#[derive(Debug, PartialEq, Eq)]
enum Act {
    Nothing,
    /// A level off the streamed textures.
    Drop,
    /// The card is full and there is nothing to take off: say it.
    Say,
}

impl Watch {
    /// Whether the card counts as full: past the budget by [`FULL_PAST`],
    /// or stalling near it ([`NEAR`]).
    fn full(&self) -> bool {
        self.past >= FULL_SECONDS || self.stalls()
    }

    /// Whether the card counts as full by its stalls alone.
    fn stalls(&self) -> bool {
        self.stalled >= STALL_SECONDS
    }

    /// A second with `used` of the system's `budget` in use and `waited_ms`
    /// of it the layer waited on the card (0 leaves stalls out); `may_drop`:
    /// a level can be taken off the streamed textures.
    fn step(&mut self, used: u64, budget: u64, waited_ms: u64, may_drop: bool) -> Act {
        self.settle = self.settle.saturating_sub(1);
        let stalling = used.saturating_add(NEAR) > budget && waited_ms >= STALL_WAIT_MS;
        self.stalled = if stalling { self.stalled.saturating_add(1) } else { 0 };
        if used <= budget.saturating_add(FULL_PAST) {
            self.past = 0;
            if used <= budget && !stalling {
                self.said = false;
            }
            if !self.stalls() {
                return Act::Nothing;
            }
        } else {
            self.past = self.past.saturating_add(1);
        }
        if !self.full() || self.settle > 0 {
            return Act::Nothing;
        }
        if may_drop {
            self.settle = SETTLE_SECONDS;
            self.said = false;
            return Act::Drop;
        }
        if std::mem::replace(&mut self.said, true) { Act::Nothing } else { Act::Say }
    }
}

static WATCH: Mutex<Watch> = Mutex::new(Watch { stalled: 0, past: 0, settle: 0, said: false });

/// Whether the layer takes levels off the streamed textures by itself on a
/// full card (`LARP_TEXTURE_AUTO`, on unless `0` / `off`).
fn auto_drop_asked() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool(&ON, "LARP_TEXTURE_AUTO", "a level off the streamed textures by itself on a full card")
}

/// Once a second (`crate::hostmem` `second`), with the system's count of the
/// card's own memory, `used` of `budget`: a card full for [`FULL_SECONDS`]
/// has a level taken off the streamed textures for the run, and another
/// [`SETTLE_SECONDS`] later while it stays full; with none left to take (or
/// `LARP_TEXTURE_AUTO=0`, or a build without the band choice) it is said
/// once, with what the player can lower. The system's own budget, not the
/// launch's (`--card-budget`): past that one nothing slows. A card that
/// stalls near its budget for [`STALL_SECONDS`] ([`NEAR`]) counts as full
/// too: it pages before the use shows it past the budget.
pub(crate) fn second(used: u64, budget: u64) {
    let may_drop = TEXTURE_DROP_PLACED.load(Relaxed) && texture_drop() < MOST_TEXTURE_DROP && auto_drop_asked();
    let waited_ms = WAITED_US.swap(0, Relaxed) / 1000;
    let waits = if stall_asked() { waited_ms } else { 0 };
    let (act, past, stalled) = {
        let mut w = WATCH.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let act = w.step(used, budget, waits, may_drop);
        FULL.store(w.full(), Relaxed);
        (act, w.past, (w.past < FULL_SECONDS && w.stalls()).then_some(w.stalled))
    };
    let mb = |b: u64| b >> 20;
    if let (Some(seconds), Act::Drop | Act::Say) = (stalled, &act) {
        tracing::warn!(
            "card memory: the card stalls near its budget, {} MB in use of {} MB with the layer waiting on it {waited_ms} ms \
             of the last second, for {seconds} s: the system pages the card's memory (LARP_TEXTURE_AUTO_STALL=0 leaves this \
             out)",
            mb(used),
            mb(budget),
        );
    }
    match act {
        Act::Nothing => {}
        Act::Drop => {
            AUTO_DROP.fetch_add(1, Relaxed);
            tracing::warn!(
                "card memory: full, {} MB in use of a budget of {} MB for {past} s: the system moves what is past the budget to \
                 the PC's memory and the card's frames take many times longer. Streamed textures are now {} levels below the \
                 title's choice, for this run (LARP_TEXTURE_AUTO=0 leaves them as set); a lower upscaler mode or texture \
                 detail in the settings keeps the card under its budget",
                mb(used),
                mb(budget),
                texture_drop(),
            );
        }
        Act::Say => tracing::warn!(
            "card memory: full, {} MB in use of a budget of {} MB for {past} s: the system moves what is past the budget to the \
             PC's memory and the card's frames take many times longer. Nothing is taken off by the layer ({}); a lower \
             upscaler mode, output resolution or texture detail takes less of the card",
            mb(used),
            mb(budget),
            if !TEXTURE_DROP_PLACED.load(Relaxed) {
                "the texture detail does nothing on this build"
            } else if texture_drop() >= MOST_TEXTURE_DROP {
                "the streamed textures are at their coarsest"
            } else {
                "LARP_TEXTURE_AUTO=0"
            },
        ),
    }
}

/// For the panel: the levels the layer took off by itself this run, and
/// whether the card is full now.
pub(crate) fn full_card() -> (u32, bool) {
    (AUTO_DROP.load(Relaxed) as u32, FULL.load(Relaxed))
}

/// The title's band choice is the layer's: [`ask_texture_drop`] reaches it.
pub fn texture_drop_placed() {
    TEXTURE_DROP_PLACED.store(true, Relaxed);
}

/// The texture detail's line for the menu: empty when it takes effect.
pub fn texture_drop_status() -> String {
    if TEXTURE_DROP_PLACED.load(Relaxed) {
        match AUTO_DROP.load(Relaxed) {
            0 => String::new(),
            _ => larp_core::i18n::format("status.texture_drop_auto", &[&texture_drop()]),
        }
    } else {
        larp_core::i18n::text("status.texture_drop_inactive").to_owned()
    }
}

/// Whether the streamed textures' heaps may grow by `bytes`: the use, with
/// what those heaps grew by since the frame's look, stays at or under the
/// target. With no figures, they may.
pub(crate) fn may_grow(bytes: u64) -> bool {
    let (Some(f), at_look) = look() else { return true };
    let grown = crate::texheap::bytes().map_or(0, |[heaps, _]| heaps.saturating_sub(at_look));
    f.used + grown + bytes <= f.target()
}

/// Whether a copy of title memory of `bytes` may be made in the card's
/// memory instead of the PC's (`crate::shadow`): with it the use stays
/// under four fifths of the budget. Copies are made as the world loads,
/// before its textures and targets are on the card: the fifth is theirs.
/// With no figures, it may. What was allowed since the frame's look is
/// counted with the use: a load makes many copies between two looks.
pub(crate) fn may_place(bytes: u64) -> bool {
    let Some(f) = figures() else { return true };
    reserve_placement(&PLACED_SINCE, f.used, f.budget / 10 * 8, bytes)
}

fn reserve_placement(placed: &AtomicU64, used: u64, limit: u64, bytes: u64) -> bool {
    placed.fetch_update(Relaxed, Relaxed, |current| {
        let next = current.checked_add(bytes)?;
        (next <= limit.checked_sub(used)?).then_some(next)
    }).is_ok()
}

/// Whether the host copies of the title's alias pool share memory as the
/// title's resources share pages (`crate::poolheap`): on a card whose
/// budget is under [`SHARE_UNDER`]. Sharing saves memory and nothing else,
/// so a card with room keeps a host copy of its own for each resource.
/// `LARP_ALIAS_SHARE=1` or `0` says it for the run, whatever the card.
pub(crate) fn share_pool() -> bool {
    static ASKED: std::sync::LazyLock<Option<bool>> =
        std::sync::LazyLock::new(|| match std::env::var("LARP_ALIAS_SHARE").as_deref() {
            Ok("1") => Some(true),
            Ok("0") => Some(false),
            _ => None,
        });
    // By the first figures there are, and then for the run: the budget
    // moves while the title runs, and a pool laid out is not taken apart.
    static BY_BUDGET: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    ASKED.unwrap_or_else(|| match BY_BUDGET.get() {
        Some(&share) => share,
        None => figures().is_some_and(|f| *BY_BUDGET.get_or_init(|| f.budget < SHARE_UNDER)),
    })
}

/// The budget under which the alias pool's host copies share memory
/// ([`share_pool`]): as a Series S, with a host copy each, the layer held
/// 9.4 to 9.7 GB on the card. (The system's budget is under the card's
/// size: a card of 10 GB has about 9.)
const SHARE_UNDER: u64 = 10 << 30;

/// The bytes [`may_place`] allowed since the last look at the system.
static PLACED_SINCE: AtomicU64 = AtomicU64::new(0);

// What was given up and what went past the target, since the last line.
const LOOKS: usize = 0;
const LOOKS_OVER: usize = 1;
/// Kept textures dropped for the target, and their bytes.
pub(crate) const KEPT_DROPPED: usize = 2;
pub(crate) const KEPT_DROPPED_BYTES: usize = 3;
/// Textures placed in a heap made past the target (no room in the heaps
/// there were), and textures larger than a heap, given one of their own.
pub(crate) const PAST_TARGET: usize = 4;
pub(crate) const OWN_HEAP: usize = 5;
/// Streamed textures placed; those of them placed on 4 KiB, and the bytes
/// that took less than the default alignment would have
/// (`crate::texheap`).
pub(crate) const PLACED: usize = 6;
pub(crate) const PLACED_SMALL: usize = 7;
pub(crate) const PLACED_SMALL_SAVED: usize = 8;
const COUNTS: usize = 9;

static COUNT: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

/// Counts `n` of `what` (one of the constants above).
pub(crate) fn add(what: usize, n: u64) {
    COUNT[what].fetch_add(n, Relaxed);
}

/// The budget's part of the account's line (`crate::hostmem` `line`), with
/// `kept` bytes of kept textures and the account `a`; the counts are since
/// the last call.
pub(crate) fn line(a: &crate::hostmem::Account, kept: u64) -> String {
    let c: [u64; COUNTS] = std::array::from_fn(|i| COUNT[i].swap(0, Relaxed));
    let mb = |b: u64| b >> 20;
    let Some(f) = figures() else {
        return "; the card's budget: the system reports no figures, so nothing is bounded".to_owned();
    };
    let mut by = [0u64; CLASSES.len()];
    for (pool, bytes) in a.largest(crate::hostmem::Place::Card) {
        by[class(pool) as usize] += bytes;
    }
    // The kept textures are the streamed pool's cache; the heaps' free
    // space is nobody's.
    let kept = kept.min(by[Class::TitleDemand as usize]);
    by[Class::TitleDemand as usize] -= kept;
    by[Class::Cache as usize] += kept + a.free[crate::hostmem::Place::Card as usize];
    let named: u64 = by.iter().sum();
    by[Class::Required as usize] += f.used.saturating_sub(named);
    let classes = CLASSES.iter().map(|&(class, name)| format!("{name} {}", mb(by[class as usize]))).collect::<Vec<_>>().join(", ");
    let heaps = crate::texheap::blocks().map_or(String::new(), |[blocks, pooled, all]| {
        format!(
            "; the streamed textures' heaps: {blocks} of {} MB, {} MB in heaps of one texture",
            mb(crate::texheap::BLOCK),
            mb(all.saturating_sub(pooled))
        )
    });
    format!(
        "; the card's budget: target {} of a budget of {}{}, the use {} it by {}; by class: {classes} (what no pool names \
         is with the required){heaps}; since the last line: {} of {} looks over the target, {} kept textures dropped for \
         it ({} MB), {} textures placed in a heap made past it, {} given a heap of their own; of {} streamed textures \
         placed {} on 4 KiB, {} MB less than at 64 KiB",
        mb(f.target()),
        mb(f.budget),
        if f.budget < f.system { " (--card-budget)" } else { "" },
        if f.used > f.target() { "over" } else { "under" },
        mb(f.used.abs_diff(f.target())),
        c[LOOKS_OVER],
        c[LOOKS],
        c[KEPT_DROPPED],
        mb(c[KEPT_DROPPED_BYTES]),
        c[PAST_TARGET],
        c[OWN_HEAP],
        c[PLACED],
        c[PLACED_SMALL],
        mb(c[PLACED_SMALL_SAVED]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn a_look_is_read_with_its_own_room() {
        let word = AtomicU64::new(NO_FIGURES as u64);
        assert_eq!(read_room(&word), (0, None));
        publish_room(&word, Some(300 << 20));
        assert_eq!(read_room(&word), (1, Some(300 << 20)));
        // Rounded down to the pager's 64 KiB, never up past what was seen.
        publish_room(&word, Some((1 << 20) + 1));
        assert_eq!(read_room(&word), (2, Some(1 << 20)));
        publish_room(&word, None);
        assert_eq!(read_room(&word), (3, None));
        // More room than the word holds: the most it holds, still a room.
        publish_room(&word, Some(u64::MAX));
        assert_eq!(read_room(&word), (4, Some(u64::from(NO_FIGURES - 1) * ROOM_UNIT)));
        // The count wraps at 32 bits.
        word.store((0xFFFF_FFFF << 32) | u64::from(NO_FIGURES), Relaxed);
        publish_room(&word, Some(ROOM_UNIT));
        assert_eq!(read_room(&word), (0, Some(ROOM_UNIT)));
    }

    /// The room of the look with `count`, for the race test: a function of
    /// the count, so a read that pairs one look's count with another's room
    /// shows.
    fn room_of(count: u64) -> u64 {
        (count % 4093 + 1) * ROOM_UNIT
    }

    /// Review on #2203: a reader must never take one look's count with
    /// another look's room. A writer publishes looks whose room is a
    /// function of their count while readers on other threads check every
    /// read against it; one word leaves no state between a look's room and
    /// its count for a reader to fall into.
    #[test]
    fn a_reader_never_pairs_one_looks_count_with_anothers_room() {
        static WORD: AtomicU64 = AtomicU64::new(NO_FIGURES as u64);
        static DONE: AtomicBool = AtomicBool::new(false);
        let readers: Vec<_> = (0..3)
            .map(|_| {
                std::thread::spawn(|| {
                    let (mut reads, mut last) = (0u64, 0u64);
                    while !DONE.load(Relaxed) {
                        let (count, room) = read_room(&WORD);
                        if count == 0 {
                            assert_eq!(room, None, "before the first look");
                        } else {
                            assert_eq!(room, Some(room_of(count)), "look {count} read with another look's room");
                        }
                        assert!(count >= last, "a look read before one already read");
                        last = count;
                        reads += 1;
                    }
                    reads
                })
            })
            .collect();
        for count in 1..=200_000 {
            publish_room(&WORD, Some(room_of(count)));
        }
        DONE.store(true, Relaxed);
        let reads: u64 = readers.into_iter().map(|r| r.join().expect("a reader held")).sum();
        assert!(reads > 0);
        assert_eq!(read_room(&WORD), (200_000, Some(room_of(200_000))));
    }
}

#[cfg(test)]
mod full_card_tests {
    use super::*;

    const BUDGET: u64 = 6803 << 20;

    /// `seconds` steps at `past` MB past the budget; the acts that were not
    /// [`Act::Nothing`], with the second of each.
    fn run(w: &mut Watch, seconds: u32, past: i64, may_drop: bool) -> Vec<(u32, Act)> {
        waiting(w, seconds, past, 0, may_drop)
    }

    /// [`run`] with the layer waiting `waited_ms` of each second on the card.
    fn waiting(w: &mut Watch, seconds: u32, past: i64, waited_ms: u64, may_drop: bool) -> Vec<(u32, Act)> {
        let used = (BUDGET as i64 + past * (1 << 20)) as u64;
        (1..=seconds)
            .map(|s| (s, w.step(used, BUDGET, waited_ms, may_drop)))
            .filter(|(_, a)| *a != Act::Nothing)
            .collect()
    }

    #[test]
    fn a_little_past_the_budget_is_not_a_full_card() {
        // Issue 2's FSR performance and balanced runs: 37 and 20 MB past.
        let mut w = Watch::default();
        assert_eq!(run(&mut w, 600, 37, true), []);
        assert!(!w.full());
    }

    #[test]
    fn a_full_card_drops_a_level_and_waits_for_it_to_show() {
        // Issue 2's FSR quality run: 193 MB past.
        let mut w = Watch::default();
        assert_eq!(run(&mut w, 70, 193, true), [(5, Act::Drop), (35, Act::Drop), (65, Act::Drop)]);
        assert!(w.full());
    }

    #[test]
    fn a_load_that_passes_the_budget_for_a_moment_drops_nothing() {
        let mut w = Watch::default();
        for _ in 0..20 {
            assert_eq!(run(&mut w, 4, 400, true), []);
            assert_eq!(run(&mut w, 1, -100, true), []);
        }
    }

    #[test]
    fn with_nothing_to_drop_it_is_said_once_until_the_card_was_under_its_budget() {
        let mut w = Watch::default();
        assert_eq!(run(&mut w, 120, 193, false), [(5, Act::Say)]);
        // Between the budget and the margin: not full, the same full card.
        assert_eq!(run(&mut w, 10, 50, false), []);
        assert_eq!(run(&mut w, 60, 193, false), []);
        assert_eq!(run(&mut w, 1, -1, false), []);
        assert_eq!(run(&mut w, 60, 193, false), [(5, Act::Say)]);
    }

    #[test]
    fn the_last_level_dropped_is_followed_by_the_word_once() {
        let mut w = Watch::default();
        assert_eq!(run(&mut w, 5, 193, true), [(5, Act::Drop)]);
        // Still full after the level had its time, none left.
        assert_eq!(run(&mut w, 120, 193, false), [(30, Act::Say)]);
    }

    #[test]
    fn the_users_stall_of_2026_12_11_drops_a_level_before_the_removal() {
        // Waits of 0 ms with the use 300 MB under the budget, then 32 to 39 ms a frame at
        // 9 to 12 frames a second (about 350 ms a second) 123 to 75 MB under it.
        let mut w = Watch::default();
        assert_eq!(waiting(&mut w, 60, -300, 0, true), []);
        assert_eq!(waiting(&mut w, 1, -123, 350, true), []);
        assert_eq!(waiting(&mut w, 1, -110, 380, true), [(1, Act::Drop)]);
        assert!(w.full());
        // The level is given its time before another.
        assert_eq!(waiting(&mut w, 29, -75, 350, true), []);
        assert_eq!(waiting(&mut w, 1, -75, 350, true), [(1, Act::Drop)]);
    }

    #[test]
    fn waits_far_from_the_budget_drop_nothing() {
        // A scene that waits on the card with room to spare is the card's work, not paging.
        let mut w = Watch::default();
        assert_eq!(waiting(&mut w, 600, -400, 900, true), []);
        assert!(!w.full());
    }

    #[test]
    fn a_moment_of_waiting_near_the_budget_drops_nothing() {
        let mut w = Watch::default();
        for _ in 0..50 {
            assert_eq!(waiting(&mut w, 1, -50, 400, true), []);
            assert_eq!(waiting(&mut w, 1, -50, 100, true), []);
        }
        assert!(!w.full());
    }

    #[test]
    fn short_waits_near_the_budget_drop_nothing() {
        // Issue 2's runs a little past the budget ran well: their waits stay under a stall's.
        let mut w = Watch::default();
        assert_eq!(waiting(&mut w, 600, 37, 120, true), []);
    }

    #[test]
    fn a_stall_with_nothing_to_drop_is_said_once_until_it_ends() {
        let mut w = Watch::default();
        assert_eq!(waiting(&mut w, 30, -60, 400, false), [(2, Act::Say)]);
        // Waits end, the use stays under the budget: said again at the next stall.
        assert_eq!(waiting(&mut w, 1, -60, 0, false), []);
        assert_eq!(waiting(&mut w, 30, -60, 400, false), [(2, Act::Say)]);
    }
}

#[cfg(test)]
mod placement_budget_tests {
    use super::*;

    #[test]
    fn only_one_racing_request_can_take_the_last_bytes() {
        let placed = AtomicU64::new(0);
        let barrier = std::sync::Barrier::new(8);
        let winners = std::thread::scope(|s| {
            let workers: Vec<_> = (0..8).map(|_| s.spawn(|| {
                barrier.wait();
                reserve_placement(&placed, 16, 24, 8)
            })).collect();
            workers.into_iter().map(|w| usize::from(w.join().unwrap())).sum::<usize>()
        });
        assert_eq!(winners, 1);
        assert_eq!(placed.load(Relaxed), 8);
        assert!(!reserve_placement(&placed, 25, 24, 0));
        assert!(!reserve_placement(&placed, 0, u64::MAX, u64::MAX));
        assert_eq!(placed.load(Relaxed), 8);
    }
}
