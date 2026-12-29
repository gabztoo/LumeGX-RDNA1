//! `LARP_SMALL_KEEP=1` (every card), `auto` (RX 5000 and RX 6000 alone) or `rx5000` (those alone); off by default
//! ([`UNSET`]). Small committed resources, whoever made them, do not give their memory back when they end: they are
//! parked here, and the report of a lost card is told so (`crate::bufferbook::kept`).
//!
//! A committed resource of up to 64 KiB is an allocation of its own, and its addresses are unmapped as it ends.
//! RX 5000 cards were lost with page faults at the lowest such addresses, in versions 1.0.12 to 1.0.14, also with
//! frame generation off; some, and an RX 6600, at small things that had ended 186 to 5,476 frames before.
//! [`crate::smallpool`] keeps the addresses of textures the title fills. Left are the
//! title's small targets, what shaders write, textures made before their bytes were there, the layer's own small
//! buffers, and those of the libraries that use our device (upscalers, frame generation).
//! What reads the addresses is not known. This takes the page fault away, not the reader, which then finds old bytes.
//!
//! **How the end is seen.** A share of our own is taken as the resource is made. Once a second ([`second`]) each one
//! is asked how many shares it has: one is ours alone, and nobody else can take another from then on.
//!
//! **Never used again for another.** What is parked holds old bytes and old compression data, and a new resource
//! must read as zeros. Handing it out would need a clear ahead of its first use (dark blocks were seen without).
//!
//! **The limits.** The first ended on the card stay for the run, [`FIRST`] bytes or [`FIRST_MOST`] things: they have the lowest
//! addresses, where most faults of this kind lay. Of the others so many bytes and things are held as [`later`]
//! says; past either the longest parked go, few a second also where the limit falls ([`gone_now`]; cards were lost
//! where many small things ended together), behind the submissions under way ([`crate::host::retire`]). While
//! Windows is short of memory, or the card's use is over its budget, the limit is [`SHORT`].
//!
//! **A frame reset of the title's** (a changed upscaler, its mode, anti-aliasing) ends some hundred small things at
//! once, and all four RX 5000 losses of 1.0.14 of this kind that came after the first minute came 42 s to 18 minutes
//! after one. So what ends in one ([`reset`]) has a store of its own ([`Keeper::resets`]), which play does not push
//! out and which stays while memory is short: of the last resets as much as [`RESETS`] says. What is past that joins
//! the others.
//!
//! **What one counts.** Its own bytes in steps of 4 KiB, but [`LARGE`] past half a place ([`counted`]): so an R9700
//! and an RX 5700 XT take them ([`measured`]). The device says 64 KiB for each. What other cards take is not known,
//! and their limit by number is for that: if each took 64 KiB there, all that is held would take 64 MB, as by the
//! bytes.
//!
//! A library's object without a name gets one that says which module asked for it, for the report of a lost card.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4};
use windows::core::Interface;

use crate::amdgen::AmdGen;
use crate::smallpool::PLACE;

/// Kept for the run.
const FIRST: u64 = 16 << 20;
const FIRST_MOST: usize = 256;
/// Held of the later ones while Windows is short of memory or the card is over its budget.
const SHORT: Limit = Limit { bytes: 8 << 20, things: 384 };
/// Held of what ended in frame resets, and where what one takes is not measured.
const RESETS: Limit = Limit { bytes: 16 << 20, things: 1024 };
const RESETS_UNMEASURED: Limit = Limit { bytes: 16 << 20, things: 512 };
/// How long after a reset let its things go one that is found ended counts as its: what waits for lists in the air,
/// an upscaler's context or frame generation goes a little later.
const RESET_FOR: std::time::Duration = std::time::Duration::from_secs(5);

/// Given back in a second, and the part of what is over the limit that goes in one if that is more.
const A_SECOND: usize = 32;
const A_PART: usize = 30;

/// How many go now of `over` past the limit. With the part, what is over it stays bounded however many end: 50 a
/// second settle at 1,500 over.
fn gone_now(over: usize) -> usize {
    over.min(A_SECOND.max(over / A_PART))
}
/// What a thing on the card counts whose bytes are more than half a place: a buffer of 64 KiB took this (R9700).
const LARGE: u64 = 256 << 10;
/// Held of the later ones unless `LARP_SMALL_KEEP_MB` and `LARP_SMALL_KEEP_MOST` say otherwise.
const LATER_MB: u64 = 48;
const LATER_MOST: usize = 768;
/// The same where what one takes was measured: the bytes are the limit then, and this one for small ones alone.
const LATER_MOST_MEASURED: usize = 3072;

/// Whether a small thing was seen to take its own size on such a card.
fn measured(generation: Option<AmdGen>) -> bool {
    matches!(generation, Some(AmdGen::Rdna1 | AmdGen::Rdna4))
}

/// How much is held of the later ones: both hold.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Limit {
    bytes: u64,
    things: usize,
}

/// What `LARP_SMALL_KEEP` is taken for where it is not set. (On for the cards that were lost and measured: `rx5000`.)
const UNSET: &str = "0";

