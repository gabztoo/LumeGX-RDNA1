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
//!   pages its memory, [`NEAR`]), the layer takes a level off by itself, and
//!   gives it back once there is room for it ([`second`]);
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

/// Under this budget of the card's memory the layer takes a card for a small
/// one (`crate::heaps`' card heaps, [`reserve_second`]): the 4 to 8 GB cards
/// and a 10 GB card, whose budget is about 9 GiB; not 12 GB and larger.
pub(crate) const SMALL_CARD: u64 = 10 << 30;

/// The size of card the layer's own stores are cut to, for the ones smaller than an 8 GB card
/// needs ([`card_size`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum CardSize {
    /// Under 5 GiB: the 4 GB cards.
    Gb4,
    /// Under 7 GiB: the 6 GB cards.
    Gb6,
    /// Under [`SMALL_CARD`]: the 8 GB cards.
    Gb8,
    /// The rest, a card whose memory is the PC's, and one not known.
    Larger,
}

/// [`CardSize`] of this host's card, told once. By the card's own memory, not the system's budget
/// at the start: other programs lower that, and a 6 GB card starts within a few hundred MB of the
/// next size down.
pub(crate) fn card_size() -> CardSize {
    static SIZE: std::sync::OnceLock<CardSize> = std::sync::OnceLock::new();
    if let Some(&size) = SIZE.get() {
        return size;
    }
    let Some(host) = crate::host::host() else { return CardSize::Larger };
    *SIZE.get_or_init(|| {
        size_of(host.caps.dedicated_memory, HELD_AT_START.load(Relaxed), ASKED.load(Relaxed), host.caps.uma)
    })
}

/// Whether the card is known to have less than 7 GiB of its own: what the menu says of such cards.
/// Not before the device is made, nor for a card whose memory is the PC's or not known. By the card alone,
/// not as [`card_size`], which a launch's lower budget makes smaller.
pub fn under_7_gb() -> bool {
    // (Asked first: the host is made by then.)
    let mb = crate::caps::card_memory_mb();
    mb != 0 && crate::host::host().is_some_and(|h| small_own(mb, h.caps.uma))
}

/// Whether `mb` of a card's own are under 7 GiB (0: not known); `uma`: they are the PC's.
fn small_own(mb: u64, uma: bool) -> bool {
    !uma && (1..7 << 10).contains(&mb)
}

/// [`card_size`] of a card of `dedicated` bytes (0: not known), less what a test holds of it
/// (`held`), or of the launch's budget `asked` (0: none) where that is lower.
fn size_of(dedicated: u64, held: u64, asked: u64, uma: bool) -> CardSize {
    let own = if dedicated == 0 { 0 } else { dedicated.saturating_sub(held).max(1) };
    match budget_of(own, asked) {
        _ if uma => CardSize::Larger,
        0 => CardSize::Larger,
        b if b < 5 << 30 => CardSize::Gb4,
        b if b < 7 << 30 => CardSize::Gb6,
        b if b < SMALL_CARD => CardSize::Gb8,
        _ => CardSize::Larger,
    }
}

/// The layer's budget of the card's memory from the system's `system` (0:
/// not known): the launch's (`--card-budget`, [`ask`]) where it is lower or
/// the system's is not known.
pub(crate) fn layer_budget(system: u64) -> u64 {
    budget_of(system, ASKED.load(Relaxed))
}

/// Bytes of the card held for a test ([`hold_for_test`]); `Caps::read` takes them off too.
use crate::caps::HELD_BYTES;
/// As [`HELD_BYTES`] at the start: what the card's size goes by for the run, also once they are given back.
static HELD_AT_START: AtomicU64 = AtomicU64::new(0);

/// The system's budget and use without what a test holds of the card.
pub(crate) fn without_held([budget, used]: [u64; 2]) -> [u64; 2] {
    let held = HELD_BYTES.load(Relaxed);
    [budget.saturating_sub(held), used.saturating_sub(held)]
}

/// `LARP_TEST_CARD_HELD` (MB), for tests of a smaller card, or of one other
/// programs use: that much of the card's memory held for the run at the
/// highest residency priority, and taken off the budget and the use the
/// layer goes by. Once, with the host's device made. What it holds counts
/// against the PC's commit limit too. `<MB>,<seconds>` gives it back so long
/// after the device was made; the card's size stays the smaller one.
pub(crate) fn hold_for_test(device: &windows::Win32::Graphics::Direct3D12::ID3D12Device) {
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::core::Interface;
    let Some((mb, seconds)) = std::env::var("LARP_TEST_CARD_HELD").ok().and_then(|v| held_for(&v)) else {
        return;
    };
    const PART: u64 = 256;
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: PART << 20,
        Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    };
    let mut heaps = Vec::new();
    for _ in 0..mb.div_ceil(PART) {
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: plain creation on a live device; one live pageable and one
        // priority for it.
        unsafe {
            if device.CreateHeap(&desc, &mut heap).is_err() {
                break;
            }
            let Some(heap) = heap else { break };
            if let (Ok(device), Ok(pageable)) = (device.cast::<ID3D12Device1>(), heap.cast::<ID3D12Pageable>()) {
                let _ = device.SetResidencyPriority(1, [Some(pageable)].as_ptr(), [D3D12_RESIDENCY_PRIORITY_MAXIMUM].as_ptr());
            }
            heaps.push(heap);
        }
    }
    let held = heaps.len() as u64 * PART;
    HELD_BYTES.store(held << 20, Relaxed);
    HELD_AT_START.store(held << 20, Relaxed);
    tracing::warn!(seconds, "test: {held} MB of the card's memory held");
    let Some(seconds) = seconds else {
        // For the run.
        std::mem::forget(heaps);
        return;
    };
    let give_back = move || {
        std::thread::sleep(Duration::from_secs(seconds));
        // (Nothing was ever placed in them, so no list of the card's names them.
        // First out of the count: the other way round, the card would seem emptier than it is for a moment.)
        HELD_BYTES.store(0, Relaxed);
        drop(heaps);
        tracing::warn!("test: the {held} MB of the card's memory given back");
    };
    if let Err(e) = std::thread::Builder::new().name("test: card held".into()).spawn(give_back) {
        // (The closure went, and the heaps with it.)
        HELD_BYTES.store(0, Relaxed);
        tracing::warn!("test: no thread to give the card's memory back ({e}): not held");
    }
}

/// `LARP_TEST_CARD_HELD`: the MB, and after a comma the seconds until they are given back (none: held for the run).
fn held_for(v: &str) -> Option<(u64, Option<u64>)> {
    match v.split_once(',') {
        Some((mb, s)) => Some((mb.trim().parse().ok()?, Some(s.trim().parse().ok()?))),
        None => Some((v.trim().parse().ok()?, None)),
    }
}

/// The lower of the system's budget `system` and the launch's `asked`, 0 being neither.
fn budget_of(system: u64, asked: u64) -> u64 {
    if asked != 0 && (system == 0 || asked < system) { asked } else { system }
}

/// Whether the card's memory is reserved for the process ([`reserve_second`]) with
/// `LARP_VRAM_RESERVE` `switch`, on a host whose card memory is the PC's (`uma`: never) and
/// with the layer's budget at the start `budget` (0: not known): `auto` on a small card
/// ([`SMALL_CARD`]), `1` on any card of its own memory, `0` never (as before).
fn reserve_for(switch: crate::caps::Switch, uma: bool, budget: u64) -> bool {
    use crate::caps::Switch;
    match switch {
        _ if uma => false,
        Switch::Off => false,
        Switch::On => true,
        Switch::Auto => budget != 0 && budget < SMALL_CARD,
    }
}

/// Whether the streamed textures' heaps are compacted while the card is short of memory
/// (`crate::mips::compact`) with `LARP_TEXHEAP_COMPACT` `switch`: `auto` on a small card
/// ([`SMALL_CARD`]; `budget`: the layer's at the start, 0 not known), `1` on any card of its own
/// memory, `0` never. Not where the card's memory is the PC's (`uma`), as for the reservation.
fn compact_for(switch: crate::caps::Switch, uma: bool, budget: u64) -> bool {
    reserve_for(switch, uma, budget)
}

/// [`compact_for`] on this host, said once by its caller's one ask.
pub(crate) fn compacts(host: &crate::host::Host) -> bool {
    let budget = layer_budget(host.caps.local_budget);
    let switch = crate::caps::Switch::from_env_or("LARP_TEXHEAP_COMPACT", crate::caps::Switch::Auto);
    let on = compact_for(switch, host.caps.uma, budget);
    crate::caps::said(
        "the streamed textures' heaps compacted while the card is short of memory (LARP_TEXHEAP_COMPACT)",
        "LARP_TEXHEAP_COMPACT",
        on,
        &if host.caps.uma {
            "the card's memory is the PC's".to_owned()
        } else {
            format!(
                "a budget of {} MB, {} {} MB",
                budget >> 20,
                if budget != 0 && budget < SMALL_CARD { "under" } else { "not under" },
                SMALL_CARD >> 20
            )
        },
    );
    on
}

/// A card of under 7 GiB of its own memory: what `auto` of the switches that save card memory at some
/// cost goes by. Not by the budget: that of an 8 GB card falls under 7 in play.
fn small_size(size: CardSize) -> bool {
    matches!(size, CardSize::Gb4 | CardSize::Gb6)
}

/// Whether the streamed textures' heaps are kept less full of free space (`crate::texheap::lean`) with
/// `LARP_TEXHEAP_LEAN` `switch` on a card of `size`: `auto` on one under 7 GiB of its own memory, `1` on
/// any, `0` never. Only where the heaps are compacted at all (`compacts`, `LARP_TEXHEAP_COMPACT`).
fn lean_for(switch: crate::caps::Switch, compacts: bool, size: CardSize) -> bool {
    use crate::caps::Switch;
    compacts
        && match switch {
            Switch::Off => false,
            Switch::On => true,
            Switch::Auto => small_size(size),
        }
}

/// [`lean_for`] on this host: off unless asked for. Said by its caller's one ask.
pub(crate) fn lean(host: &crate::host::Host) -> bool {
    use crate::caps::Switch;
    let compact = Switch::from_env_or("LARP_TEXHEAP_COMPACT", Switch::Auto);
    let compacts = compact_for(compact, host.caps.uma, layer_budget(host.caps.local_budget));
    // (As at `card_size`, from the host given.)
    let size = size_of(host.caps.dedicated_memory, HELD_AT_START.load(Relaxed), ASKED.load(Relaxed), host.caps.uma);
    let on = lean_for(Switch::from_env_or("LARP_TEXHEAP_LEAN", Switch::Off), compacts, size);
    crate::caps::said(
        "less free space kept in the streamed textures' heaps past the card's budget (LARP_TEXHEAP_LEAN)",
        "LARP_TEXHEAP_LEAN",
        on,
        "off unless asked for; auto: a card under 7 GB, with LARP_TEXHEAP_COMPACT",
    );
    on
}

/// Whether the card is short of memory now: its use with the free space the streamed textures'
/// heaps are to have ([`Figures::reserve`]) is past the target, where `crate::mips` drops kept
/// textures too. No with no figures.
pub(crate) fn short() -> bool {
    figures().is_some_and(|f| short_by(&f))
}

/// The card's use is past the budget itself: the system keeps the excess in the PC's memory.
pub(crate) fn over() -> bool {
    figures().is_some_and(|f| f.budget != 0 && f.used > f.budget)
}

fn short_by(f: &Figures) -> bool {
    f.used.saturating_add(f.reserve()) > f.target()
}

/// What to reserve: the layer's `budget`, at most what the system says can still be reserved
/// (`available`) or holds for the process already (`current`, ours to keep: should the system
/// count what can be reserved net of it, the next look does not take it down).
fn reserve_target(available: u64, current: u64, budget: u64) -> u64 {
    available.max(current).min(budget)
}