/// Whether to keep: `asked` is `LARP_SMALL_KEEP`'s value. (Its other words are `crate::smallmem`'s, for tests.)
fn wanted(asked: Option<&str>, generation: Option<AmdGen>) -> bool {
    match asked.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("1" | "on" | "true" | "yes") => true,
        Some("auto") => matches!(generation, Some(AmdGen::Rdna1 | AmdGen::Rdna2)),
        Some("rx5000") => generation == Some(AmdGen::Rdna1),
        _ => false,
    }
}

/// Why it is on or off, for the log: `set` is the switch's value, none where it is not set.
fn reason(set: Option<&str>, generation: Option<AmdGen>) -> String {
    let asked = set.unwrap_or(UNSET).trim().to_ascii_lowercase();
    let by = if set.is_some() { "the switch says" } else { "not set, which is" };
    let card = generation.map_or("not a known AMD one", AmdGen::name);
    match asked.as_str() {
        "auto" | "rx5000" => format!("{by} {asked}, by the card, which is {card}"),
        "1" | "on" | "true" | "yes" => format!("{by} {asked}, every card"),
        "0" => format!("{by} 0"),
        "all" | "ours" | "libraries" | "buffers" | "textures" => format!("{by} {asked}, the test that gives nothing of these back"),
        _ => format!("{by} {asked}, which is no value of it"),
    }
}

/// The later ones' limit for the values of `LARP_SMALL_KEEP_MB` and `LARP_SMALL_KEEP_MOST`, `usual` things unasked.
fn limit(mb: Option<&str>, most: Option<&str>, usual: usize) -> Limit {
    let read = |asked: Option<&str>| asked.and_then(|v| v.trim().parse::<u64>().ok());
    Limit {
        bytes: read(mb).unwrap_or(LATER_MB).min(1024) << 20,
        things: read(most).map_or(usual, |n| n.min(1 << 16) as usize),
    }
}

static ON: AtomicBool = AtomicBool::new(false);
static MEASURED: AtomicBool = AtomicBool::new(false);

pub(crate) fn on() -> bool {
    ON.load(Relaxed)
}

/// Decides, once, while the device is new and no other thread has it. True: the creations are to come here.
pub(crate) fn prepare(device: &ID3D12Device) -> bool {
    let set = std::env::var("LARP_SMALL_KEEP").ok().filter(|v| !v.trim().is_empty());
    let asked = set.as_deref().unwrap_or(UNSET);
    let say = |on: bool, generation| {
        tracing::info!("small card memory: LARP_SMALL_KEEP is {} ({})", if on { "on" } else { "off" }, reason(set.as_deref(), generation));
    };
    if asked.trim() == "0" {
        say(false, None);
        return false;
    }
    // SAFETY: plain queries of a live device.
    let generation = unsafe {
        CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))
            .and_then(|f| f.EnumAdapterByLuid::<IDXGIAdapter1>(device.GetAdapterLuid()))
            .and_then(|a| a.GetDesc1())
            .ok()
            .map(|d| crate::amdgen::card_ids(&d))
            .filter(|ids| ids.0 == 0x1002)
            .and_then(|ids| crate::amdgen::generation(ids.1))
    };
    MEASURED.store(measured(generation), Relaxed);
    let on = wanted(Some(asked), generation);
    ON.store(on, Relaxed);
    say(on, generation);
    on
}

/// The line at the start: `hooked` of the device's 4 kinds of creation come here.
pub(crate) fn said(hooked: usize) {
    tracing::info!(
        hooked,
        first_mb = FIRST >> 20,
        first_most = FIRST_MOST,
        later_mb = later().bytes >> 20,
        later_most = later().things,
        "small card memory: what is at most 64 KB and has memory of its own stays when it ends (LARP_SMALL_KEEP)"
    );
}

fn later() -> Limit {
    static LATER: OnceLock<Limit> = OnceLock::new();
    *LATER.get_or_init(|| {
        let var = |name| std::env::var(name).ok();
        let usual = if MEASURED.load(Relaxed) { LATER_MOST_MEASURED } else { LATER_MOST };
        limit(var("LARP_SMALL_KEEP_MB").as_deref(), var("LARP_SMALL_KEEP_MOST").as_deref(), usual)
    })
}

/// What a resource takes, as counted here.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Size {
    bytes: u64,
    /// In the card's memory, not the PC's.
    card: bool,
}

/// What is alive, and what has ended: `T` a resource.
struct Keeper<T> {
    alive: Vec<(T, Size)>,
    first: Vec<T>,
    later: VecDeque<(T, Size)>,
    /// Ended in a frame reset.
    resets: VecDeque<(T, Size)>,
    /// The bytes of [`Keeper::first`], [`Keeper::later`] and [`Keeper::resets`], each in the PC's memory and the card's.
    first_bytes: [u64; 2],
    later_bytes: [u64; 2],
    reset_bytes: [u64; 2],
    /// Ended since the start, and given back at the limit.
    ended: u64,
    given: u64,
    /// The most bytes held at once.
    most: u64,
}

impl<T> Keeper<T> {
    const fn new() -> Keeper<T> {
        Keeper { alive: Vec::new(), first: Vec::new(), later: VecDeque::new(), resets: VecDeque::new(), first_bytes: [0; 2], later_bytes: [0; 2], reset_bytes: [0; 2], ended: 0, given: 0, most: 0 }
    }

    /// What `over` says has ended did so in a frame reset: into [`Keeper::resets`], of which `limit` is held.
    fn sweep_reset(&mut self, limit: Limit, over: impl Fn(&T) -> bool) {
        let mut i = 0;
        while i < self.alive.len() {
            if !over(&self.alive[i].0) {
                i += 1;
                continue;
            }
            let (ended, size) = self.alive.swap_remove(i);
            self.ended += 1;
            self.reset_bytes[usize::from(size.card)] += size.bytes;
            self.resets.push_back((ended, size));
        }
        while (self.reset_bytes.iter().sum::<u64>() > limit.bytes || self.resets.len() > limit.things)
            && let Some((longest, size)) = self.resets.pop_front()
        {
            self.reset_bytes[usize::from(size.card)] -= size.bytes;
            self.later_bytes[usize::from(size.card)] += size.bytes;
            self.later.push_back((longest, size));
        }
        self.most = self.most.max(self.held().iter().sum());
    }

    /// Parks what `over` says has ended; of the longest parked past `limit` so many as [`gone_now`]
    /// says, for the caller to let go.
    fn sweep(&mut self, limit: Limit, over: impl Fn(&T) -> bool) -> Vec<T> {
        let mut i = 0;
        while i < self.alive.len() {
            if !over(&self.alive[i].0) {
                i += 1;
                continue;
            }
            let (ended, size) = self.alive.swap_remove(i);
            self.ended += 1;
            if size.card
                && self.first.len() < FIRST_MOST
                && self.first_bytes.iter().sum::<u64>() + size.bytes <= FIRST {
                self.first_bytes[usize::from(size.card)] += size.bytes;
                self.first.push(ended);
            } else {
                self.later_bytes[usize::from(size.card)] += size.bytes;
                self.later.push_back((ended, size));
            }
        }
        let mut bytes = self.later_bytes.iter().sum::<u64>();
        let mut over = 0;
        while over < self.later.len() && (bytes > limit.bytes || self.later.len() - over > limit.things) {
            bytes -= self.later[over].1.bytes;
            over += 1;
        }
        let mut gone = Vec::with_capacity(gone_now(over));
        for (longest, size) in self.later.drain(..gone_now(over)) {
            self.later_bytes[usize::from(size.card)] -= size.bytes;
            gone.push(longest);
        }
        self.given += gone.len() as u64;
        self.most = self.most.max(self.held().iter().sum());
        gone
    }

    /// The bytes held, in the PC's memory and the card's.
    fn held(&self) -> [u64; 2] {
        [0, 1].map(|i| self.first_bytes[i] + self.later_bytes[i] + self.reset_bytes[i])
    }
}

static KEEPER: Mutex<Keeper<ID3D12Resource>> = Mutex::new(Keeper::new());

fn keeper() -> std::sync::MutexGuard<'static, Keeper<ID3D12Resource>> {
    KEEPER.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the device says a texture like `texture` of `desc` takes, and its texels' own bytes, asked once a shape.
fn texture_takes(texture: &ID3D12Resource, desc: &D3D12_RESOURCE_DESC) -> Option<[u64; 2]> {
    type Shape = (i32, u64, u32, u32, i32, u32, i32);
    static KNOWN: Mutex<Option<HashMap<Shape, [u64; 2]>>> = Mutex::new(None);
    let shape = (
        desc.Dimension.0,
        desc.Width,
        desc.Height,
        u32::from(desc.DepthOrArraySize) << 16 | u32::from(desc.MipLevels),
        desc.Format.0,
        desc.SampleDesc.Count,
        desc.Flags.0,
    );
    let known = || KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&takes) = known().get_or_insert_default().get(&shape) {
        return Some(takes);
    }
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: plain queries of live objects.
    let device = unsafe { texture.GetDevice(&mut device) }.ok().and(device)?;
    let takes = shape_takes(&device, desc);
    known().get_or_insert_default().insert(shape, takes);
    Some(takes)
}

/// [`texture_takes`], asked of `device`. Depth and more samples than one: the texels count what the device says.
fn shape_takes(device: &ID3D12Device, desc: &D3D12_RESOURCE_DESC) -> [u64; 2] {
    // SAFETY: a plain query of a live device.
    let said = unsafe { device.GetResourceAllocationInfo(0, &[*desc]) }.SizeInBytes;
    let layers = if desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D { 1 } else { u32::from(desc.DepthOrArraySize) };
    let parts = layers * u32::from(desc.MipLevels);
    let plain = desc.Flags.0 & D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL.0 == 0 && desc.SampleDesc.Count == 1;
    // (No levels given: as many as it has. And no more parts than places for the answers.)
    if !plain || !(1..=PARTS as u32).contains(&parts) {
        return [said, said];
    }
    let mut lays = [D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); PARTS];
    let (mut rows, mut row) = ([0u32; PARTS], [0u64; PARTS]);
    // SAFETY: a plain query; each output has room for `parts` answers.
    unsafe {
        device.GetCopyableFootprints(desc, 0, parts, 0, Some(lays.as_mut_ptr()), Some(rows.as_mut_ptr()), Some(row.as_mut_ptr()), None);
    }
    let texels = (0..parts as usize)
        .map(|i| u64::from(rows[i]).saturating_mul(row[i]).saturating_mul(u64::from(lays[i].Footprint.Depth)))
        .fold(0, u64::saturating_add);
    [said, texels.min(said)]
}