/// A change of the reservation's target this large, or the system holding this much less than
/// it, sets it again ([`reserve_due`]): the budget moves by tens of MB a second while the title
/// streams, and a set is a call into the system's video memory manager.
const RESERVE_STEP: u64 = 64 << 20;
/// Refusals in a row after which the reservation is not asked again.
const RESERVE_TRIES: u32 = 3;

/// Whether the reservation is set again for `target`: none set yet (`set`), the target moved by
/// [`RESERVE_STEP`] since it was set, or the system holds that much less (`current`). A target
/// of 0 (nothing can be reserved) leaves what is held.
fn reserve_due(target: u64, set: Option<u64>, current: u64) -> bool {
    target != 0 && set.is_none_or(|s| s.abs_diff(target) >= RESERVE_STEP || current.saturating_add(RESERVE_STEP) <= target)
}

/// The reservation's state: whether it is made (`None` until the first look), what was last
/// set, refusals in a row.
struct Reservation {
    on: Option<bool>,
    set: Option<u64>,
    refused: u32,
}

static RESERVATION: Mutex<Reservation> = Mutex::new(Reservation { on: None, set: None, refused: 0 });

/// Once a second (`crate::hostmem` `second`), with the system's figures of the card's own memory
/// for the process, `own` (budget, use, can still be reserved, reserved): on a small card the
/// layer's budget is reserved as the process's own (`IDXGIAdapter3::SetVideoMemoryReservation`).
/// The system's budget for the process does not go under its reservation, and memory under it is
/// the last the system moves to the PC's when others want the card: a spike past the budget no
/// longer leaves part of the layer's memory in the PC's after the use is back under it. Set again
/// when the target moves ([`reserve_due`]); a refusal is said once and the run goes on, and after
/// [`RESERVE_TRIES`] in a row it is not asked again. `LARP_VRAM_RESERVE=0`: nothing is asked.
pub(crate) fn reserve_second(own: [u64; 4]) {
    let Some(host) = crate::host::host() else { return };
    let mut r = RESERVATION.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let on = *r.on.get_or_insert_with(|| {
        let budget = layer_budget(host.caps.local_budget);
        let switch = crate::caps::Switch::from_env_or("LARP_VRAM_RESERVE", crate::caps::Switch::Auto);
        let on = reserve_for(switch, host.caps.uma, budget);
        crate::caps::said(
            "the card's memory reserved for this process (LARP_VRAM_RESERVE)",
            "LARP_VRAM_RESERVE",
            on,
            &if host.caps.uma {
                "the card's memory is the PC's".to_owned()
            } else {
                format!(
                    "a budget of {} MB, {} {} MB",
                    budget >> 20,
                    if budget != 0 && budget < SMALL_CARD { "under" } else { "not under" },
                    SMALL_CARD >> 20
                )
            },
        );
        on
    });
    if !on || r.refused >= RESERVE_TRIES {
        return;
    }
    let [system, _, available, current] = own;
    let budget = layer_budget(system);
    let target = reserve_target(available, current, budget);
    if !reserve_due(target, r.set, current) {
        return;
    }
    match host.reserve_video_memory(target) {
        Ok(()) => {
            let held = host.video_memory_groups().map_or(target, |[own, _]| own[3]);
            let line = format!(
                "card memory: {} MB of the card's own reserved for this process (LARP_VRAM_RESERVE): asked {} MB, the system \
                 could reserve {} MB, the budget {} MB (the system's {} MB), held before {} MB",
                held >> 20,
                target >> 20,
                available >> 20,
                budget >> 20,
                system >> 20,
                current >> 20
            );
            if r.set.is_none() {
                tracing::info!("{line}");
            } else {
                tracing::debug!("{line}");
            }
            (r.set, r.refused) = (Some(target), 0);
        }
        Err(e) => {
            r.refused += 1;
            if r.refused == 1 || r.refused == RESERVE_TRIES {
                tracing::warn!(
                    "card memory: the system refused to reserve {} MB of the card's own for this process ({e}; it could \
                     reserve {} MB, {} MB held){}",
                    target >> 20,
                    available >> 20,
                    current >> 20,
                    if r.refused == RESERVE_TRIES { "; not asked again" } else { "; the run goes on" }
                );
            }
        }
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
/// gave, the bytes of the streamed textures' heaps then, and the bytes of
/// copies [`may_place`] allowed since. The three are of one look: a new look
/// sets the figures and the heaps and clears the copies under the one lock,
/// and a copy is allowed under it too, so no copy is counted against a look
/// it was not allowed by, and none allowed is lost to a look taken while it
/// was being allowed.
///
/// What is on the card, or coming, past the look's use is one sum for both
/// askers ([`Look::admit`], [`Look::admit_growth`]): the copies allowed
/// since the look, what the heaps grew by since it (the allocator's own
/// count, so a heap made past the target or for one large texture is in it
/// too), and the heaps allowed that are being made. Each is counted once:
/// a heap being made is in `growing` until its maker is done, and from then
/// in the allocator's count.
struct Look {
    frame: u64,
    at: Option<Instant>,
    figures: Option<Figures>,
    heaps: u64,
    placed: u64,
    /// The bytes of heap growth allowed whose allocation has not returned
    /// ([`Growing`]). Of no one look: a look taken while a heap is being
    /// made has it neither in its use nor, yet, in its heaps.
    growing: u64,
    /// The count of looks taken, for [`Placed`]: a copy allowed by one look
    /// is given back only to that look.
    count: u64,
}

/// A copy [`may_place`] allowed: `bytes` counted with the look `look`. A
/// copy that is then not made is given back ([`unplace`]).
#[must_use]
#[derive(Debug)]
pub(crate) struct Placed {
    look: u64,
    bytes: u64,
}

impl Look {
    const NONE: Look = Look { frame: 0, at: None, figures: None, heaps: 0, placed: 0, growing: 0, count: 0 };

    /// A look that gave `figures`, with `heaps` bytes of the streamed
    /// textures' heaps: what was allowed since the last is in its use now,
    /// or will be, and is counted anew from here.
    fn sample(&mut self, figures: Option<Figures>, heaps: u64) {
        (self.figures, self.heaps, self.placed) = (figures, heaps, 0);
        self.count = self.count.wrapping_add(1);
    }

    /// Whether a copy of `bytes` may be placed on the card ([`may_place`]):
    /// the use, with what was allowed since the look and these bytes, stays
    /// at or under four fifths of the budget; counted with the look if so.
    /// With `heaps_now` (the heaps' bytes now), what the heaps grew by since
    /// the look and what they are growing by are in the sum; `None` leaves
    /// the heaps out ([`mixed`] off). With no figures, it may, and nothing
    /// is counted. A sum past 64 bits is refused.
    fn admit(&mut self, bytes: u64, heaps_now: Option<u64>) -> Option<Placed> {
        let Some(f) = self.figures else { return Some(Placed { look: self.count, bytes: 0 }) };
        let next = self.placed.checked_add(bytes)?;
        let heaps = match heaps_now {
            Some(now) => now.saturating_sub(self.heaps).checked_add(self.growing)?,
            None => 0,
        };
        // (The fifth is for the targets too: those made ahead of the world are not counted twice.)
        let used = f.used.saturating_sub(crate::firsttargets::not_counted());
        if used.checked_add(next)?.checked_add(heaps)? > f.budget / 10 * 8 {
            return None;
        }
        self.placed = next;
        Some(Placed { look: self.count, bytes })
    }

    /// Whether the streamed textures' heaps may grow by `bytes` ([`grow`]),
    /// `heaps_now` being their bytes now: the use, with what the heaps grew
    /// by since the look and these bytes, stays at or under the target; and
    /// the bytes held as growing until the allocation returns
    /// ([`Look::grown`]). With `mixed`, the copies allowed since the look
    /// and the growth allowed and not yet made are in the sum, and a yes
    /// holds its bytes; without it neither is counted and nothing is held.
    /// With no figures, they may, and nothing is held. A no holds nothing:
    /// a heap made all the same (a texture the title shows) is in the
    /// allocator's count once made.
    fn admit_growth(&mut self, bytes: u64, heaps_now: u64, mixed: bool) -> (bool, u64) {
        let Some(f) = self.figures else { return (true, 0) };
        let (placed, growing) = if mixed { (self.placed, self.growing) } else { (0, 0) };
        let Some(grown) = heaps_now.saturating_sub(self.heaps).checked_add(growing) else { return (false, 0) };
        if !growth_fits(f, placed, grown, bytes) {
            return (false, 0);
        }
        if !mixed {
            return (true, 0);
        }
        // (No overflow: the sum that fits holds both.)
        self.growing += bytes;
        (true, bytes)
    }

    /// An allocation that held `bytes` as growing has returned: what it made
    /// is in the allocator's count now.
    fn grown(&mut self, bytes: u64) {
        self.growing = self.growing.saturating_sub(bytes);
    }

    /// A copy `p` allowed that was not made: its bytes come off the look
    /// that allowed it. A later look's use was taken without it, so it is
    /// not taken off a later look.
    fn give_back(&mut self, p: Placed) {
        if p.look == self.count {
            self.placed = self.placed.saturating_sub(p.bytes);
        }
    }
}

static LOOK: Mutex<Look> = Mutex::new(Look::NONE);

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

/// [`ROOM_LOOK`] for what goes into the streamed textures' heaps ([`texture_room_of`]): of the
/// same count, written before it.
static TEXTURE_ROOM_LOOK: AtomicU64 = AtomicU64::new(NO_FIGURES as u64);

/// [`room`] for a load of textures alone, with the free space of their heaps
/// ([`texture_room_of`]); its count is another where a look came in between.
pub(crate) fn texture_room() -> (u64, Option<u64>) {
    read_room(&TEXTURE_ROOM_LOOK)
}

/// The most of the free space of the streamed textures' heaps that is counted as room.
const HEAP_SPACE_MOST: u64 = 512 << 20;

/// What textures may take with the card's use at or under the target, `free` being free in their
/// heaps: that space is in the use already, and a texture placed there adds nothing to it. At most
/// [`HEAP_SPACE_MOST`] of it, as not every texture fits a hole; and past the target only what is
/// left of that once it has made up for the excess. (That a card at its target has this room is
/// from larp, e7b350ea8.)
fn texture_room_of(f: Figures, free: u64) -> u64 {
    f.target().saturating_add(free.min(HEAP_SPACE_MOST)).saturating_sub(f.used)
}

/// What is free under the card's budget at the least once each of these has taken what it may. Who
/// asks at a higher line stops first, so nobody takes what another gives up:
/// - [`LOADS_LEAVE`]: the streamed pool, for loads (`crate::pager`'s loans, with `LARP_POOL_LINES`;
///   without it the target's margin and 256 MB more, about 680 MB on a card of 8 GB);
/// - the target's margin, a sixteenth: heaps for streamed textures, copies kept past their use;
/// - [`BACK_ROOM`], 224 MB, once it is back: the texture level taken off a full card, with what it
///   needs free on top;
/// - [`BACK_ROOM`] as well, for the seconds it takes: HelixSR's shaders made ahead beside another
///   upscaler (`crate::dlss`; without `LARP_POOL_LINES` the target);
/// - [`NEAR`], 160 MB, once it is there: the ray tree (64 MB, so 224 before it).
///
/// Under [`NEAR`] a card that waits counts as full, and [`FULL_PAST`] past the budget any card:
/// that is where the level goes. Loads stop where the tree still fits, and a level that needs up
/// to 224 MB.
pub(crate) const LOADS_LEAVE: u64 = 448 << 20;
const _: () = assert!(LOADS_LEAVE >= BACK_ROOM + (224 << 20) && BACK_ROOM > NEAR);

/// The margin between the budget and the target at the last look.
static MARGIN: AtomicU64 = AtomicU64::new(MARGIN_LEAST);

/// [`MARGIN`]; without a look, as [`room`].
pub(crate) fn margin() -> u64 {
    MARGIN.load(Relaxed)
}

/// Publishes a look's `room` and, for textures, `textures`: that one first, so that who has read
/// the look's room finds the other of it or of a later look.
fn publish_rooms(room: Option<u64>, textures: Option<u64>) {
    publish_room(&TEXTURE_ROOM_LOOK, textures);
    publish_room(&ROOM_LOOK, room);
}

/// [`publish_rooms`] of a look at the card this runs on. In tests, not once a test has given a look of
/// its own: others make things on the real card meanwhile, and its room is none of a made-up one's.
fn publish_look(room: Option<u64>, textures: Option<u64>) {
    #[cfg(test)]
    let given = GIVEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    #[cfg(test)]
    if *given {
        return;
    }
    publish_rooms(room, textures);
}

/// [`MARGIN`] of a look at the card this runs on, as [`publish_look`].
fn publish_margin(margin: u64) {
    #[cfg(test)]
    let given = GIVEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    #[cfg(test)]
    if *given {
        return;
    }
    MARGIN.store(margin, Relaxed);
}

/// Whether a test gave a look ([`publish_look`]).
#[cfg(test)]
static GIVEN: Mutex<bool> = Mutex::new(false);

#[cfg(test)]
fn give_look(room: Option<u64>, textures: Option<u64>) {
    let mut given = GIVEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    *given = true;
    publish_rooms(room, textures);
}

/// A look at the card this runs on, for tests of what others' looks do.
#[cfg(test)]
pub(crate) fn real_look(room: u64) {
    publish_look(Some(room), Some(room));
}

/// A look at the card that gave `room` (`None`: no figures), for tests.
#[cfg(test)]
pub(crate) fn set_room(room: Option<u64>) {
    give_look(room, room);
}

/// A look at a card with `used` in use, its target at `target`, and `free` in the textures' heaps.
#[cfg(test)]
pub(crate) fn set_card(used: u64, target: u64, free: u64) {
    let budget = target / 15 * 16;
    let f = Figures { budget, system: budget, used };
    assert_eq!(f.target(), target, "a budget the target is a sixteenth under");
    MARGIN.store(budget - target, Relaxed);
    give_look(Some(target.saturating_sub(used)), Some(texture_room_of(f, free)));
}


/// The look's lock, with the look taken anew where it is out of date: the
/// system is asked at the first call of a frame (and after [`HELD`] where
/// none begins).
fn lock_look() -> std::sync::MutexGuard<'static, Look> {
    let frame = crate::frame::current();
    let mut l = LOOK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if l.at.is_some_and(|at| l.frame == frame && at.elapsed() < HELD) {
        return l;
    }
    let asked = ASKED.load(Relaxed);
    let figures = crate::host::host().and_then(|h| h.video_memory()).map(|[system, used, ..]| Figures {
        budget: if asked == 0 { system } else { system.min(asked) },
        system,
        used,
    });
    let [heaps, taken] = crate::texheap::bytes().unwrap_or_default();
    l.sample(figures, heaps);
    if let Some(f) = figures {
        publish_margin(f.budget - f.target());
    }
    publish_look(
        l.figures.map(|f| f.target().saturating_sub(f.used)),
        l.figures.map(|f| texture_room_of(f, heaps.saturating_sub(taken))),
    );
    (l.frame, l.at) = (frame, Some(Instant::now()));
    add(LOOKS, 1);
    if l.figures.is_some_and(|f| f.used > f.target()) {
        add(LOOKS_OVER, 1);
    }
    l
}

/// The card's memory as the layer goes by it this frame; `None`: the
/// system reports no figures.
pub(crate) fn figures() -> Option<Figures> {
    lock_look().figures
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

/// The player's texture detail: `levels` below the title's choice. Another
/// choice than before ends what the layer took off by itself, and a card that
/// is full then is seen anew. A coarser choice makes no texture finer for that:
/// the layer's one level was taken off where the player had none
/// ([`texture_drop`]).
pub fn ask_texture_drop(levels: u32) {
    let levels = levels.min(MOST_TEXTURE_DROP);
    let mut w = watch();
    // (Before the layer's level goes: who reads in between sees no finer
    // textures than before or after.)
    if TEXTURE_DROP.swap(u64::from(levels), Relaxed) == u64::from(levels) {
        return;
    }
    let ended = if w.off { "; none taken off by the layer for a full card any more" } else { "" };
    *w = Watch::NEW;
    AUTO_DROP.store(false, Relaxed);
    drop(w);
    tracing::info!("card memory: streamed textures {levels} levels below the title's choice{ended}");
}

/// The most levels [`ask_texture_drop`] takes: the bands are four, and the
/// coarsest stays.
const MOST_TEXTURE_DROP: u32 = 2;

/// The levels below the title's choice: the player's, or the one the layer
/// took off by itself for a full card ([`second`]), never both; read at every
/// band the title chooses. A second level frees next to nothing (the title
/// fills its pool with other things) and blurs everything near, so where the
/// player has one down already the layer takes none.
pub fn texture_drop() -> u32 {
    (TEXTURE_DROP.load(Relaxed) as u32).max(AUTO_DROP.load(Relaxed).into())
}

/// Whether the layer has taken a level off by itself now: [`Watch::off`],
/// written under the watch's lock ([`second`]).
static AUTO_DROP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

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
/// The seconds a level taken off is given to show in the use, before a card
/// still full is said: the title drops the levels through its own jobs.
const SETTLE_SECONDS: u32 = 30;

/// A card that pages before its use is past the budget: the use this close to it, or past
/// it, with the layer waiting on the card [`STALL_WAIT_MS`] of a second. The system starts
/// to move memory near the budget, and the card then waits on the PC's memory. The user's
/// device removal of 2026-12-11 (RX 5700 XT, 13:11 local): the waits on the card were 0.0 ms
/// a frame for the whole session, then 32 to 39 ms a frame for 15 s with the use 75 to 123
/// MB under the budget (streamed textures 86 to 1,180 MB in two minutes), the use passed the
/// budget by 10 MB and the device was removed 6 s later, a full card never seen.
pub(crate) const NEAR: u64 = 160 << 20;
/// Milliseconds of a second the layer waited on the card that make a stalled second (the
/// user's stall: 32 to 39 ms a frame at 9 to 12 frames a second, 300 to 450 ms).
const STALL_WAIT_MS: u64 = 250;
/// Stalled seconds in a row that make a full card: a heavy scene that waits on the card for
/// a moment near the budget is not one.
const STALL_SECONDS: u32 = 2;

/// Seconds in a row with room for the level taken off before it is given
/// back. Each change is streamed anew, so this is no less than
/// a level is given to show.
const BACK_SECONDS: u32 = 30;
/// A level taken off within so many seconds after one was given back came back
/// too early: the next waits twice as long, up to [`BACK_MOST`]. After a level
/// that stayed longer the wait is halved again.
const BOUNCE_SECONDS: u32 = 300;
const BACK_MOST: u32 = 480;
/// With the level back for so many seconds, what was learned of an earlier
/// full card is forgotten: the wait and what the level needs. (That an old wait must not be paid by a later spike is from
/// larpcity/larp 112379c21.) More than [`BACK_MOST`]: two changes that far
/// apart are still one story.
const QUIET_SECONDS: u32 = 960;
/// What stays free under the budget as a level comes back, past what it needs.
/// More than [`NEAR`], where a card that waits counts as full: a game that the
/// card holds up waits as much at all times, and a use that drifts about one
/// line would take levels and give them back.
pub(crate) const BACK_ROOM: u64 = NEAR + (64 << 20);
/// The most a level given back is taken to need ([`Watch::cost`]). The measure
/// has in it what the title let go for other reasons, which must not keep a
/// level away for good: with room for all but that, it is halved after
/// [`FADE_WAITS`] times the wait. So a need is doubted after five
/// minutes at first, and later each time a level had to go again.
const COST_MOST: u64 = 512 << 20;
const FADE_WAITS: u32 = 10;
/// The most that takes: a wrong need after quick returns must not last for the run either.
const FADE_MOST: u32 = 1200;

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
    /// A level is taken off now.
    off: bool,
    /// Seconds in a row with room for it ([`Watch::back`]), and
    /// how many it takes (under [`BACK_SECONDS`]: that many).
    calm: u32,
    hold: u32,
    /// Seconds since the level was given back, until it is taken off again.
    since_back: Option<u32>,
    /// What the level is taken to need of the card, 0 where not known: the
    /// most the streamed textures fell by as it went, or rose by as it came
    /// back. Measured anew where it goes [`BOUNCE_SECONDS`] after it came or
    /// later; before that both count.
    cost: u64,
    /// Seconds with room for the level but for its cost, since that was last halved.
    short: u32,
    measure: Option<Measure>,
}

/// The measure of the level under way ([`Watch::cost`]).
#[derive(Debug)]
struct Measure {
    /// The streamed textures' bytes as it began.
    from: u64,
    came_back: bool,
    left: u32,
}

/// What a second of the watch asks for.
#[derive(Debug, PartialEq, Eq)]
enum Act {
    Nothing,
    /// A level off the streamed textures.
    Drop,
    /// That level given back.
    Back,
    /// The card is full and there is nothing to take off: say it.
    Say,
}

impl Watch {
    const NEW: Watch = Watch {
        stalled: 0,
        past: 0,
        settle: 0,
        said: false,
        off: false,
        calm: 0,
        hold: 0,
        since_back: None,
        cost: 0,
        short: 0,
        measure: None,
    };

    /// [`Watch::step`], and with nothing to do for a full card whether the
    /// level goes back ([`Watch::back`]). `may_drop`: one may be taken off, if
    /// none is.
    /// `heaps`: the bytes of the streamed textures' heaps and of the textures
    /// in them, where known.
    fn second(&mut self, used: u64, budget: u64, waited_ms: u64, may_drop: bool, heaps: Option<[u64; 2]>) -> Act {
        self.since_back = self.since_back.map(|s| s.saturating_add(1)).filter(|&s| s < QUIET_SECONDS);
        if !self.off && self.since_back.is_none() {
            (self.hold, self.cost) = (0, 0);
        }
        let taken = heaps.map(|[_, taken]| taken);
        self.measured(taken);
        match self.step(used, budget, waited_ms, may_drop && !self.off) {
            Act::Drop => {
                match self.since_back.take() {
                    // (Too early back: what it rose by is what it needs, however little goes with it now.)
                    Some(s) if s <= BOUNCE_SECONDS => self.hold = (self.wait() * 2).min(BACK_MOST),
                    Some(_) => (self.hold, self.cost) = (self.wait() / 2, 0),
                    None => {}
                }
                (self.off, self.calm, self.short) = (true, 0, 0);
                self.measures(taken, false);
                Act::Drop
            }
            Act::Nothing if self.back(used, budget, heaps) => {
                (self.off, self.calm, self.short) = (false, 0, 0);
                self.since_back = Some(0);
                self.measures(taken, true);
                Act::Back
            }
            act => act,
        }
    }

    fn wait(&self) -> u32 {
        self.hold.max(BACK_SECONDS)
    }

    fn measures(&mut self, taken: Option<u64>, came_back: bool) {
        self.measure = taken.map(|from| Measure { from, came_back, left: SETTLE_SECONDS });
    }

    fn measured(&mut self, taken: Option<u64>) {
        let (Some(m), Some(taken)) = (&mut self.measure, taken) else { return };
        let moved = if m.came_back { taken.saturating_sub(m.from) } else { m.from.saturating_sub(taken) };
        self.cost = self.cost.max(moved.min(COST_MOST));
        m.left -= 1;
        if m.left == 0 {
            self.measure = None;
        }
    }

    /// Whether the level taken off goes back: for [`Watch::wait`] seconds
    /// in a row the use, with what the level needs, was [`BACK_ROOM`] under the
    /// budget of that second. So what comes back leaves the card where neither
    /// a full card nor a stall is seen, and a budget that falls meanwhile
    /// starts the wait anew. Half of the free space in the textures' heaps
    /// counts for the level: it is in the use already, but not every texture
    /// fits a hole.
    fn back(&mut self, used: u64, budget: u64, heaps: Option<[u64; 2]>) -> bool {
        if !self.off {
            return false;
        }
        let free = heaps.map_or(0, |[all, taken]| all.saturating_sub(taken) / 2);
        let needs = self.cost.saturating_sub(free);
        // (A budget of 0 is no reading, and has no room.)
        let but_for_that = used.saturating_add(BACK_ROOM);
        let room = but_for_that.saturating_add(needs) <= budget;
        self.calm = if room { self.calm.saturating_add(1) } else { 0 };
        // (A second without that room holds the fading up and does not start it again.)
        if but_for_that <= budget && !room {
            self.short += 1;
            if self.short >= (self.wait() * FADE_WAITS).min(FADE_MOST) {
                self.short = 0;
                self.cost /= 2;
            }
        }
        self.calm >= self.wait()
    }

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
        // A budget of 0 is no reading (some drivers early in a run, or
        // under Wine): no full card, no stall, no level taken off.
        // From larpcity/larp bde4e376b (#162).
        if budget == 0 {
            self.stalled = 0;
            self.past = 0;
            return Act::Nothing;
        }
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

static WATCH: Mutex<Watch> = Mutex::new(Watch::NEW);

fn watch() -> std::sync::MutexGuard<'static, Watch> {
    WATCH.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether the layer takes a level off the streamed textures by itself on a
/// full card (`LARP_TEXTURE_AUTO`, on unless `0` / `off`).
fn auto_drop_asked() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool(&ON, "LARP_TEXTURE_AUTO", "a level off the streamed textures by itself on a full card")
}

/// Once a second (`crate::hostmem` `second`), with the system's count of the
/// card's own memory, `used` of `budget`: a card full for [`FULL_SECONDS`]
/// has a level taken off the streamed textures, one at most and none where the
/// player has one down already ([`texture_drop`]); it goes back once there was
/// room for it for a while ([`Watch::back`]). (One at most: after ravana
/// b5881833.) With none to take (also by `LARP_TEXTURE_AUTO=0`, or on a build
/// without the band choice) a full card is said once, with what the player can
/// lower. The system's own budget, not the launch's (`--card-budget`): past
/// that one nothing slows. A card that
/// stalls near its budget for [`STALL_SECONDS`] ([`NEAR`]) counts as full
/// too: it pages before the use shows it past the budget.
pub(crate) fn second(used: u64, budget: u64) {
    let auto = TEXTURE_DROP_PLACED.load(Relaxed) && auto_drop_asked();
    let heaps = if auto { crate::texheap::bytes() } else { None };
    let waited_ms = WAITED_US.swap(0, Relaxed) / 1000;
    let waits = if stall_asked() { waited_ms } else { 0 };
    let (act, past, stalled) = {
        let mut w = watch();
        // (The player's choice is changed under the same lock.)
        let act = w.second(used, budget, waits, auto && TEXTURE_DROP.load(Relaxed) == 0, heaps);
        AUTO_DROP.store(w.off, Relaxed);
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
        Act::Back => tracing::info!(
            "card memory: room again, {} MB in use of a budget of {} MB: the level taken off the streamed textures is given \
             back (LARP_TEXTURE_AUTO)",
            mb(used),
            mb(budget),
        ),
        Act::Drop => {
            tracing::warn!(
                "card memory: full, {} MB in use of a budget of {} MB for {past} s: the system moves what is past the budget to \
                 the PC's memory and the card's frames take many times longer. Streamed textures are now one level below the \
                 title's choice, until there is room again (LARP_TEXTURE_AUTO=0 leaves them as set); a lower upscaler mode or texture \
                 detail in the settings keeps the card under its budget",
                mb(used),
                mb(budget),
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
            } else if texture_drop() > 0 {
                "the streamed textures are a level down already, and more frees next to nothing"
            } else {
                "LARP_TEXTURE_AUTO=0"
            },
        ),
    }
}

/// For the panel: whether the layer has a level taken off by itself now, and
/// whether the card is full now.
pub(crate) fn full_card() -> (bool, bool) {
    (AUTO_DROP.load(Relaxed), FULL.load(Relaxed))
}

/// The title's band choice is the layer's: [`ask_texture_drop`] reaches it.
pub fn texture_drop_placed() {
    TEXTURE_DROP_PLACED.store(true, Relaxed);
}

/// The texture detail's line for the menu: empty when it takes effect.
pub fn texture_drop_status() -> String {
    let key = match (TEXTURE_DROP_PLACED.load(Relaxed), AUTO_DROP.load(Relaxed)) {
        (false, _) => "status.texture_drop_inactive",
        (true, true) => "status.texture_drop_auto",
        (true, false) => return String::new(),
    };
    larp_core::i18n::text(key).to_owned()
}

/// The bytes of the streamed textures' heaps now, by the allocator's count.
/// Asked under the look's lock, as a look asks it ([`lock_look`]).
fn heaps_now() -> u64 {
    crate::texheap::bytes().map_or(0, |[heaps, _]| heaps)
}

/// Heap growth [`grow`] allowed, held as growing until this is dropped: the
/// allocation it was asked for has returned by then, with or without a heap
/// made.
#[must_use]
pub(crate) struct Growing(u64);

impl Drop for Growing {
    fn drop(&mut self) {
        if self.0 != 0 {
            LOOK.lock().unwrap_or_else(std::sync::PoisonError::into_inner).grown(self.0);
        }
    }
}

/// Whether the streamed textures' heaps may grow by `bytes`: the use, with
/// what those heaps grew by since the frame's look, stays at or under the
/// target. The copies [`may_place`] allowed since that look are counted
/// with it (they are on the card but not yet in the look's use), and so is
/// growth allowed on other threads and not yet made: the answer is held
/// with the look until the caller drops it, after its allocation, so two
/// threads are not both given the last heap. `LARP_GROW_COUNTS_COPIES=0`:
/// neither is counted, as before. With no figures, they may.
///
/// A policy, not a bound: a texture that finds no room in the heaps there
/// are has a heap made all the same (`crate::texheap`), and that heap is in
/// the allocator's count, so in the next answers here and of [`may_place`].
pub(crate) fn grow(bytes: u64) -> (bool, Growing) {
    let mixed = mixed();
    let mut l = lock_look();
    if l.figures.is_none() {
        return (true, Growing(0));
    }
    let (may, held) = l.admit_growth(bytes, heaps_now(), mixed);
    (may, Growing(held))
}

/// Whether the use `f.used` with `placed` bytes of copies and `grown` of
/// heaps since its look, and `bytes` more, stays at or under the target; a
/// sum past 64 bits does not.
fn growth_fits(f: Figures, placed: u64, grown: u64, bytes: u64) -> bool {
    f.used
        .checked_add(placed)
        .and_then(|u| u.checked_add(grown))
        .and_then(|u| u.checked_add(bytes))
        .is_some_and(|u| u <= f.target())
}

/// Whether the copies placed and the heaps' growth are counted together
/// ([`Look`]): a copy is allowed by the use with the heaps' growth since
/// the look, a heap by the use with the copies allowed since it. On unless
/// `LARP_GROW_COUNTS_COPIES=0`, which counts each by itself, as before.
fn mixed() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let off = std::env::var("LARP_GROW_COUNTS_COPIES").is_ok_and(|v| v.trim() == "0");
        if off {
            tracing::info!("card memory: copies placed and the streamed textures' heaps' growth are each counted by themselves (LARP_GROW_COUNTS_COPIES=0)");
        }
        !off
    })
}