/// The most levels and layers of a small texture whose texels are counted.
const PARTS: usize = 64;

/// What a thing of `bytes` of its own counts.
fn counted(bytes: u64, card: bool) -> Size {
    let steps = bytes.max(1).next_multiple_of(4 << 10);
    Size { bytes: if card && steps > PLACE / 2 { steps.max(LARGE) } else { steps }, card }
}

/// What the resource counts, if it is a small one.
fn size_of(resource: &ID3D12Resource) -> Option<Size> {
    // SAFETY: a plain query of a live object.
    let desc = unsafe { resource.GetDesc() };
    let bytes = if desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
        Some(desc.Width).filter(|&bytes| bytes <= PLACE)?
    } else {
        // (Half a byte a texel at the least: a larger one need not be asked about.)
        if desc.Width * u64::from(desc.Height) * u64::from(desc.DepthOrArraySize) > 2 * PLACE {
            return None;
        }
        texture_takes(resource, &desc).filter(|[said, _]| *said <= PLACE)?[1]
    };
    let mut heap = D3D12_HEAP_PROPERTIES::default();
    // SAFETY: a plain query of a live object. (Refused: taken for one on the card, which counts more.)
    let known = unsafe { resource.GetHeapProperties(Some(&mut heap), None) }.is_ok();
    let pc = known
        && (heap.Type == D3D12_HEAP_TYPE_UPLOAD
            || heap.Type == D3D12_HEAP_TYPE_READBACK
            || heap.Type == D3D12_HEAP_TYPE_CUSTOM && heap.MemoryPoolPreference == D3D12_MEMORY_POOL_L0);
    Some(counted(bytes, !pc))
}

/// What the committed `resource`, made just now, counts, if it is for this module.
pub(crate) fn takes(resource: &ID3D12Resource) -> Option<Size> {
    if on() { size_of(resource) } else { None }
}

/// `resource`, which [`takes`], is kept from now on; `by`: the code that asked for it, `ours`: this program did.
pub(crate) fn keep(resource: ID3D12Resource, size: Size, by: &str, ours: bool) {
    if !ours {
        // SAFETY: a plain query of a live object.
        let desc = unsafe { resource.GetDesc() };
        // (Before the library names it itself, if it does.)
        crate::host::name(&resource, || {
            format!("a library's {}x{} f{} flags {:#x}, asked by {by}", desc.Width, desc.Height, desc.Format.0, desc.Flags.0)
        });
    }
    keeper().alive.push((resource, size));
}

/// The shares of `resource`, ours among them.
fn shares(resource: &ID3D12Resource) -> u32 {
    let object = resource.as_raw();
    // SAFETY: a live COM object: its first word points at a table that begins with `IUnknown`'s methods. The share
    // taken is given back at once.
    unsafe {
        let table = *object.cast::<*const windows::core::IUnknown_Vtbl>();
        ((*table).AddRef)(object);
        ((*table).Release)(object)
    }
}

/// Whether nobody but us has `resource` any more, asked of what counts as alive: if so it is parked, and the lost card's
/// report is told.
fn ended(resource: &ID3D12Resource) -> bool {
    let over = shares(resource) == 1;
    if over {
        crate::bufferbook::kept(resource);
    }
    over
}

/// Of the later ones so much is held now: `short` of memory, the PC or the card, no more than [`SHORT`].
fn limit_now(usual: Limit, short: bool) -> Limit {
    if short { Limit { bytes: usual.bytes.min(SHORT.bytes), things: usual.things.min(SHORT.things) } } else { usual }
}

/// Until when what is found ended counts as a frame reset's.
static RESET_UNTIL: Mutex<Option<std::time::Instant>> = Mutex::new(None);

/// The title's frame reset let its things go just now ([`crate::poolheap::pool_reserved`]).
pub(crate) fn reset() {
    if on() {
        *RESET_UNTIL.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now() + RESET_FOR);
        sweep_reset();
    }
}

fn sweep_reset() {
    let limit = if MEASURED.load(Relaxed) { RESETS } else { RESETS_UNMEASURED };
    keeper().sweep_reset(limit, ended);
}

/// Whether a reset was so lately that what ends is taken for its.
fn in_reset() -> bool {
    let mut until = RESET_UNTIL.lock().unwrap_or_else(|e| e.into_inner());
    if until.is_some_and(|t| std::time::Instant::now() >= t) {
        *until = None;
    }
    until.is_some()
}

/// Once a second: what has ended is parked, and what is past the limit goes. `over`: the card's use is over its budget.
pub(crate) fn second(over: bool) {
    if !on() {
        return;
    }
    if in_reset() {
        sweep_reset();
    }
    let limit = limit_now(later(), over || crate::commitmem::tight());
    let past = keeper().sweep(limit, ended);
    if past.is_empty() {
        return;
    }
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        tracing::info!(
            limit_mb = limit.bytes >> 20,
            limit_things = limit.things,
            a_second = A_SECOND,
            "small card memory: the limit is reached, from now on the longest kept go, so many a second or a thirtieth of what is over it (said once; LARP_SMALL_KEEP_MB, LARP_SMALL_KEEP_MOST)"
        );
    });
    // (Out of the lock.)
    for old in past {
        crate::host::retire(old);
    }
}

/// For the memory line.
pub(crate) fn line() -> Option<String> {
    on().then(|| {
        let k = keeper();
        let mb = |bytes: u64| bytes as f64 / 1048576.0;
        let [pc, card] = k.held();
        format!(
            "small things with memory of their own (LARP_SMALL_KEEP): {} alive, {} ended and kept, {} of them of frame resets ({:.1} MB on the card by their own \
             bytes, {:.1} MB in the PC's memory, at most {:.1} together), {} ended since the start, {} given back at the limit",
            k.alive.len(),
            k.first.len() + k.later.len() + k.resets.len(),
            k.resets.len(),
            mb(card),
            mb(pc),
            mb(k.most),
            k.ended,
            k.given
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_says_why() {
        assert_eq!(reason(None, None), "not set, which is 0");
        assert_eq!(reason(Some(" 0"), Some(AmdGen::Rdna1)), "the switch says 0");
        assert_eq!(reason(Some("1"), None), "the switch says 1, every card");
        assert_eq!(reason(Some("RX5000"), Some(AmdGen::Rdna1)), "the switch says rx5000, by the card, which is RDNA 1 (RX 5000)");
        assert_eq!(reason(Some("auto"), None), "the switch says auto, by the card, which is not a known AMD one");
        assert_eq!(reason(Some("ja"), None), "the switch says ja, which is no value of it");
    }

    #[test]
    fn which_cards_keep() {
        for unset in [None, Some(""), Some("0"), Some("off"), Some("textures"), Some("all")] {
            assert!(!wanted(unset, Some(AmdGen::Rdna1)), "{unset:?}");
        }
        assert!(wanted(Some("1"), None) && wanted(Some(" ON "), Some(AmdGen::Rdna4)));
        // The cards that were lost this way.
        for (generation, on) in [(AmdGen::Rdna1, true), (AmdGen::Rdna2, true), (AmdGen::Rdna3, false), (AmdGen::Rdna4, false)] {
            assert_eq!(wanted(Some("auto"), Some(generation)), on);
        }
        assert!(!wanted(Some("auto"), None));
        // The word for a default: the cards that were lost and measured, no other.
        for (generation, on) in [(AmdGen::Rdna1, true), (AmdGen::Rdna2, false), (AmdGen::Rdna3, false), (AmdGen::Rdna4, false)] {
            assert_eq!(wanted(Some("RX5000"), Some(generation)), on);
        }
        assert!(!wanted(Some("rx5000"), None) && !wanted(Some(UNSET), Some(AmdGen::Rdna1)));
    }

    #[test]
    fn the_limits_are_read() {
        let of = |mb, most| {
            let l = limit(mb, most, LATER_MOST);
            (l.bytes >> 20, l.things)
        };
        assert_eq!(of(None, None), (48, 768));
        assert_eq!(limit(None, None, LATER_MOST_MEASURED).things, 3072);
        // By what the card was measured to take.
        for (generation, known) in [(AmdGen::Rdna1, true), (AmdGen::Rdna2, false), (AmdGen::Rdna3, false), (AmdGen::Rdna4, true)] {
            assert_eq!(measured(Some(generation)), known);
        }
        assert!(!measured(None));
        assert_eq!(of(Some(" 8 "), Some("3072")), (8, 3072));
        assert_eq!(of(Some("0"), Some("0")), (0, 0));
        assert_eq!(of(Some("x"), Some("")), (48, 768));
        assert_eq!(of(Some("99999"), Some("9999999")), (1024, 65536));
    }

    #[test]
    fn what_one_counts_is_what_the_cards_took() {
        let kb = |bytes, card| counted(bytes, card).bytes >> 10;
        // Buffers of 256 bytes, 4 KiB and 64 KiB; 256x1 and 32x32 texels of 16 bytes, 64x64 of 8.
        assert_eq!([256, 4 << 10, 64 << 10, 256 * 16, 32 * 32 * 16, 64 * 64 * 8].map(|b| kb(b, true)), [4, 4, 256, 4, 16, 32]);
        assert_eq!((kb(0, true), kb(256, false), kb(PLACE, false)), (4, 4, 64));
        // By bytes, and by number if the driver took a whole place for each: 64 MB either way.
        assert_eq!(FIRST + (LATER_MB << 20), 64 << 20);
        assert_eq!((FIRST_MOST + LATER_MOST) as u64 * PLACE, 64 << 20);
    }

    #[test]
    fn a_texture_counts_its_texels() {
        use windows::Win32::Graphics::Dxgi::Common::*;
        let Some(host) = crate::host::host() else { return };
        let desc = |width, height, layers, levels, format, flags| D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: width,
            Height: height,
            DepthOrArraySize: layers,
            MipLevels: levels,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: flags,
            ..Default::default()
        };
        let none = D3D12_RESOURCE_FLAG_NONE;
        let texels = |d: D3D12_RESOURCE_DESC| shape_takes(&host.device, &d)[1];
        assert_eq!(texels(desc(15, 9, 1, 1, DXGI_FORMAT_R32G32B32A32_FLOAT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)), 15 * 9 * 16);
        assert_eq!(texels(desc(32, 32, 2, 1, DXGI_FORMAT_R8G8B8A8_UNORM, none)), 2 * 32 * 32 * 4);
        assert_eq!(texels(desc(8, 8, 1, 4, DXGI_FORMAT_R8_UNORM, none)), 64 + 16 + 4 + 1);
        // Blocks of 4x4 texels.
        assert_eq!(texels(desc(128, 128, 1, 1, DXGI_FORMAT_BC1_UNORM, none)), 128 * 128 / 2);
        // Depth, and a texture of more parts than are looked at: what the device says.
        for d in [desc(32, 32, 1, 1, DXGI_FORMAT_D32_FLOAT, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL), desc(4, 4, 65, 1, DXGI_FORMAT_R8_UNORM, none)] {
            let [said, texels] = shape_takes(&host.device, &d);
            assert!(said >= PLACE && texels == said, "{said} {texels}");
        }
    }

    const ONE: Size = Size { bytes: 4 << 10, card: true };
    const BIG: Size = Size { bytes: LARGE, card: true };

    fn bytes(bytes: u64) -> Limit {
        Limit { bytes, things: usize::MAX }
    }

    #[test]
    fn the_first_stay_and_of_the_later_the_longest_kept_go() {
        let first = (FIRST / LARGE) as u32;
        let mut k = Keeper::new();
        k.alive.extend((0..first + 10).map(|n| (n, BIG)));
        // Nothing has ended.
        assert!(k.sweep(bytes(0), |_| false).is_empty());
        assert_eq!((k.alive.len() as u32, k.ended), (first + 10, 0));
        // The first ones fill what stays for good.
        assert!(k.sweep(bytes(0), |&n| n < first).is_empty());
        assert_eq!((k.first.len() as u32, k.later.len(), k.alive.len()), (first, 0, 10));
        // Room for four later ones.
        for n in first..first + 6 {
            let gone = k.sweep(bytes(4 * LARGE), |&m| m == n);
            assert_eq!(gone, if n < first + 4 { vec![] } else { vec![n - 4] });
        }
        assert_eq!((k.ended, k.given, k.first.len() as u32), (u64::from(first) + 6, 2, first));
        // A smaller limit takes the rest down, never the first ones.
        assert_eq!(k.sweep(bytes(0), |_| false).len(), 4);
        assert_eq!((k.first.len() as u32, k.most, k.held()), (first, FIRST + 4 * LARGE, [0, FIRST]));
    }

    #[test]
    fn small_ones_are_held_by_number_too() {
        let limit = Limit { bytes: LATER_MB << 20, things: 5 };
        let mut k = Keeper::new();
        k.alive.extend((0..FIRST_MOST + 5).map(|n| (n, ONE)));
        assert!(k.sweep(limit, |_| true).is_empty());
        assert_eq!((k.first.len(), k.later.len()), (FIRST_MOST, 5));
        let held: Vec<usize> = k.later.iter().map(|l| l.0).collect();
        k.alive.push((9999, ONE));
        assert_eq!(k.sweep(limit, |_| true), held[..1]);
        assert_eq!((k.first.len(), k.later.len(), k.later_bytes), (FIRST_MOST, 5, [0, 5 * ONE.bytes]));
    }

    #[test]
    fn a_limit_that_falls_lets_few_go_at_once() {
        let mut k = Keeper::new();
        k.alive.extend((0..FIRST_MOST).map(|n| (n, ONE)));
        assert!(k.sweep(bytes(0), |_| true).is_empty());
        assert_eq!(k.first.len(), FIRST_MOST);
        k.alive.extend((1000..1000 + LATER_MOST).map(|n| (n, ONE)));
        assert!(k.sweep(limit(None, None, LATER_MOST), |_| true).is_empty());
        assert_eq!(k.later.len(), LATER_MOST);
        // Short of memory from now on.
        let short = limit_now(limit(None, None, LATER_MOST), true);
        assert_eq!((short, limit_now(short, false)), (SHORT, SHORT));
        let mut sweeps = 0;
        while k.later.len() > SHORT.things {
            let gone = k.sweep(short, |_| true).len();
            assert!((1..=A_SECOND).contains(&gone), "{gone}");
            sweeps += 1;
        }
        assert_eq!((sweeps, k.later.len()), (12, SHORT.things));
        assert!(k.sweep(short, |_| true).is_empty());
        // A smaller limit that was asked for stays.
        let asked = limit(Some("2"), Some("10"), LATER_MOST);
        assert_eq!(limit_now(asked, true), asked);
    }

    #[test]
    fn the_first_places_are_for_things_on_the_card() {
        let mut k = Keeper::new();
        let pc = Size { bytes: 4 << 10, card: false };
        k.alive.extend((0..300).map(|n| (n, pc)));
        k.alive.extend((300..310).map(|n| (n, ONE)));
        assert!(k.sweep(limit(None, None, LATER_MOST), |_| true).is_empty());
        assert_eq!((k.first.len(), k.later.len()), (10, 300));
        assert!(k.first.iter().all(|&n| n >= 300));
        assert_eq!((k.first_bytes[0], k.later_bytes), (0, [300 * pc.bytes, 0]));
    }

    #[test]
    fn what_ends_in_a_reset_is_not_pushed_out_by_play() {
        let mut k = Keeper::new();
        // Play until the later ones are at their limit.
        k.alive.extend((0..FIRST_MOST + LATER_MOST).map(|n| (n, ONE)));
        assert!(k.sweep(limit(None, None, LATER_MOST), |_| true).is_empty());
        // A reset ends 200, and an hour of play 5,000 more; memory is short in the end.
        let of_reset = 10_000..10_200usize;
        k.alive.extend(of_reset.clone().map(|n| (n, ONE)));
        k.sweep_reset(RESETS, |n| of_reset.contains(n));
        for n in 20_000..25_000 {
            k.alive.push((n, ONE));
            assert!(k.sweep(SHORT, |_| true).iter().all(|n| !of_reset.contains(n)));
        }
        assert_eq!((k.resets.len(), k.reset_bytes), (200, [0, 200 * ONE.bytes]));
        assert_eq!(k.held()[1], (FIRST_MOST + k.later.len() + 200) as u64 * ONE.bytes);
        // The resets' store is full: the longest there join the others, none is let go here.
        let before = k.later.len();
        k.alive.extend((30_000..30_000 + RESETS.things).map(|n| (n, ONE)));
        k.sweep_reset(RESETS, |n| *n >= 30_000);
        assert_eq!((k.resets.len(), k.later.len()), (RESETS.things, before + 200));
        assert_eq!(k.later.back().map(|l| of_reset.contains(&l.0)), Some(true));
        // By bytes too.
        k.alive.push((99_999, Size { bytes: RESETS.bytes, card: true }));
        k.sweep_reset(RESETS, |n| *n == 99_999);
        assert_eq!((k.resets.len(), k.reset_bytes[1]), (1, RESETS.bytes));
    }

    #[test]
    fn fifty_a_second_for_ten_minutes_stay_bounded() {
        // By number, and by bytes where each counts much.
        for (size, limit, held) in [(ONE, limit(None, None, LATER_MOST), LATER_MOST), (BIG, bytes(LATER_MB << 20), ((LATER_MB << 20) / LARGE) as usize)] {
            let mut k = Keeper::new();
            let (mut n, mut most) = (0, 0);
            for _ in 0..600 {
                k.alive.extend((n..n + 50).map(|n| (n, size)));
                n += 50;
                let gone = k.sweep(limit, |_| true);
                // None that ended in a later second than one still held.
                assert!(gone.len() <= 50 && gone.iter().all(|g| g / 50 <= k.later[0].0 / 50), "{}", gone.len());
                most = most.max(k.later.len());
            }
            assert!((held + 1400..=held + 1550).contains(&most), "{most} of {held}");
            // None more: down to the limit.
            for _ in 0..60 {
                k.sweep(limit, |_| true);
            }
            assert_eq!(k.later.len(), held);
        }
        assert_eq!([0, 5, 32, 384, 1000, 3000].map(gone_now), [0, 5, 32, 32, 33, 100]);
    }

    /// The whole way, as in play, in a process of its own (the switch and the hooks are a process's): a buffer made on
    /// the layer's device comes here, stays as it ends, and its address goes to nobody else.
    #[test]
    fn a_small_buffer_that_ended_keeps_its_address() {
        const NAME: &str = "smallkeep::tests::a_small_buffer_that_ended_keeps_its_address";
        if std::env::var_os("LARP_TEST_SMALL_KEEP").is_none() {
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([NAME, "--exact", "--nocapture"])
                .env("LARP_TEST_SMALL_KEEP", "1")
                .env("LARP_SMALL_KEEP", "1")
                .output()
                .unwrap();
            assert!(child.status.success(), "{}{}", String::from_utf8_lossy(&child.stdout), String::from_utf8_lossy(&child.stderr));
            return;
        }
        let Some(host) = crate::host::host() else { return };
        assert!(on());
        // SAFETY: a plain query of a live buffer.
        let address = |b: &ID3D12Resource| unsafe { b.GetGPUVirtualAddress() };
        let make = || host.uav_buffer(crate::hostmem::Pool::Bind, 1024).expect("a buffer");
        let first = make();
        let at = address(&first);
        assert!(keeper().alive.iter().any(|r| address(&r.0) == at));
        second(false);
        assert!(keeper().alive.iter().any(|r| address(&r.0) == at), "alive while the caller has it");
        drop(first);
        second(false);
        assert!(keeper().first.iter().any(|r| address(r) == at), "kept: {}", line().unwrap());
        assert_ne!(address(&make()), at);
    }

    /// On Windows' own software device: the count of shares tells the end of a resource, which then lives on here.
    #[test]
    fn a_resource_only_we_hold_has_one_share() {
        let Some(host) = crate::host::host() else { return };
        let buffer = |bytes: u64| {
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: bytes,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: plain creation.
            unsafe { host.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut made) }
                .expect("a buffer");
            made.expect("a buffer")
        };
        let little = buffer(1024);
        assert_eq!(size_of(&little), Some(ONE));
        assert_eq!(size_of(&buffer(PLACE + 1)), None);

        // SAFETY: a plain query.
        let at = unsafe { little.GetGPUVirtualAddress() };
        let mut k = Keeper::new();
        k.alive.push((little.clone(), ONE));
        assert_eq!(shares(&little), 2);
        assert!(k.sweep(bytes(1 << 20), |r| shares(r) == 1).is_empty());
        assert_eq!(k.alive.len(), 1);
        drop(little);
        assert!(k.sweep(bytes(1 << 20), |r| shares(r) == 1).is_empty());
        assert_eq!((k.alive.len(), k.first.len()), (0, 1));
        // SAFETY: as above, of the resource kept.
        assert_eq!(unsafe { k.first[0].GetGPUVirtualAddress() }, at);
    }
    /// What a small committed resource takes of the memory the system counts for this process, by kind: made, and let
    /// go. A measurement for [`counted`], with no work on the card. On the largest card with `LARP_TEST_ON_CARD=1`.
    #[test]
    #[ignore = "measures the card's memory"]
    fn what_a_small_resource_takes_of_the_card() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Dxgi::Common::*;
        use windows::Win32::Graphics::Dxgi::*;
        const N: u64 = 1000;
        if std::env::var("LARP_TEST_ON_CARD").as_deref() != Ok("1") {
            println!("not asked for (LARP_TEST_ON_CARD=1)");
            return;
        }
        // SAFETY: plain creations and queries on a device of this test's own.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
            let adapter = crate::uppack::largest_card(&factory);
            let about = adapter.GetDesc().unwrap();
            println!("{:04x}:{:04x} {}", about.VendorId, about.DeviceId, String::from_utf16_lossy(&about.Description).trim_end_matches('\0'));
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).unwrap();
            let device = device.unwrap();
            let adapter: IDXGIAdapter3 = adapter.cast().unwrap();
            let used = || {
                // (The system's count follows a moment later.)
                std::thread::sleep(std::time::Duration::from_millis(300));
                [DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL].map(|group| {
                    let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
                    adapter.QueryVideoMemoryInfo(0, group, &mut info).unwrap();
                    info.CurrentUsage as i64
                })
            };
            let desc = |texture: Option<(u64, u32, DXGI_FORMAT)>, bytes: u64, flags| D3D12_RESOURCE_DESC {
                Dimension: if texture.is_some() { D3D12_RESOURCE_DIMENSION_TEXTURE2D } else { D3D12_RESOURCE_DIMENSION_BUFFER },
                Width: texture.map_or(bytes, |t| t.0),
                Height: texture.map_or(1, |t| t.1),
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: texture.map_or(DXGI_FORMAT_UNKNOWN, |t| t.2),
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: if texture.is_some() { D3D12_TEXTURE_LAYOUT_UNKNOWN } else { D3D12_TEXTURE_LAYOUT_ROW_MAJOR },
                Flags: flags,
                ..Default::default()
            };
            let (none, uav) = (D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
            let target = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | uav;
            let (card, common) = (D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON);
            for (what, kind, state, desc) in [
                ("buffer 256 B", card, common, desc(None, 256, uav)),
                ("buffer 4 KB", card, common, desc(None, 4 << 10, uav)),
                ("buffer 64 KB", card, common, desc(None, 64 << 10, uav)),
                ("texture 256x1 RGBA32F", card, common, desc(Some((256, 1, DXGI_FORMAT_R32G32B32A32_FLOAT)), 0, none)),
                ("texture 32x32 RGBA32F", card, common, desc(Some((32, 32, DXGI_FORMAT_R32G32B32A32_FLOAT)), 0, none)),
                ("target 64x64 RG32F", card, common, desc(Some((64, 64, DXGI_FORMAT_R32G32_FLOAT)), 0, target)),
                ("read-back 256 B", D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, desc(None, 256, none)),
                ("upload 256 B", D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ, desc(None, 256, none)),
            ] {
                let said = device.GetResourceAllocationInfo(0, &[desc]).SizeInBytes;
                let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
                let before = used();
                let all: Vec<ID3D12Resource> = (0..N)
                    .map(|_| {
                        let mut made: Option<ID3D12Resource> = None;
                        device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made).unwrap();
                        made.unwrap()
                    })
                    .collect();
                let with = used();
                drop(all);
                let after = used();
                let each = |a: [i64; 2], b: [i64; 2]| [0, 1].map(|i| (a[i] - b[i]) as f64 / 1024.0 / N as f64);
                println!(
                    "{what}: the device says {} KB; each takes, in KB [card, PC]: {:.1?}; given back: {:.1?}",
                    said >> 10,
                    each(with, before),
                    each(with, after)
                );
            }
        }
    }
}