/// Whether a copy of title memory of `bytes` may be made in the card's
/// memory instead of the PC's (`crate::shadow`): with it the use stays
/// under four fifths of the budget. Copies are made as the world loads,
/// before its textures and targets are on the card: the fifth is theirs.
/// With no figures, it may. What was allowed since the frame's look is
/// counted with the use: a load makes many copies between two looks. A
/// policy of the layer's, not a bound of the card's: the caller asks only
/// for a copy it can make, after its own limits, and gives back one that is
/// then not made ([`unplace`]).
pub(crate) fn may_place(bytes: u64) -> Option<Placed> {
    let mut l = lock_look();
    // (With no figures nothing is counted: the heaps are not asked.)
    let heaps = (l.figures.is_some() && mixed()).then(heaps_now);
    l.admit(bytes, heaps)
}

/// A copy [`may_place`] allowed that was not made (its buffer was not
/// had): its bytes come off the look that allowed it, and off no other.
pub(crate) fn unplace(p: Placed) {
    LOOK.lock().unwrap_or_else(std::sync::PoisonError::into_inner).give_back(p);
}

/// Why [`place`] made no copy on the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NotPlaced {
    /// Past the caller's own limit.
    Limit,
    /// Past the layer's budget ([`may_place`]).
    Budget,
    /// Allowed, and its buffer was not had.
    NotMade,
}

/// A copy of `size` bytes on the card, made by `make`: within the caller's
/// own count `taken` of at most `most` bytes, then the layer's budget
/// ([`may_place`]), in that order, so a copy refused by one is not counted
/// by the other. A copy not made is taken off both: off the budget only
/// while the look that allowed it is the last ([`unplace`]).
pub(crate) fn place<T>(taken: &AtomicU64, most: u64, size: u64, make: impl FnOnce() -> Option<T>) -> Result<T, NotPlaced> {
    place_by(taken, most, size, may_place, unplace, make)
}

/// [`place`], with the budget's `admit` and `give_back` named (for tests).
fn place_by<T>(
    taken: &AtomicU64,
    most: u64,
    size: u64,
    admit: impl FnOnce(u64) -> Option<Placed>,
    give_back: impl FnOnce(Placed),
    make: impl FnOnce() -> Option<T>,
) -> Result<T, NotPlaced> {
    // Rejected reservations must never be visible to competing allocators.
    // In particular, publishing a wrapped sum can admit another allocation.
    if taken.fetch_update(Relaxed, Relaxed, |n| n.checked_add(size).filter(|&sum| sum <= most)).is_err() {
        return Err(NotPlaced::Limit);
    }
    let Some(placed) = admit(size) else {
        taken.fetch_sub(size, Relaxed);
        return Err(NotPlaced::Budget);
    };
    match make() {
        Some(made) => Ok(made),
        None => {
            taken.fetch_sub(size, Relaxed);
            give_back(placed);
            Err(NotPlaced::NotMade)
        }
    }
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
            mb(crate::texheap::block()),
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
    fn what_a_test_holds_may_be_given_back() {
        assert_eq!(["2048", " 2048 ", "2048,60", "2048 , 60"].map(held_for), [Some((2048, None)), Some((2048, None)), Some((2048, Some(60))), Some((2048, Some(60)))]);
        assert!(["", "x", "2048,", "2048,x", ",60"].into_iter().all(|v| held_for(v).is_none()));
    }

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

    /// Free space of the textures' heaps is room for textures: once past the excess of a card over
    /// its target, and no more of it than its bound.
    #[test]
    fn the_free_space_of_the_textures_heaps_is_room_for_textures() {
        const MB: u64 = 1 << 20;
        let f = |used| Figures { budget: 6400 * MB, system: 6400 * MB, used };
        let target = f(0).target();
        for (used, free, room) in [
            (target - 300 * MB, 0, 300 * MB),
            (target - 300 * MB, 200 * MB, 500 * MB),
            (target, 400 * MB, 400 * MB),
            (target, 900 * MB, HEAP_SPACE_MOST),
            (target + 150 * MB, 400 * MB, 250 * MB),
            (target + 400 * MB, 400 * MB, 0),
            (target + 1100 * MB, 900 * MB, 0),
        ] {
            assert_eq!(texture_room_of(f(used), free), room, "{} {}", used / MB, free / MB);
        }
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
        /// The readers that have read a look.
        static READING: AtomicU64 = AtomicU64::new(0);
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
                            if last == 0 {
                                READING.fetch_add(1, Relaxed);
                            }
                        }
                        assert!(count >= last, "a look read before one already read");
                        last = count;
                        reads += 1;
                    }
                    reads
                })
            })
            .collect();
        // On past 200,000 looks until every reader has read one of them: on a busy PC the looks may
        // all be out before a reader first gets a processor. (One whose check failed has ended.)
        let mut count = 0;
        while count < 200_000 || READING.load(Relaxed) < 3 && !readers.iter().any(|r| r.is_finished()) {
            count += 1;
            publish_room(&WORD, Some(room_of(count)));
        }
        DONE.store(true, Relaxed);
        for reader in readers {
            assert!(reader.join().expect("a reader held") > 0);
        }
        assert_eq!(read_room(&WORD), (count, Some(room_of(count))));
    }
}

#[cfg(test)]
mod full_card_tests {
    use super::*;

    const BUDGET: u64 = 6803 << 20;

    /// `seconds` of the watch at `past` MB past the budget; the acts that were not
    /// [`Act::Nothing`], with the second of each.
    fn run(w: &mut Watch, seconds: u32, past: i64, may_drop: bool) -> Vec<(u32, Act)> {
        waiting(w, seconds, past, 0, may_drop)
    }

    /// [`run`] with the layer waiting `waited_ms` of each second on the card.
    fn waiting(w: &mut Watch, seconds: u32, past: i64, waited_ms: u64, may_drop: bool) -> Vec<(u32, Act)> {
        let used = (BUDGET as i64 + past * (1 << 20)) as u64;
        (1..=seconds)
            .map(|s| (s, w.second(used, BUDGET, waited_ms, may_drop, None)))
            .filter(|(_, a)| *a != Act::Nothing)
            .collect()
    }

    /// A run on a card of [`BUDGET`]: `title` is what is in use at a second without the tree of our light and with the streamed textures
    /// whole, of which a level taken off frees 300 MB. The tree is asked for from the second `asks` on. When it was had, the seconds the
    /// levels changed in, and the use at each second.
    fn a_run(seconds: u64, asks: u64, title: impl Fn(u64) -> u64) -> (Option<u64>, Vec<(u64, u32)>, Vec<u64>) {
        const TREE: u64 = 64;
        let (mut w, mut ask) = (Watch::default(), crate::swrt::asker(TREE << 20));
        let (mut had, mut levels, mut uses) = (None, Vec::new(), Vec::new());
        for s in 0..seconds {
            let used = (title(s) + if had.is_some() { TREE } else { 0 } - u64::from(w.off) * 300) << 20;
            uses.push(used);
            if had.is_none() && s >= asks && ask(s, Figures { budget: BUDGET, system: BUDGET, used }) {
                had = Some(s);
            }
            let taken = 2_000 - u64::from(w.off) * 300;
            let before = w.off;
            w.second(used, BUDGET, 0, true, Some([taken << 20; 2]));
            if w.off != before {
                levels.push((s, u32::from(w.off)));
            }
        }
        (had, levels, uses)
    }

    #[test]
    fn a_tree_taken_before_the_world_is_had_whatever_the_card_does_later() {
        // The world fills the card in 40 s and stays near its budget for an hour, up and down by 150 MB.
        let title = |s: u64| if s < 40 { 1_500 + s * 135 } else { 6_700 + (s / 60 % 4) * 50 };
        let (early, _, uses) = a_run(3_600, 0, title);
        assert_eq!(early, Some(0));
        // Asked for by the first room it is had never: the layer's part of that is below, a card that frees something.
        let (late, _, without) = a_run(3_600, 60, title);
        assert_eq!(late, None);
        // The one 64 MB more of memory, and no level of the textures is lost by it.
        assert_eq!(uses[3_599] - without[3_599], 64 << 20);
    }

    #[test]
    fn the_light_comes_back_before_the_textures_and_neither_pushes_the_other_out() {
        // Simple light at first; the other asked for at 100 s, on a full card (190 MB past). From 400 s on the player is out of town, back at
        // 1,000 s, out again at 2,000 s: three times filled and freed.
        let title = |s: u64| match s {
            0..60 => 1_500 + s * 90,
            400..1_000 | 2_000..2_600 | 3_600.. => 6_400,
            _ => 6_990,
        };
        let (had, levels, uses) = a_run(4_600, 100, title);
        // 64 MB and 160 beside them, once a level is off and the place is left; the level's 300 MB and more wait for longer.
        let had = had.expect("the light is had");
        assert!((400..=410).contains(&had), "{had}");
        let back = levels.iter().find(|l| l.1 == 0).expect("the level comes back").0;
        assert!(back > had, "the light first: {had}, {back}");
        // Each time the card fills a level goes once, and comes once: no turns.
        assert!(levels.len() <= 6, "{levels:?}");
        // A card with the tree is never past its budget because of the tree alone.
        assert!(uses.iter().skip(410).filter(|u| **u > BUDGET + FULL_PAST).count() < 60, "{levels:?}");
    }

    #[test]
    fn a_budget_of_zero_is_no_reading_and_never_a_full_card() {
        let mut w = Watch::default();
        let acts: Vec<Act> =
            (0..60).map(|_| w.second(4 << 30, 0, 1000, true, None)).filter(|a| *a != Act::Nothing).collect();
        assert_eq!(acts, []);
        assert!(!w.full());
        // A real reading afterwards is watched as before.
        assert_eq!(run(&mut w, 70, 193, true), [(5, Act::Drop), (35, Act::Say)]);
    }

    #[test]
    fn a_little_past_the_budget_is_not_a_full_card() {
        // Issue 2's FSR performance and balanced runs: 37 and 20 MB past.
        let mut w = Watch::default();
        assert_eq!(run(&mut w, 600, 37, true), []);
        assert!(!w.full());
    }

    #[test]
    fn a_full_card_drops_one_level_and_is_said_once_that_had_time_to_show() {
        // Issue 2's FSR quality run: 193 MB past.
        let mut w = Watch::default();
        assert_eq!(run(&mut w, 7200, 193, true), [(5, Act::Drop), (35, Act::Say)]);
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
    fn the_users_stall_of_2026_12_11_drops_a_level_before_the_removal() {
        // Waits of 0 ms with the use 300 MB under the budget, then 32 to 39 ms a frame at
        // 9 to 12 frames a second (about 350 ms a second) 123 to 75 MB under it.
        let mut w = Watch::default();
        assert_eq!(waiting(&mut w, 60, -300, 0, true), []);
        assert_eq!(waiting(&mut w, 1, -123, 350, true), []);
        assert_eq!(waiting(&mut w, 1, -110, 380, true), [(1, Act::Drop)]);
        assert!(w.full());
        // The level is given its time before the card is said to be full still.
        assert_eq!(waiting(&mut w, 29, -75, 350, true), []);
        assert_eq!(waiting(&mut w, 1, -75, 350, true), [(1, Act::Say)]);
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

    const MB: u64 = 1 << 20;

    /// `seconds` of [`Watch::second`] at `past` MB past `budget`, with `taken` MB of
    /// textures in heaps without free space; the acts, with the second of each.
    fn play(w: &mut Watch, seconds: u32, past: i64, budget: u64, taken: u64) -> Vec<(u32, Act)> {
        let used = (budget as i64 + past * (1 << 20)) as u64;
        (1..=seconds)
            .map(|s| (s, w.second(used, budget, 0, true, Some([taken * MB; 2]))))
            .filter(|(_, a)| *a != Act::Nothing)
            .collect()
    }

    #[test]
    fn the_level_goes_back_once_there_is_room() {
        let mut w = Watch::default();
        assert_eq!(play(&mut w, 5, 300, BUDGET, 900), [(5, Act::Drop)]);
        assert_eq!(play(&mut w, 600, -224, BUDGET, 900), [(30, Act::Back)]);
        assert!(!w.off);
    }

    #[test]
    fn between_the_two_lines_a_level_stays_off_and_none_follows() {
        let mut w = Watch::default();
        assert_eq!(play(&mut w, 5, 300, BUDGET, 900), [(5, Act::Drop)]);
        for past in [128, 0, -100, -160, -223] {
            assert_eq!(play(&mut w, 600, past, BUDGET, 900), []);
        }
        // Room that does not last starts the wait anew.
        for _ in 0..20 {
            assert_eq!(play(&mut w, 29, -400, BUDGET, 900), []);
            assert_eq!(play(&mut w, 1, -100, BUDGET, 900), []);
        }
        assert!(w.off);
    }

    #[test]
    fn a_level_waits_for_what_it_needs_and_the_heaps_free_space_counts_half() {
        let taken_off = || {
            let mut w = Watch::default();
            assert_eq!(play(&mut w, 5, 300, BUDGET, 900), [(5, Act::Drop)]);
            assert_eq!(play(&mut w, 30, 0, BUDGET, 700), []);
            assert_eq!(w.cost, 200 * MB);
            w
        };
        let mut w = taken_off();
        assert_eq!(play(&mut w, 290, -423, BUDGET, 700), []);
        assert_eq!(play(&mut w, 30, -424, BUDGET, 700), [(30, Act::Back)]);
        let mut w = taken_off();
        let with_holes = |w: &mut Watch, free: u64| {
            (0..30).filter(|_| w.second(BUDGET - 324 * MB, BUDGET, 0, true, Some([(700 + free) * MB, 700 * MB])) == Act::Back).count()
        };
        assert_eq!((with_holes(&mut w, 198), with_holes(&mut w, 200)), (0, 1));
        // Not known: by the use alone.
        let mut w = Watch { off: true, ..Watch::NEW };
        assert_eq!((0..30).filter(|_| w.second(BUDGET - BACK_ROOM, BUDGET, 0, true, None) == Act::Back).count(), 1);
    }

    /// A card that a level given back fills again: the wait doubles up to its most, and no less than it
    /// lies between two such changes. A level that stays brings the wait down.
    #[test]
    fn a_level_that_fills_the_card_again_waits_twice_as_long_each_time() {
        let mut w = Watch::default();
        assert_eq!(play(&mut w, 5, 300, BUDGET, 900), [(5, Act::Drop)]);
        for wait in [30, 60, 120, 240, 480, 480, 480] {
            assert_eq!(play(&mut w, wait, -300, BUDGET, 900), [(wait, Act::Back)]);
            assert_eq!(play(&mut w, 5, 300, BUDGET, 900), [(5, Act::Drop)]);
        }
        assert_eq!(play(&mut w, 480, -300, BUDGET, 900), [(480, Act::Back)]);
        assert_eq!(play(&mut w, BOUNCE_SECONDS, -300, BUDGET, 900), []);
        assert_eq!(play(&mut w, 5, 300, BUDGET, 900), [(5, Act::Drop)]);
        assert_eq!(play(&mut w, 240, -300, BUDGET, 900), [(240, Act::Back)]);
    }

    /// What else went while a level was measured does not keep it away for good: with room for all but
    /// its need that is halved again and again. Without that room it stays as it is.
    #[test]
    fn a_need_that_is_too_large_fades_while_there_is_room() {
        let mut w = Watch::default();
        play(&mut w, 5, 300, BUDGET, 3000);
        play(&mut w, 30, 0, BUDGET, 0);
        assert_eq!(w.cost, COST_MOST);
        assert_eq!(play(&mut w, 3600, -223, BUDGET, 0), []);
        assert_eq!(w.cost, COST_MOST);
        // Room for 76 MB: 256, 128, 64.
        assert_eq!(play(&mut w, 3600, -300, BUDGET, 0), [(3 * 300 + 30, Act::Back)]);
    }

    /// A second without room now and then (a load, a busy street) holds the fading up and does not start it
    /// again: else a need that is wrong would stay for the run.
    #[test]
    fn a_short_spike_every_few_minutes_does_not_keep_a_wrong_need() {
        let mut w = Watch { off: true, cost: COST_MOST, ..Watch::NEW };
        let mut minutes = 0;
        while w.off && minutes < 180 {
            play(&mut w, 239, -400, BUDGET, 900);
            play(&mut w, 1, -150, BUDGET, 900);
            minutes += 4;
        }
        assert!(minutes <= 12, "off after {minutes} minutes");
    }

    /// Nor does the longest wait keep one: the level is back in the end.
    #[test]
    fn a_wrong_need_fades_after_quick_returns_too() {
        let mut w = Watch { off: true, hold: BACK_MOST, cost: COST_MOST, ..Watch::NEW };
        play(&mut w, 50 * 60, -400, BUDGET, 900);
        assert!(!w.off);
    }

    /// A level that took nothing with it as it went and 300 MB as it came back: it is known to need them
    /// after it had to go again.
    #[test]
    fn what_a_level_rose_by_counts_after_it_had_to_go_again() {
        let mut w = Watch::default();
        assert_eq!(play(&mut w, 5, 300, BUDGET, 900), [(5, Act::Drop)]);
        assert_eq!(play(&mut w, 30, -250, BUDGET, 900), [(30, Act::Back)]);
        assert_eq!(w.cost, 0);
        assert_eq!(play(&mut w, 5, 150, BUDGET, 1200), [(5, Act::Drop)]);
        assert_eq!(w.cost, 300 * MB);
        // The wait is twice as long now, and not what keeps it away.
        assert_eq!(play(&mut w, 290, -250, BUDGET, 1200), []);
        assert_eq!(play(&mut w, 60, -524, BUDGET, 1200), [(60, Act::Back)]);
        // One that stayed is measured anew.
        assert_eq!(play(&mut w, 310, -300, BUDGET, 1200), []);
        assert_eq!(play(&mut w, 5, 150, BUDGET, 1200), [(5, Act::Drop)]);
        assert_eq!(w.cost, 0);
    }

    /// A card with `others` MB of its use not streamed textures; those are 900 MB, and `level` MB less with
    /// the level off. The use follows from what the watch does.
    fn card(w: &mut Watch, seconds: u32, others: u64, level: u64, waited_ms: u64) -> Vec<Act> {
        (0..seconds)
            .map(|_| {
                let taken = if w.off { 900 - level } else { 900 };
                w.second((others + taken) * MB, BUDGET, waited_ms, true, Some([taken * MB; 2]))
            })
            .filter(|a| *a != Act::Nothing)
            .collect()
    }

    #[test]
    fn a_level_given_back_does_not_cause_the_next_drop() {
        let budget = BUDGET / MB;
        for level in [0, 50, 200, 400] {
            for free in (0..1000).step_by(20) {
                let mut w = Watch::default();
                card(&mut w, 40, budget + 700 - 900, level, 0);
                assert!(w.off);
                // `free` MB with the level off, and the picture held up by the card all the time.
                let others = budget - free - 900 + level;
                let count = |acts: &[Act], act: Act| acts.iter().filter(|a| **a == act).count();
                let first = card(&mut w, 330, others, level, 900);
                assert_eq!(count(&first, Act::Drop), 0, "{level} {free} {first:?}");
                let later = card(&mut w, 7200, others, level, 900);
                if free >= 224 + level {
                    assert_eq!((count(&first, Act::Back), later.len(), w.off), (1, 0, false), "{level} {free}");
                } else {
                    // A need that is right is doubted in vain, and more seldom each time, down to once in
                    // [`FADE_MOST`]: two hours have room for six of those and no more.
                    assert!(count(&later, Act::Drop) <= 6, "{level} {free} {later:?}");
                }
            }
        }
    }

    /// A use that drifts about the line of a card that waits: no level comes back for the next to go.
    #[test]
    fn a_use_that_drifts_near_the_budget_changes_nothing() {
        let drift = |from: i64, to: i64, seconds: u32| {
            let mut w = Watch::default();
            play(&mut w, 5, 300, BUDGET, 900);
            let mut acts = Vec::new();
            for s in 0..seconds {
                let turn = i64::from(s % 420);
                let under = from + (to - from) * turn.min(420 - turn) / 210;
                let used = BUDGET - (under * (1 << 20)) as u64;
                acts.push(w.second(used, BUDGET, 300, true, Some([900 * MB; 2])));
            }
            acts.iter().filter(|a| matches!(a, Act::Drop | Act::Back)).count()
        };
        assert_eq!(drift(120, 200, 7200), 0);
        // Over both lines: bounded by the wait.
        let changes = drift(100, 400, 7200);
        assert!((2..=20).contains(&changes), "{changes}");
    }

    /// Long after the last level came back the next full card is a new one.
    #[test]
    fn a_long_wait_is_forgotten_after_a_long_quiet_time() {
        for (quiet, wait) in [(QUIET_SECONDS - 40, 240), (QUIET_SECONDS, 30)] {
            let mut w = Watch::default();
            play(&mut w, 5, 300, BUDGET, 900);
            for _ in 0..5 {
                let wait = w.wait();
                play(&mut w, wait, -300, BUDGET, 900);
                play(&mut w, 5, 300, BUDGET, 900);
            }
            assert_eq!(play(&mut w, 480, -300, BUDGET, 900), [(480, Act::Back)]);
            assert_eq!(play(&mut w, quiet, -300, BUDGET, 900), []);
            assert_eq!(play(&mut w, 5, 300, BUDGET, 900), [(5, Act::Drop)]);
            assert_eq!(play(&mut w, 480, -300, BUDGET, 900), [(wait, Act::Back)]);
        }
    }

    #[test]
    fn a_budget_that_falls_takes_a_level_and_starts_the_wait_anew() {
        let mut w = Watch::default();
        let used = BUDGET - 400 * MB;
        let mut at = |budget: u64, seconds: u32| {
            (0..seconds).map(|_| w.second(used, budget, 0, true, None)).filter(|a| *a != Act::Nothing).collect::<Vec<_>>()
        };
        assert_eq!(at(used - 200 * MB, 5), [Act::Drop]);
        assert_eq!(at(BUDGET, 29), []);
        assert_eq!(at(used + 100 * MB, 1), []);
        assert_eq!(at(BUDGET, 29), []);
        // No reading is no room.
        assert_eq!(at(0, 60), []);
        assert_eq!(at(BUDGET, 29), []);
        assert_eq!(at(BUDGET, 1), [Act::Back]);
    }

    /// The look once a second itself and the menu's function, over the run's own watch (one test, as
    /// that is one for all). What the layer adds is one level and only to a player who has none down,
    /// whatever comes: a full card, spikes, levels that must go again, other choices in the menu.
    #[test]
    fn never_more_than_one_level_by_itself_and_none_past_the_players() {
        let mut player = 0;
        let now = |player: u32| {
            let (total, auto) = (texture_drop(), watch().off);
            assert!(!auto || player == 0, "none on top of the player's {player}");
            assert_eq!((total, full_card().0), (player.max(auto.into()), auto));
            total
        };
        let seconds = |player: u32, n: u32, past: i64| {
            for _ in 0..n {
                second((BUDGET as i64 + past * (1 << 20)) as u64, BUDGET);
                now(player);
            }
            now(player)
        };
        assert_eq!(seconds(0, 100, 300), 0, "without the title's band choice there is nothing to take");
        ask_texture_drop(1);
        ask_texture_drop(0);
        texture_drop_placed();
        // Another choice: a coarser one never makes a full card's textures finer, and a card still full has
        // its level taken again.
        assert_eq!((seconds(0, 4, 300), seconds(0, 1, 300), seconds(0, 600, 300)), (0, 1, 1));
        ask_texture_drop(0);
        assert_eq!(now(0), 1, "the same choice changes nothing");
        ask_texture_drop(1);
        assert_eq!((now(1), seconds(1, 600, 300), seconds(1, 600, -3000)), (1, 1, 1));
        ask_texture_drop(0);
        assert_eq!((now(0), seconds(0, 4, 300), seconds(0, 1, 300)), (0, 0, 1));
        ask_texture_drop(2);
        assert_eq!((now(2), seconds(2, 600, 300), seconds(2, 600, -3000)), (2, 2, 2));
        ask_texture_drop(0);
        // Spikes and bounces: gone within the wait, taken again.
        for wait in [30, 60, 120, 240, 480, 480] {
            assert_eq!((seconds(0, 5, 300), seconds(0, wait - 1, -300), seconds(0, 1, -300)), (1, 1, 0));
        }
        // All of it mixed, by a fixed seed.
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        for _ in 0..2000 {
            let before = now(player);
            let choice = next(12) as u32;
            if choice <= MOST_TEXTURE_DROP {
                ask_texture_drop(choice);
                assert!(choice < player || now(choice) >= before, "{player} to {choice}");
                player = choice;
            }
            waited_on_card(next(2) * 400_000);
            seconds(player, 1 + next(90) as u32, [300, 150, 0, -100, -200, -300, -3000][next(7) as usize]);
        }
        ask_texture_drop(1);
        ask_texture_drop(0);
        TEXTURE_DROP_PLACED.store(false, Relaxed);
    }

    /// `LARP_TEXTURE_AUTO=0`: no level is taken off a full card, so none comes back. The switch is read once
    /// in a process, so this test runs itself in one of its own.
    #[test]
    fn switched_off_nothing_is_taken_off() {
        const ME: &str = "cardmem::full_card_tests::switched_off_nothing_is_taken_off";
        if std::env::var_os("LARP_TEXTURE_AUTO").is_none_or(|v| v != "0") {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([ME, "--exact"])
                .env("LARP_TEXTURE_AUTO", "0")
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && said.contains("1 passed"), "{said}");
            return;
        }
        texture_drop_placed();
        for past in [300, -3000] {
            for _ in 0..200 {
                second((BUDGET as i64 + past * (1 << 20)) as u64, BUDGET);
                assert_eq!((texture_drop(), watch().off), (0, false));
            }
            assert_eq!(full_card(), (false, past > 0), "a full card is seen all the same");
        }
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

    /// Figures of a `budget` (copies are placed up to four fifths of it) with
    /// `used` in use.
    fn figures(used: u64, budget: u64) -> Figures {
        Figures { budget, system: budget, used }
    }

    fn look(figures: Option<Figures>) -> Look {
        let mut l = Look::NONE;
        l.sample(figures, 0);
        l
    }

    #[test]
    fn heaps_are_kept_lean_when_asked_and_by_auto_under_7_gb() {
        use crate::caps::Switch::{Auto, Off, On};
        for size in [CardSize::Gb4, CardSize::Gb6, CardSize::Gb8, CardSize::Larger] {
            assert_eq!(lean_for(Auto, true, size), matches!(size, CardSize::Gb4 | CardSize::Gb6));
            assert!(lean_for(On, true, size) && !lean_for(Off, true, size));
            assert!(!lean_for(On, false, size) && !lean_for(Auto, false, size), "with no compacting nothing of it");
        }
    }

    #[test]
    fn heaps_are_compacted_on_small_cards_only_unless_asked() {
        use crate::caps::Switch::{Auto, Off, On};
        for (gb, small) in [(4, true), (6, true), (8, true), (9, true), (10, false), (12, false), (32, false)] {
            assert_eq!(compact_for(Auto, false, gb << 30), small, "{gb} GB");
            assert!(compact_for(On, false, gb << 30));
            assert!(!compact_for(Off, false, gb << 30));
            assert!(!compact_for(On, true, gb << 30));
        }
        assert!(!compact_for(Auto, false, 0));
    }

    #[test]
    fn cards_are_told_by_the_size_they_are_sold_as() {
        const MIB: u64 = 1 << 20;
        // What the cards report: an RX 5500 XT of 4 GB, an RX 5600 XT, an RX 5700 XT, a 10 GB card, a 12 GB one.
        for (mb, size) in [
            (4_064, CardSize::Gb4),
            (6_128, CardSize::Gb6),
            (8_150, CardSize::Gb8),
            (10_053, CardSize::Gb8),
            (12_272, CardSize::Larger),
            (0, CardSize::Larger),
        ] {
            assert_eq!(size_of(mb * MIB, 0, 0, false), size, "{mb} MB");
            assert_eq!(size_of(mb * MIB, 0, 0, true), CardSize::Larger);
        }
        // A test's holding, and a launch's budget, make a larger card a smaller one.
        assert_eq!(size_of(8_150 * MIB, 2_048 * MIB, 0, false), CardSize::Gb6);
        assert_eq!(size_of(8_150 * MIB, 4_096 * MIB, 0, false), CardSize::Gb4);
        assert_eq!(size_of(8_150 * MIB, 0, 6_000 * MIB, false), CardSize::Gb6);
        assert_eq!(size_of(6_128 * MIB, 0, 8_000 * MIB, false), CardSize::Gb6);
        assert_eq!(size_of(0, 0, 4_000 * MIB, false), CardSize::Gb4);
    }

    #[test]
    fn a_card_is_short_where_the_target_leaves_no_reserve() {
        // A budget of 7,168 MB: the target 6,720, the reserve 448.
        let budget = 7 << 30;
        assert!(!short_by(&figures(6272 << 20, budget)));
        assert!(short_by(&figures(6273 << 20, budget)));
        assert!(short_by(&figures(9 << 30, budget)));
        assert!(!short_by(&figures(6 << 30, 32 << 30)));
    }

    #[test]
    fn only_one_racing_request_can_take_the_last_bytes() {
        // A limit of 24 (a budget of 30) with 16 in use: room for one copy of 8.
        let l = std::sync::Mutex::new(look(Some(figures(16, 30))));
        let barrier = std::sync::Barrier::new(8);
        let winners = std::thread::scope(|s| {
            let workers: Vec<_> = (0..8)
                .map(|_| {
                    s.spawn(|| {
                        barrier.wait();
                        l.lock().unwrap().admit(8, Some(0)).is_some()
                    })
                })
                .collect();
            workers.into_iter().map(|w| usize::from(w.join().unwrap())).sum::<usize>()
        });
        assert_eq!(winners, 1);
        let mut l = l.into_inner().unwrap();
        assert_eq!(l.placed, 8);
        assert!(l.admit(1, Some(0)).is_none());
        assert_eq!(l.placed, 8);
        // Past the limit already: not even nothing fits.
        let mut over = look(Some(figures(25, 30)));
        assert!(over.admit(0, Some(0)).is_none());
        // A sum past 64 bits is refused, and counts nothing.
        let mut big = look(Some(figures(0, u64::MAX)));
        assert!(big.admit(8, Some(0)).is_some());
        assert!(big.admit(u64::MAX, Some(0)).is_none());
        assert_eq!(big.placed, 8);
    }

    #[test]
    fn many_threads_never_place_past_the_limit() {
        let budget = 10_000u64;
        let l = std::sync::Mutex::new(look(Some(figures(1_000, budget))));
        let taken = std::thread::scope(|s| {
            let workers: Vec<_> = (0..8)
                .map(|t| {
                    let l = &l;
                    s.spawn(move || (0..1_000u64).filter(|i| l.lock().unwrap().admit(1 + (i + t) % 7, Some(0)).is_some()).map(|i| 1 + (i + t) % 7).sum::<u64>())
                })
                .collect();
            workers.into_iter().map(|w| w.join().unwrap()).sum::<u64>()
        });
        let l = l.into_inner().unwrap();
        assert_eq!(l.placed, taken, "each allowed copy counted once");
        assert!(1_000 + l.placed <= budget / 10 * 8);
        assert!(budget / 10 * 8 - (1_000 + l.placed) < 7, "filled to within a copy of the limit");
    }

    #[test]
    fn with_no_figures_copies_are_placed_and_not_counted() {
        let mut l = look(None);
        assert!(l.admit(u64::MAX, Some(0)).is_some());
        assert!(l.admit(1 << 40, Some(0)).is_some());
        assert_eq!(l.placed, 0);
    }

    #[test]
    fn a_new_look_counts_copies_anew_with_its_own_heaps() {
        let mut l = look(Some(figures(0, 100)));
        assert!(l.admit(60, Some(0)).is_some());
        assert!(l.admit(21, Some(0)).is_none());
        // The next look's use holds the 60; what is allowed from here is counted against it.
        l.sample(Some(figures(60, 100)), 512);
        assert_eq!((l.placed, l.heaps), (0, 512));
        assert!(l.admit(21, Some(0)).is_none());
        assert!(l.admit(20, Some(0)).is_some());
        assert_eq!(l.placed, 20);
        // A look with no figures clears the count too, and the next one starts from nothing.
        l.sample(None, 0);
        assert_eq!(l.placed, 0);
        l.sample(Some(figures(0, 100)), 0);
        assert!(l.admit(80, Some(0)).is_some());
    }

    #[test]
    fn a_copy_not_made_is_given_back_to_its_own_look_only() {
        let mut l = look(Some(figures(0, 100)));
        let kept = l.admit(30, Some(0)).unwrap();
        let failed = l.admit(40, Some(0)).unwrap();
        assert_eq!(l.placed, 70);
        // Its buffer was not had: the room is the look's again.
        l.give_back(failed);
        assert_eq!(l.placed, 30);
        assert!(l.admit(50, Some(0)).is_some());
        assert_eq!(l.placed, 80);
        // A copy allowed by one look and given back after the next was taken
        // takes nothing off the next: that look's use was taken without it.
        let late = l.admit(0, Some(0)).unwrap();
        let stale = Placed { look: late.look, bytes: 30 };
        drop(late);
        drop(kept);
        l.sample(Some(figures(50, 100)), 0);
        assert!(l.admit(5, Some(0)).is_some());
        l.give_back(stale);
        assert_eq!(l.placed, 5);
        // One allowed with no figures counted nothing and gives back nothing.
        let mut none = look(None);
        let p = none.admit(64, Some(0)).unwrap();
        assert_eq!(p.bytes, 0);
        none.sample(Some(figures(0, 100)), 0);
        assert!(none.admit(10, Some(0)).is_some());
        let q = Placed { look: none.count, bytes: p.bytes };
        none.give_back(q);
        assert_eq!(none.placed, 10);
    }

    /// [`place_by`] against the look `l`, with `made` saying whether the
    /// buffer is had; `sample` is taken between the budget's yes and the
    /// buffer, as a look on another thread may be.
    fn place_on(
        l: &std::sync::Mutex<Look>,
        taken: &AtomicU64,
        most: u64,
        size: u64,
        made: bool,
        sample: Option<Figures>,
    ) -> Result<(), NotPlaced> {
        place_by(
            taken,
            most,
            size,
            |b| l.lock().unwrap().admit(b, Some(0)),
            |p| l.lock().unwrap().give_back(p),
            || {
                if let Some(f) = sample {
                    l.lock().unwrap().sample(Some(f), 0);
                }
                made.then_some(())
            },
        )
    }

    #[test]
    fn the_local_limit_cannot_wrap_under_competing_reservations() {
        let l = std::sync::Mutex::new(look(None));
        let taken = AtomicU64::new(u64::MAX - 64);
        let made = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..8).map(|_| scope.spawn(|| {
                let mut made = 0;
                for _ in 0..256 {
                    assert_eq!(place_on(&l, &taken, u64::MAX, 128, true, None), Err(NotPlaced::Limit));
                    if place_on(&l, &taken, u64::MAX, 1, true, None).is_ok() {
                        made += 1;
                    }
                }
                made
            })).collect();
            workers.into_iter().map(|w| w.join().unwrap()).sum::<usize>()
        });
        assert_eq!(made, 64);
        assert_eq!(taken.load(Relaxed), u64::MAX);
    }

    #[test]
    fn a_copy_refused_or_not_made_is_counted_nowhere() {
        let l = std::sync::Mutex::new(look(Some(figures(0, 100))));
        let taken = AtomicU64::new(0);
        // Made: counted by both.
        assert_eq!(place_on(&l, &taken, 50, 20, true, None), Ok(()));
        assert_eq!((taken.load(Relaxed), l.lock().unwrap().placed), (20, 20));
        // Past the caller's own limit: the budget is not asked.
        assert_eq!(place_on(&l, &taken, 50, 31, true, None), Err(NotPlaced::Limit));
        assert_eq!((taken.load(Relaxed), l.lock().unwrap().placed), (20, 20));
        // Past the budget (20 + 61 > 80): the caller's count is taken back.
        assert_eq!(place_on(&l, &taken, 1000, 61, true, None), Err(NotPlaced::Budget));
        assert_eq!((taken.load(Relaxed), l.lock().unwrap().placed), (20, 20));
        // Allowed and not made: taken off both.
        assert_eq!(place_on(&l, &taken, 50, 30, false, None), Err(NotPlaced::NotMade));
        assert_eq!((taken.load(Relaxed), l.lock().unwrap().placed), (20, 20));
        // A limit sum past 64 bits is past the limit.
        let full = AtomicU64::new(u64::MAX - 1);
        assert_eq!(place_on(&l, &full, u64::MAX, 8, true, None), Err(NotPlaced::Limit));
        assert_eq!(full.load(Relaxed), u64::MAX - 1);
    }

    #[test]
    fn a_copy_not_made_after_a_new_look_takes_nothing_off_it() {
        let l = std::sync::Mutex::new(look(Some(figures(0, 100))));
        let taken = AtomicU64::new(0);
        assert_eq!(place_on(&l, &taken, 1000, 10, true, None), Ok(()));
        // A look between the yes and the failed buffer: the new look's count stays its own.
        assert_eq!(place_on(&l, &taken, 1000, 40, false, Some(figures(10, 100))), Err(NotPlaced::NotMade));
        assert_eq!(l.lock().unwrap().placed, 0);
        assert_eq!(taken.load(Relaxed), 10);
        assert_eq!(place_on(&l, &taken, 1000, 5, true, None), Ok(()));
        assert_eq!(l.lock().unwrap().placed, 5);
        // One made after a new look stays counted by the look that allowed it, now gone.
        assert_eq!(place_on(&l, &taken, 1000, 7, true, Some(figures(15, 100))), Ok(()));
        assert_eq!(l.lock().unwrap().placed, 0);
    }

    /// A budget whose target is `target` MB and whose copies' limit (four
    /// fifths) is past it: 356 less the least margin of 256 gives 100.
    const MB: u64 = 1 << 20;

    #[test]
    fn copies_and_heaps_share_the_room_in_either_order() {
        let f = figures(0, 356 * MB);
        assert_eq!(f.target(), 100 * MB);
        // Copies first: 60 MB of them, then a heap of 64 is past the target.
        let mut l = look(Some(f));
        assert!(l.admit(60 * MB, Some(0)).is_some());
        assert_eq!(l.admit_growth(64 * MB, 0, true), (false, 0));
        // (Each by itself, as before: the heap is allowed.)
        assert_eq!(l.admit_growth(64 * MB, 0, false), (true, 0));
        assert_eq!(l.growing, 0);
        // A heap first, still being made: a copy is counted with it.
        let limit = f.budget / 10 * 8;
        let mut l = look(Some(f));
        assert_eq!(l.admit_growth(64 * MB, 0, true), (true, 64 * MB));
        assert!(l.admit(limit - 64 * MB + 1, Some(0)).is_none());
        assert!(l.admit(limit - 64 * MB, Some(0)).is_some());
        // Made: out of what is growing and in the allocator's count, once.
        l.grown(64 * MB);
        assert_eq!(l.growing, 0);
        assert!(l.admit(1, Some(64 * MB)).is_none());
        // (Had the texture fitted with no heap made, the room would be a copy's again.)
        assert!(l.admit(1, Some(0)).is_some());
        // (Each by itself: the heaps are left out of a copy's sum.)
        let mut alone = look(Some(f));
        assert!(alone.admit(limit, None).is_some());
    }

    #[test]
    fn two_threads_are_not_both_given_the_last_heap() {
        let l = std::sync::Mutex::new(look(Some(figures(0, 356 * MB))));
        let barrier = std::sync::Barrier::new(8);
        // No heap is made while they ask: the allocator's count stays 0.
        let held = std::thread::scope(|s| {
            let workers: Vec<_> = (0..8)
                .map(|_| {
                    s.spawn(|| {
                        barrier.wait();
                        l.lock().unwrap().admit_growth(64 * MB, 0, true)
                    })
                })
                .collect();
            workers.into_iter().map(|w| w.join().unwrap()).collect::<Vec<_>>()
        });
        assert_eq!(held.iter().filter(|h| h.0).count(), 1);
        assert_eq!(held.iter().map(|h| h.1).sum::<u64>(), 64 * MB);
        let mut l = l.into_inner().unwrap();
        assert_eq!(l.growing, 64 * MB);
        // Its allocation returned with no heap made (the texture fitted): the room is back.
        l.grown(64 * MB);
        assert_eq!(l.admit_growth(64 * MB, 0, true), (true, 64 * MB));
    }

    #[test]
    fn a_heap_made_past_the_target_is_counted_once_made() {
        let f = figures(90 * MB, 356 * MB);
        let mut l = look(Some(f));
        // Refused: nothing held. The allocator made it all the same.
        assert_eq!(l.admit_growth(64 * MB, 0, true), (false, 0));
        assert_eq!(l.growing, 0);
        let limit = f.budget / 10 * 8;
        assert!(l.admit(limit - 90 * MB - 64 * MB + 1, Some(64 * MB)).is_none());
        assert!(l.admit(limit - 90 * MB - 64 * MB, Some(64 * MB)).is_some());
        assert_eq!(l.admit_growth(1, 64 * MB, true), (false, 0));
    }

    #[test]
    fn growth_outlasts_a_look_and_copies_do_not() {
        let f = figures(0, 356 * MB);
        let mut l = look(Some(f));
        assert!(l.admit(30 * MB, Some(0)).is_some());
        assert_eq!(l.admit_growth(64 * MB, 0, true), (true, 64 * MB));
        // A look while the heap is being made: the copies are in its use, the heap in neither
        // its use nor its heaps, so it stays held.
        l.sample(Some(figures(30 * MB, 356 * MB)), 0);
        assert_eq!((l.placed, l.growing), (0, 64 * MB));
        assert_eq!(l.admit_growth(64 * MB, 0, true), (false, 0));
        assert_eq!(l.admit_growth(6 * MB, 0, true), (true, 6 * MB));
        l.grown(6 * MB);
        // Made after the look: in the allocator's count past the look's heaps.
        l.grown(64 * MB);
        assert_eq!(l.admit_growth(6 * MB, 64 * MB, true), (true, 6 * MB));
        assert_eq!(l.admit_growth(1, 64 * MB, true), (false, 0));
        l.grown(6 * MB);
        // The next look has it in its use and its heaps: counted there alone.
        l.sample(Some(figures(94 * MB, 356 * MB)), 64 * MB);
        assert_eq!(l.admit_growth(6 * MB, 64 * MB, true), (true, 6 * MB));
        // A heap freed since the look takes nothing off the sum.
        assert_eq!(l.admit_growth(1, 0, true), (false, 0));
        // One returned twice, or never held, takes nothing off another's.
        l.grown(u64::MAX);
        assert_eq!(l.growing, 0);
    }

    #[test]
    fn with_no_figures_heaps_grow_and_nothing_is_held() {
        let mut l = look(None);
        assert_eq!(l.admit_growth(u64::MAX, u64::MAX, true), (true, 0));
        assert_eq!(l.admit_growth(64 * MB, 0, false), (true, 0));
        assert_eq!(l.growing, 0);
        // Growth held under figures is still returned after a look without them.
        l.sample(Some(figures(0, 356 * MB)), 0);
        assert_eq!(l.admit_growth(64 * MB, 0, true), (true, 64 * MB));
        l.sample(None, 0);
        assert_eq!(l.admit_growth(1 << 40, 0, true), (true, 0));
        l.grown(64 * MB);
        assert_eq!(l.growing, 0);
    }

    #[test]
    fn sums_past_64_bits_are_refused_and_count_nothing() {
        let mut l = look(Some(figures(0, u64::MAX)));
        assert_eq!(l.admit_growth(8, 0, true), (true, 8));
        // The heaps' growth with what is growing, and a copy with either.
        assert_eq!(l.admit_growth(1, u64::MAX, true), (false, 0));
        assert!(l.admit(1, Some(u64::MAX)).is_none());
        assert!(l.admit(u64::MAX - 7, Some(0)).is_none());
        assert_eq!((l.placed, l.growing), (0, 8));
        assert_eq!(l.admit_growth(u64::MAX, 0, true), (false, 0));
        assert_eq!(l.growing, 8);
    }

    #[test]
    fn a_copy_refused_for_the_heaps_growth_is_counted_nowhere() {
        // The caller's path ([`place_by`]) against a look whose heaps grew by 70 since it: a
        // copy the budget refuses for them leaves the caller's count as it was (the caller
        // then keeps its copy in the PC's memory), and one not made gives its room back.
        let f = figures(0, 100);
        let l = std::sync::Mutex::new(look(Some(f)));
        let taken = AtomicU64::new(0);
        let on = |size: u64, made: bool| {
            place_by(&taken, 1000, size, |b| l.lock().unwrap().admit(b, Some(70)), |p| l.lock().unwrap().give_back(p), || made.then_some(()))
        };
        assert_eq!(on(11, true), Err(NotPlaced::Budget));
        assert_eq!((taken.load(Relaxed), l.lock().unwrap().placed), (0, 0));
        assert_eq!(on(10, false), Err(NotPlaced::NotMade));
        assert_eq!((taken.load(Relaxed), l.lock().unwrap().placed), (0, 0));
        assert_eq!(on(10, true), Ok(()));
        assert_eq!((taken.load(Relaxed), l.lock().unwrap().placed), (10, 10));
        assert_eq!(on(1, true), Err(NotPlaced::Budget));
    }

    #[test]
    fn heap_growth_counts_the_copies_placed_since_the_look() {
        // A target of 100 MB (a budget of 356 less its least margin of 256), none in use.
        let mb = 1u64 << 20;
        let f = figures(0, 356 * mb);
        assert_eq!(f.target(), 100 * mb);
        // 60 MB of copies and a heap of 64: past the target together, under it apart.
        assert!(!growth_fits(f, 60 * mb, 0, 64 * mb));
        assert!(growth_fits(f, 0, 0, 64 * mb));
        assert!(growth_fits(f, 36 * mb, 0, 64 * mb));
        assert!(!growth_fits(f, 36 * mb + 1, 0, 64 * mb));
        // The heaps' own growth since the look and the copies, each counted once.
        assert!(growth_fits(f, 20 * mb, 16 * mb, 64 * mb));
        assert!(!growth_fits(f, 20 * mb, 16 * mb + 1, 64 * mb));
        // Sums past 64 bits do not fit.
        assert!(!growth_fits(f, u64::MAX, 0, 1));
        assert!(!growth_fits(f, 0, u64::MAX, 1));
        assert!(!growth_fits(figures(u64::MAX, u64::MAX), 0, 0, 1));
    }
}

#[cfg(test)]
mod reserve_tests {
    use super::*;
    use crate::caps::Switch;

    const MB: u64 = 1 << 20;

    #[test]
    fn a_card_is_called_small_by_its_own_memory_alone() {
        assert!([4_080, 6_128, 7_167].iter().all(|&mb| small_own(mb, false)));
        assert!([0, 7_168, 8_150, 16_300].iter().all(|&mb| !small_own(mb, false)));
        assert!(!small_own(512, true) && !small_own(6_128, true));
    }

    #[test]
    fn small_cards_reserve_by_default_and_larger_ones_do_not() {
        // An RX 5700 XT's budget, a 6 GB card's, a 10 GB card's (about 9 GiB), a launch's 7 GB.
        for budget in [7_300 * MB, 5_800 * MB, 9_300 * MB, 7_168 * MB] {
            assert!(reserve_for(Switch::Auto, false, budget), "{} MB", budget >> 20);
        }
        for budget in [10 << 30, 11_200 * MB, 31_000 * MB, 0] {
            assert!(!reserve_for(Switch::Auto, false, budget), "{} MB", budget >> 20);
        }
    }

    #[test]
    fn the_switch_turns_it_off_or_on_and_never_on_shared_memory() {
        assert!(!reserve_for(Switch::Off, false, 7_300 * MB));
        assert!(reserve_for(Switch::On, false, 31_000 * MB));
        assert!(reserve_for(Switch::On, false, 0));
        // A card whose memory is the PC's: never, whatever is asked.
        assert!(!reserve_for(Switch::Auto, true, 2_000 * MB));
        assert!(!reserve_for(Switch::On, true, 2_000 * MB));
    }

    #[test]
    fn the_target_is_the_budget_at_most_what_can_be_reserved() {
        assert_eq!(reserve_target(7_300 * MB, 0, 7_300 * MB), 7_300 * MB);
        assert_eq!(reserve_target(3_600 * MB, 0, 7_300 * MB), 3_600 * MB);
        // A launch's budget under the system's.
        assert_eq!(reserve_target(15_000 * MB, 0, 7_168 * MB), 7_168 * MB);
        // What is held already is not taken down by room counted net of it; still at most the budget.
        assert_eq!(reserve_target(100 * MB, 3_600 * MB, 7_300 * MB), 3_600 * MB);
        assert_eq!(reserve_target(100 * MB, 7_300 * MB, 7_000 * MB), 7_000 * MB);
        assert_eq!(reserve_target(0, 0, 7_300 * MB), 0);
    }

    #[test]
    fn it_is_set_again_on_a_change_of_64_mb_or_when_the_system_holds_less() {
        assert!(reserve_due(7_000 * MB, None, 0));
        // Nothing can be reserved: what is held stays.
        assert!(!reserve_due(0, None, 0));
        assert!(!reserve_due(0, Some(7_000 * MB), 7_000 * MB));
        // Small moves either way.
        assert!(!reserve_due(7_000 * MB, Some(7_000 * MB), 7_000 * MB));
        assert!(!reserve_due(7_063 * MB, Some(7_000 * MB), 7_000 * MB));
        assert!(!reserve_due(6_937 * MB, Some(7_000 * MB), 7_000 * MB));
        // 64 MB or more.
        assert!(reserve_due(7_064 * MB, Some(7_000 * MB), 7_000 * MB));
        assert!(reserve_due(6_936 * MB, Some(7_000 * MB), 7_000 * MB));
        // The system holds 64 MB less than the target.
        assert!(reserve_due(7_000 * MB, Some(7_000 * MB), 6_936 * MB));
        assert!(!reserve_due(7_000 * MB, Some(7_000 * MB), 6_937 * MB));
    }

    #[test]
    fn the_layers_budget_is_the_launchs_where_lower() {
        assert_eq!(budget_of(7_300 * MB, 0), 7_300 * MB);
        assert_eq!(budget_of(31_000 * MB, 7_168 * MB), 7_168 * MB);
        assert_eq!(budget_of(7_300 * MB, 12_000 * MB), 7_300 * MB);
        assert_eq!(budget_of(0, 7_168 * MB), 7_168 * MB);
        assert_eq!(budget_of(0, 0), 0);
    }
}
