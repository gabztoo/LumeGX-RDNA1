//! Which slots of the view heaps still show the address of a page fault, for the report of a lost card.
//!
//! A page fault in memory let go long before says that something still read it, and not by what way. If it was a view
//! that stayed in a slot, the slot shows the address yet as the report is written: the heap's memory is read then, slot
//! by slot, in the form the card has its views in (AMD's; other cards are left out). For each slot found the report says
//! whose it is, what it shows, and of a list's own slot which list had it, when it was taken and given back.
//!
//! **In play** only this is kept: two numbers as a list takes a run of slots and one as it gives it back ([`Runs`]).
//! Of the title's slots and the staged ones no times are kept. A title slot tells what it holds; a staged one is made
//! null before it is given back (`crate::descriptor::stage`), so one that shows something is in use or shows the
//! title's graphics heap.
//!
//! **After a loss** the reading takes [`MOST`] at the longest (the memory is not cached and up to 64 MB). First come 64
//! title slots whose content is known: the form of a view is the driver's own affair, and the report says how many agree.
//! Then the lists' slots, the title's and the staged ones, which are never old. No lock is waited for, and at most
//! [`LINES`] slots are told.
//!
//! **Where the views lie** is the driver's affair too ([`Form`]). On an RX 9000 a slot is the card's view itself. On an
//! RX 5700 XT (driver 32.0.21045) it is three pointers and a zero: the first two run 32 bytes a slot, as two copies of
//! the heap would; the views lie behind the first. No pointer is taken as good: the system is asked whether all of the
//! copy can be read ([`all_there`]), and the slots whose content is known say which one has the views.
//!
//! **No read here can end the process** ([`words`]): where one fails the reading stops, and the report says at which slot.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_DIMENSION_TEXTURE2D, ID3D12Resource};

/// How long the reading goes on, and where the slots hold pointers: that memory was seen to read slower (RX 5700 XT).
const MOST: Duration = Duration::from_secs(1);
const MOST_BEHIND: Duration = Duration::from_secs(3);
/// Slots told of.
const LINES: usize = 12;
/// Title slots whose view is compared with what they hold.
const CHECKED: usize = 64;
/// The longest run a list takes at once (`crate::draw`'s `SINGLES_AT_ONCE`).
const RUN: usize = 16;

/// `LARP_NULL_GIVEN_SLOTS=1`: a list's own slots are made null as they are given back.
pub(crate) fn null_given() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_NULL_GIVEN_SLOTS").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!("view slots: a list's own are made null as they are given back (LARP_NULL_GIVEN_SLOTS)");
        }
        on
    })
}

/// Slots made null so since the last line, and the calls.
static NULLED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

pub(crate) fn nulled(slots: u32) {
    NULLED[0].fetch_add(u64::from(slots), Relaxed);
    NULLED[1].fetch_add(1, Relaxed);
}

/// With the frame-rate line, where the switch is on: what it wrote a frame.
pub(crate) fn report(frames: f64) {
    if null_given() && frames > 0.0 {
        let [slots, calls] = NULLED.each_ref().map(|n| n.swap(0, Relaxed) as f64 / frames);
        tracing::info!("view slots given back and made null (LARP_NULL_GIVEN_SLOTS), per frame: {slots:.0} in {calls:.0} calls");
    }
}

/// When each run of a heap's dynamic slots was taken and given back, under its first slot. A run's first slot is
/// written by who takes or gives it alone.
pub(crate) struct Runs(Box<[[AtomicU64; 2]]>);

/// What is known of a run: its frame and length as it was taken; the frame and the list (the low 32 bits of its number)
/// as it was given back, if it was.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Run {
    taken: u64,
    len: usize,
    given: Option<(u32, u32)>,
}

impl Runs {
    pub(crate) fn new(slots: u32) -> Runs {
        Runs((0..slots).map(|_| [const { AtomicU64::new(0) }; 2]).collect())
    }

    pub(crate) fn taken(&self, at: u32, n: u32, frame: u64) {
        if let Some(run) = self.0.get(at as usize) {
            run[1].store(0, Relaxed);
            run[0].store(frame << 20 | u64::from(n), Relaxed);
        }
    }

    pub(crate) fn given(&self, at: u32, list: u64, frame: u64) {
        if let Some(run) = self.0.get(at as usize) {
            run[1].store((frame + 1) << 32 | (list & 0xffff_ffff), Relaxed);
        }
    }

    /// The run slot `at` was last in.
    fn of(&self, at: usize) -> Option<Run> {
        (at.saturating_sub(RUN - 1)..=at)
            .filter_map(|first| {
                let [taken, given] = self.0.get(first)?.each_ref().map(|w| w.load(Relaxed));
                let len = (taken & 0xf_ffff) as usize;
                let given = (given != 0).then_some(((given >> 32) as u32 - 1, given as u32));
                (first + len > at).then_some(Run { taken: taken >> 20, len, given })
            })
            .max_by_key(|run| run.taken)
    }
}

/// A view heap as the report reads it.
pub(crate) struct Region {
    /// Its first slot's place in memory, and a slot's bytes.
    pub(crate) cpu: usize,
    pub(crate) step: usize,
    /// The title's slots; where the lists' own begin and end; where the staged ones end.
    pub(crate) title: u32,
    pub(crate) lists: [u32; 2],
    pub(crate) end: u32,
    pub(crate) runs: Arc<Runs>,
    /// Asks a title slot for what it holds, without waiting: `(heap, slot)`.
    pub(crate) held: fn(usize, u32) -> Option<ID3D12Resource>,
    /// What `held` is asked with.
    pub(crate) heap: usize,
}

static REGIONS: Mutex<Vec<Region>> = Mutex::new(Vec::new());

fn regions() -> MutexGuard<'static, Vec<Region>> {
    REGIONS.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn heap_made(region: Region) {
    regions().push(region);
}

/// The view heap at `cpu` ends: its memory is not read from here on.
pub(crate) fn heap_ended(cpu: usize) {
    regions().retain(|r| r.cpu != cpu);
    #[cfg(feature = "diagnostics")]
    VIEWS.lock().unwrap_or_else(|e| e.into_inner()).retain(|v| v.cpu != cpu);
}

/// What a view of the card's shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Shows {
    Texture { at: u64, size: [u32; 2] },
    Buffer { at: u64, bytes: u64, stride: u64 },
}

/// The first four words of an AMD view: a texture has a type from 8 on in the last bits, a buffer none there.
/// (Tried on an RX 9000 and an RX 5000; elsewhere the report's own check says whether it reads so.)
///
/// A texture's address has bits of the driver's own at its low end on RX 5000: which bank it begins in, below the size
/// of the blocks its texels are laid out in. Those go by that size.
pub(crate) fn shown(w: [u32; 4]) -> Option<Shows> {
    if w[3] >> 28 >= 8 {
        let block = match w[3] >> 20 & 31 {
            9..=11 | 16..=19 | 24.. => 64 << 10,
            5..=7 | 20..=23 => 4 << 10,
            _ => 256,
        };
        let at = ((u64::from(w[0]) | u64::from(w[1] & 0xff) << 32) << 8) & !(block - 1);
        let size = [(w[1] >> 30 | (w[2] & 0xfff) << 2) + 1, (w[2] >> 14 & 0x3fff) + 1];
        return (at != 0).then_some(Shows::Texture { at, size });
    }
    let at = u64::from(w[0]) | u64::from(w[1] & 0xffff) << 32;
    let stride = u64::from(w[1] >> 16 & 0x3fff);
    let bytes = u64::from(w[2]) * stride.max(1);
    (w[3] >> 30 == 0 && at != 0 && bytes != 0).then_some(Shows::Buffer { at, bytes, stride })
}

impl Shows {
    /// How far below `va` it begins, if it can have `va`: a buffer by its bytes, a texture by the most its texels can
    /// take (its size in texels alone is known, not its levels), 64 KB at the least.
    fn below(&self, va: u64) -> Option<u64> {
        let (at, most) = match *self {
            Shows::Texture { at, size, .. } => (at, (u64::from(size[0]) * u64::from(size[1]) * 16 / 3 * 4).max(1 << 16)),
            Shows::Buffer { at, bytes, .. } => (at, bytes),
        };
        // (By pages: a fault names the page.)
        let (page, first) = (va & !0xfff, at & !0xfff);
        (first <= page && page < at + most).then(|| va.saturating_sub(at))
    }

    /// [`Self::below`] for a low address ([`low`]): how far below `va` a buffer read by this
    /// texture's view would begin, 64 KB at the most. Its first word, the texture's address / 256,
    /// is taken for the buffer's address then.
    fn below_as_buffer(&self, va: u64) -> Option<u64> {
        let Shows::Texture { at, .. } = *self else { return None };
        let at = at >> 8;
        (at & !0xfff <= va & !0xfff && va & !0xfff < at + (1 << 16)).then(|| va.saturating_sub(at))
    }

    /// Whether it is a view of `resource`, one that is [`comparable`].
    fn agrees(&self, resource: &ID3D12Resource) -> bool {
        // SAFETY: plain queries of a live object, which a lost card answers too.
        let (d, at) = unsafe { (resource.GetDesc(), resource.GetGPUVirtualAddress()) };
        match (d.Dimension, *self) {
            (D3D12_RESOURCE_DIMENSION_BUFFER, Shows::Buffer { at: shown, .. }) => shown >= at && shown < at + d.Width,
            // (A view of a finer level's part may have that level's size.)
            (D3D12_RESOURCE_DIMENSION_TEXTURE2D, Shows::Texture { size, .. }) => {
                (0..16).any(|l| [(d.Width as u32 >> l).max(1), (d.Height >> l).max(1)] == size)
            }
            _ => false,
        }
    }

    fn said(&self) -> String {
        match self {
            Shows::Texture { at, size: [w, h] } => format!("a texture at {at:#x}, {w}x{h}"),
            Shows::Buffer { at, bytes, stride } => format!("a buffer at {at:#x}+{bytes:#x}, stride {stride}"),
        }
    }
}

/// Whether a view of `resource` can be compared with it.
fn comparable(resource: &ID3D12Resource) -> bool {
    // SAFETY: a plain query of a live object.
    matches!(unsafe { resource.GetDesc() }.Dimension, D3D12_RESOURCE_DIMENSION_BUFFER | D3D12_RESOURCE_DIMENSION_TEXTURE2D)
}

struct Found {
    slot: u32,
    shows: Shows,
    below: u64,
    /// Whose slot it is, and what is known of it.
    whose: String,
    /// Nothing holds what it shows: a list's slot given back, or a title slot that holds nothing.
    old: bool,
}

/// Where a slot's view lies: in the slot, or behind one of the pointers in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Form {
    Direct,
    Behind(usize),
}

const FORMS: [Form; 3] = [Form::Direct, Form::Behind(0), Form::Behind(1)];

/// Our own memory at `at` by the system's copy, for the card test to compare with.
#[cfg(test)]
pub(crate) fn copied(at: usize, to: &mut [u32]) -> bool {
    // SAFETY: a read of this process into memory of ours.
    unsafe {
        windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory(
            -1isize as *mut std::ffi::c_void,
            at as *const std::ffi::c_void,
            to.as_mut_ptr().cast(),
            size_of_val(to),
            std::ptr::null_mut(),
        ) != 0
    }
}

/// Pointer `which` of the slot at `at`.
fn pointer(at: usize, which: usize) -> Option<usize> {
    let w = words(at)?;
    Some(w[which * 2] as usize | (w[which * 2 + 1] as usize) << 32)
}

/// The view of the slot at `at` if it lies by `form`.
pub(crate) fn by_form(at: usize, form: Form) -> Option<[u32; 4]> {
    match form {
        Form::Direct => words(at),
        Form::Behind(which) => words(pointer(at, which)?),
    }
}

/// What the slot at `at`, of a live heap, shows in the first form in which it is `right`, and that form.
pub(crate) fn shown_right(at: usize, right: impl Fn(&Shows) -> bool) -> Option<(Shows, Form)> {
    FORMS.into_iter().find_map(|form| by_form(at, form).and_then(shown).filter(&right).map(|s| (s, form)))
}

/// Where the copy of `region` behind pointer `which` begins: none where the pointers do not run a slot's bytes a slot.
fn copy_of(region: &Region, which: usize) -> Option<usize> {
    let start = pointer(region.cpu, which)?;
    let runs = |slot: usize| pointer(region.cpu + slot * region.step, which) == Some(start + slot * region.step);
    (region.step == 32 && region.end > 1 && start != 0 && start < 1 << 47 && start % 16 == 0 && (1..region.end.min(64) as usize).all(runs)).then_some(start)
        .filter(|&start| all_there(start, region.end as usize * region.step))
}

/// Whether all `len` bytes at `at` are memory of this process that can be read.
fn all_there(at: usize, len: usize) -> bool {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_GUARD, PAGE_NOACCESS, VirtualQuery};
    let mut next = at;
    while next < at + len {
        // SAFETY: plain data, filled by the call; a query of our own address space.
        let m = unsafe {
            let mut m: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
            if VirtualQuery(next as *const _, &mut m, size_of_val(&m)) == 0 {
                return false;
            }
            m
        };
        if m.State != MEM_COMMIT || m.Protect & (PAGE_GUARD | PAGE_NOACCESS) != 0 {
            return false;
        }
        next = m.BaseAddress as usize + m.RegionSize;
    }
    true
}

/// Where the views of a live heap lie, for a build that looks at them in play (`crate::asbuffer`).
#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy)]
pub(crate) struct Views {
    cpu: usize,
    from: usize,
    step: usize,
    /// Where the title's slots, the lists' own and the staged ones end.
    ends: [u32; 3],
}

#[cfg(feature = "diagnostics")]
static VIEWS: Mutex<Vec<Views>> = Mutex::new(Vec::new());

/// Of the heap whose first slot is at `cpu`.
#[cfg(feature = "diagnostics")]
pub(crate) fn views_of(cpu: usize) -> Option<Views> {
    let known = |all: &[Views]| all.iter().find(|v| v.cpu == cpu).copied();
    if let Some(v) = known(&VIEWS.lock().unwrap_or_else(|e| e.into_inner())) {
        return Some(v);
    }
    let regions = regions();
    let r = regions.iter().find(|r| r.cpu == cpu)?;
    let behind = copy_of(r, 0);
    let v = Views { cpu, from: behind.unwrap_or(cpu), step: r.step, ends: [r.title, r.lists[1], r.end] };
    tracing::info!("view slots: read in play, {} (LARP_TEXTURE_AS_BUFFER)", if behind.is_some() { "behind the slots' first pointer" } else { "in the slots" });
    VIEWS.lock().unwrap_or_else(|e| e.into_inner()).push(v);
    Some(v)
}

#[cfg(feature = "diagnostics")]
impl Views {
    #[cfg(test)]
    pub(crate) fn for_test(cpu: usize, slots: u32) -> Views {
        let v = Views { cpu, from: cpu, step: 32, ends: [slots; 3] };
        VIEWS.lock().unwrap_or_else(|e| e.into_inner()).push(v);
        v
    }

    pub(crate) fn same(&self, other: &Views) -> bool {
        self.cpu == other.cpu
    }

    /// Whether the heap has not ended.
    pub(crate) fn alive(&self) -> bool {
        VIEWS.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|v| v.cpu == self.cpu)
    }

    pub(crate) fn shown(&self, slot: u32) -> Option<Shows> {
        (slot < self.ends[2]).then(|| words(self.from + slot as usize * self.step)).flatten().and_then(shown)
    }

    pub(crate) fn whose(&self, slot: u32) -> &'static str {
        match slot {
            s if s < self.ends[0] => "the title's slot",
            s if s < self.ends[1] => "a list's slot",
            _ => "a staged slot",
        }
    }
}

/// How the views of a heap are read, and how many of the slots checked agree with what they hold.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Reading {
    pub(crate) form: Form,
    /// Where the views begin.
    from: usize,
    checked: usize,
    agree: usize,
}

/// The reading of `region` most of [`CHECKED`] title slots agree with; the first where none can be asked.
fn reading(region: &Region, until: Instant) -> Reading {
    let mut all: Vec<Reading> = [0, 1]
        .into_iter()
        .filter_map(|which| Some(Reading { form: Form::Behind(which), from: copy_of(region, which)?, checked: 0, agree: 0 }))
        .collect();
    if all.is_empty() {
        all.push(Reading { form: Form::Direct, from: region.cpu, checked: 0, agree: 0 });
    }
    for slot in 0..region.title {
        if all[0].checked >= CHECKED || (slot % 1024 == 0 && Instant::now() >= until) {
            break;
        }
        let Some(held) = (region.held)(region.heap, slot).filter(comparable) else { continue };
        for r in &mut all {
            let w = words(r.from + slot as usize * region.step);
            r.checked += 1;
            r.agree += usize::from(w.and_then(shown).is_some_and(|s| s.agrees(&held)));
        }
    }
    all.into_iter().reduce(|best, r| if r.agree > best.agree { r } else { best }).expect("one at the least")
}

/// `first..end` of `region`, by the first four words of each slot, until `until`; the slot it came to. (Each load of
/// that memory costs, on some processors also within a line: the rest of a slot is not read.) `broken`: the first slot
/// that could not be read, where all reading ends.
fn read(region: &Region, by: &Reading, first: u32, end: u32, until: Instant, broken: &Cell<Option<u32>>, mut each: impl FnMut(u32, [u32; 4])) -> u32 {
    for slot in first..end {
        if broken.get().is_some() || (slot % 1024 == 0 && Instant::now() >= until) {
            return slot;
        }
        let Some(w) = words(by.from + slot as usize * region.step) else {
            broken.set(Some(slot));
            return slot;
        };
        each(slot, w);
    }
    end
}

/// The four words at `at`: none where they cannot be read. (A live heap's memory, or its copy's; but it is the driver's,
/// and after a loss nothing of that is sure.)
pub(crate) fn words(at: usize) -> Option<[u32; 4]> {
    crate::safecopy::load_16(at)
}

/// Whether `va` is an address where nothing of ours or of the title's lies: everything begins above 4 GB
/// on the cards whose logs are known. Eight players' losses named one, all under 140 MB.
fn low(va: u64) -> bool {
    va != 0 && va < 1 << 32
}

/// What a low address can come from, for the report.
fn low_said(va: u64) -> String {
    if !low(va) {
        return String::new();
    }
    let mut text = format!(
        "; that address is LOW, nothing of ours lies there: a texture's view read as a buffer's gives such a one, of a texture at \
         {:#x} or up to 16 MB below",
        va << 8
    );
    // (The tables of strides and of view shifts, by slot: `larp_shader::emit::SLOT_SHIFTS`.)
    let slot = va / 4;
    if slot < u64::from(larp_shader::emit::SLOT_STRIDES_COUNT) {
        text.push_str(&format!("; or our table by view slot read from address 0, at slots {slot} to {}", slot + 1023));
    }
    text
}

/// For the report of a page fault at `va`, with the time until `until`.
pub(crate) fn scan(region: &Region, va: u64, now: u64, until: Instant) -> String {
    let below = |s: Shows| Some((s, if low(va) { s.below_as_buffer(va) } else { s.below(va) }?));
    let mut found: Vec<Found> = Vec::new();
    let mut count = 0u64;
    let ago = |frame: u64| now.saturating_sub(frame);
    let mut take = |found: &mut Vec<Found>, slot: u32, shows: Shows, below: u64, (whose, old): (String, bool)| {
        count += 1;
        found.push(Found { slot, shows, below, whose, old });
        // (The old ones first, then the nearest below the address.)
        found.sort_by_key(|f| (!f.old, f.below));
        found.truncate(LINES);
    };
    let [lists, lists_end] = region.lists;
    let by = reading(region, Instant::now() + until.saturating_duration_since(Instant::now()) / 4);
    let mut read_to = Vec::new();
    let broken = Cell::new(None);
    let to = read(region, &by, lists, lists_end, until, &broken, |slot, w| {
        if let Some((shows, below)) = shown(w).and_then(below) {
            let whose = match region.runs.of((slot - lists) as usize) {
                None => ("a list's own slot or the layer's, no time known".to_owned(), false),
                Some(Run { taken, given: Some((frame, list)), .. }) => (
                    format!(
                        "a list's own slot, taken {} frames before the loss, GIVEN BACK {} frames before (frame {frame}) by list 0x..{list:x}",
                        ago(taken),
                        ago(u64::from(frame))
                    ),
                    true,
                ),
                Some(Run { taken, .. }) => (format!("a list's own slot, taken {} frames before the loss, not given back", ago(taken)), false),
            };
            take(&mut found, slot, shows, below, whose);
        }
    });
    read_to.push(("lists'", to - lists, lists_end - lists));
    let to = read(region, &by, 0, region.title, until, &broken, |slot, w| {
        if let Some((shows, below)) = shown(w).and_then(below) {
            let whose = match &(region.held)(region.heap, slot) {
                Some(r) => (format!("a title slot, holding \"{}\"", crate::bufferbook::name_of(r)), false),
                None => ("a title slot that HOLDS NOTHING".to_owned(), true),
            };
            take(&mut found, slot, shows, below, whose);
        }
    });
    read_to.push(("title", to, region.title));
    let to = read(region, &by, lists_end, region.end, until, &broken, |slot, w| {
        if let Some((shows, below)) = shown(w).and_then(below) {
            take(&mut found, slot, shows, below, ("a staged view's slot, in use or of a frame's own views, no time kept".to_owned(), false));
        }
    });
    read_to.push(("staged", to - lists_end, region.end - lists_end));
    let what = if low(va) { "of textures that would give that address, read as a buffer's" } else { "that may show that address" };
    let mut text = format!("; view slots {what}: {count}");
    for f in &found {
        text.push_str(&format!("; slot {} ({}) shows {}, {} KB below", f.slot, f.whose, f.shows.said(), f.below >> 10));
    }
    let parts: Vec<_> = read_to.iter().map(|(what, n, of)| format!("{n} of {of} {what}")).collect();
    let trust = match (by.checked, by.agree) {
        (0, _) => "nothing to check the reading against".to_owned(),
        (n, ok) => format!("{ok} of {n} views checked read as what their slot holds{}", if ok * 2 < n { ": the reading is NOT to be trusted on this card" } else { "" }),
    };
    let way = match by.form {
        Form::Direct => String::new(),
        Form::Behind(which) => format!(" behind their pointer {}", which + 1),
    };
    let stopped = broken.get().map_or_else(String::new, |slot| format!("; the reading STOPPED at slot {slot}, whose memory could not be read"));
    text.push_str(&format!(" (slots read{way}: {}; {trust}{stopped})", parts.join(", ")));
    text
}

/// Whether a slot's memory has the card's own form of a view, in AMD's form: not where D3D12 is vkd3d-proton, whose
/// handles are no plain addresses and whose slots hold notes of its own. Asked with the device made.
pub(crate) fn readable(host: &crate::host::Host) -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let translated = larp_core::wine::d3d12_is_vkd3d_proton();
        if translated {
            tracing::info!("view slots: not read for a loss report, nor for where the streamed textures' heaps lie (D3D12 is vkd3d-proton)");
        }
        host.is_amd() && !translated
    })
}

/// For the report of a page fault at `va`.
pub(crate) fn near(va: u64) -> String {
    if !crate::host::host().is_some_and(readable) {
        return String::new();
    }
    // (A report must not wait for a thread that stopped with the lock.)
    let Some(regions) = crate::lastword::try_lock(&REGIONS) else {
        return "; the view heaps are held by another thread".to_owned();
    };
    let behind = regions.iter().any(|r| copy_of(r, 0).is_some());
    let until = Instant::now() + if behind { MOST_BEHIND } else { MOST };
    let slots: String = regions.iter().map(|r| scan(r, va, crate::frame::current(), until)).collect();
    low_said(va) + &slots
}

/// What [`near`] says of the heap at `cpu` alone, waiting for the lock: beside other tests, whose heaps take the lock
/// and a part of the report's time.
#[cfg(test)]
pub(crate) fn near_in(cpu: usize, va: u64) -> String {
    let regions = regions();
    let region = regions.iter().find(|r| r.cpu == cpu).expect("a heap made and not ended");
    scan(region, va, crate::frame::current(), Instant::now() + 10 * MOST)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VA: u64 = 0x3_0003_1000;

    /// 256x1 at `at`.
    fn texture(at: u64) -> [u32; 4] {
        [(at >> 8) as u32, (at >> 40) as u32 | 77 << 20 | (255 & 3) << 30, 255 >> 2, 9 << 28]
    }

    fn buffer(at: u64, bytes: u32) -> [u32; 4] {
        [at as u32, (at >> 32) as u32, bytes, 0]
    }

    #[test]
    fn a_view_tells_what_it_shows() {
        let t = shown(texture(0x3_0003_0000)).unwrap();
        assert_eq!(t, Shows::Texture { at: 0x3_0003_0000, size: [256, 1] });
        assert_eq!((t.below(VA), t.below(0x3_0002_ffff), t.below(0x3_0004_0000)), (Some(0x1000), None, None));
        let b = shown(buffer(0x3_0003_0800, 0x100)).unwrap();
        // The page of the fault, not only the bytes: and none behind it.
        assert_eq!((b.below(0x3_0003_0000), b.below(VA)), (Some(0), None));
        assert!(shown([0; 4]).is_none());
    }

    /// A texture's view of an RX 5700 XT (below) read as a buffer's: the low addresses of players' losses.
    #[test]
    fn a_low_address_names_the_textures_whose_view_gives_it() {
        let words = [0x0302_ae00, 0xc4d0_0000, 0x8000_c03f, 0x9020_0fac];
        let t = shown(words).unwrap();
        // The address a buffer's view has in those words, and its page in a report.
        let read = u64::from(words[0]) | u64::from(words[1] & 0xffff) << 32;
        assert_eq!((read, t.below_as_buffer(read & !0xfff)), (0x302_ae00, Some(0)));
        assert_eq!((t.below_as_buffer(0x303_0000), t.below_as_buffer(0x303_f000), t.below_as_buffer(0x302_9000)), (Some(0x5200), None, None));
        assert_eq!(shown(buffer(0x3_0003_0800, 0x100)).unwrap().below_as_buffer(0x3_0000), None);
        assert!(low(0x302_4000) && !low(VA) && !low(0));
        assert!(low_said(0x302_4000).contains("0x302400000") && !low_said(0x302_4000).contains("slots"));
        assert!(low_said(0x7f_f000).contains("slots 2096128 to 2097151"));
        assert_eq!(low_said(VA), "");
    }

    /// Views as a card's driver wrote them, with the texture's own address and size.
    #[test]
    fn views_of_real_cards_are_read_right() {
        // RX 5700 XT, driver 32.0.21045: with the bank's bits, but for the first two.
        let rx5000 = [
            (0x3_0158_0000, [1024, 1024], [0x0301_5800, 0xc4d0_0000, 0x80ff_c0ff, 0x91ba_0fac]),
            (0x3_02ae_0000, [256, 4], [0x0302_ae00, 0xc4d0_0000, 0x8000_c03f, 0x9020_0fac]),
            (0x3_02af_0000, [480, 272], [0x0302_af80, 0xc4d0_0000, 0x8043_c077, 0x91b8_0fac]),
            (0x3_02eb_0000, [100, 60], [0x0302_eb40, 0xc470_0000, 0x800e_c018, 0x91b0_0fac]),
            (0x3_02ec_0000, [1024, 1024], [0x0302_ecc0, 0xc400_0000, 0x80ff_c0ff, 0x91ba_022c]),
            (0x3_0397_0000, [480, 272], [0x0303_9780, 0xc400_0000, 0x8043_c077, 0x91b8_022c]),
            (0x3_03b7_0000, [1024, 1024], [0x0303_b740, 0xc240_0000, 0x80ff_c0ff, 0x91ba_03ac]),
            (0x3_0422_0000, [1024, 1024], [0x0304_22c0, 0xcaa0_0000, 0x80ff_c0ff, 0x91aa_0fac]),
            (0x3_0432_0000, [1024, 1024], [0x0304_32c0, 0xc4d0_0000, 0x80ff_c0ff, 0x91ba_0fac]),
            (0x3_0589_0000, [480, 272], [0x0305_8940, 0xc4d0_0000, 0x8043_c077, 0x91b8_0fac]),
            (0x3_05c6_0000, [1024, 1024], [0x0305_c680, 0xc400_0000, 0x80ff_c0ff, 0x91ba_022c]),
            (0x3_0671_0000, [480, 272], [0x0306_7140, 0xc400_0000, 0x8043_c077, 0x91b8_022c]),
            (0x3_06e8_0000, [480, 272], [0x0306_e8c0, 0xc240_0000, 0x8043_c077, 0x91b8_03ac]),
            (0x3_06fc_0000, [1024, 1024], [0x0306_fc80, 0xcaa0_0000, 0x80ff_c0ff, 0x91aa_0fac]),
            (0x3_070c_0000, [1024, 1024], [0x0307_0c80, 0xc4d0_0000, 0x80ff_c0ff, 0x91ba_0fac]),
            (0x3_089f_0000, [100, 60], [0x0308_9fc0, 0xc470_0000, 0x800e_c018, 0x91b0_0fac]),
            (0x3_08a0_0000, [1024, 1024], [0x0308_a040, 0xc400_0000, 0x80ff_c0ff, 0x91ba_022c]),
            (0x3_096b_0000, [1024, 1024], [0x0309_6bc0, 0xc240_0000, 0x80ff_c0ff, 0x91ba_03ac]),
            (0x3_09c2_0000, [480, 272], [0x0309_c280, 0xc240_0000, 0x8043_c077, 0x91b8_03ac]),
        ];
        // RX 9000, driver 32.0.32029: none.
        let rx9000 = [
            (0x2_01e8_0000, [1024, 1024], [0x0201_e800, 0xc07e_a000, 0x00ff_c0ff, 0x9035_0fac]),
            (0x2_033e_0000, [256, 4], [0x0203_3e00, 0xc07e_0000, 0x0000_c03f, 0x9010_0fac]),
        ];
        for (at, size, w) in rx5000.into_iter().chain(rx9000) {
            assert_eq!(shown(w), Some(Shows::Texture { at, size }), "{w:08x?}");
        }
        let buffer = |at| Some(Shows::Buffer { at, bytes: 0x1000, stride: 0 });
        assert_eq!(shown([0x0148_0000, 3, 0x1000, 0x3101_4fac]), buffer(0x3_0148_0000));
        assert_eq!(shown([0x01d8_0000, 2, 0x1000, 0x3001_4fac]), buffer(0x2_01d8_0000));
    }

    #[test]
    fn a_run_tells_who_had_it_last() {
        let runs = Runs::new(64);
        assert_eq!(runs.of(5), None);
        runs.taken(1, 16, 100);
        assert_eq!(runs.of(16), Some(Run { taken: 100, len: 16, given: None }));
        assert_eq!((runs.of(0), runs.of(17)), (None, None));
        runs.given(1, 0x7_0000_abcd, 103);
        assert_eq!(runs.of(9), Some(Run { taken: 100, len: 16, given: Some((103, 0xabcd)) }));
        // A single slot of it taken later is its own.
        runs.taken(9, 1, 200);
        assert_eq!((runs.of(9).unwrap().taken, runs.of(10).unwrap().taken), (200, 100));
        // Taken again: not given back any more.
        runs.taken(1, 16, 300);
        assert_eq!(runs.of(9), Some(Run { taken: 300, len: 16, given: None }));
    }

    fn region(memory: &[[u32; 8]], runs: Runs) -> Region {
        // Title 0..4, null 4, lists 5..9, staged 9..12.
        Region { cpu: memory.as_ptr() as usize, step: 32, title: 4, lists: [5, 9], end: 12, runs: Arc::new(runs), held: |_, _| None, heap: 0 }
    }

    fn slot(w: [u32; 4]) -> [u32; 8] {
        [w[0], w[1], w[2], w[3], 0, 0, 0, 0]
    }

    #[test]
    fn an_old_slot_of_a_list_is_told_first_and_with_its_times() {
        let mut memory = vec![[0u32; 8]; 12];
        memory[9] = slot(texture(0x3_0003_1000));
        memory[6] = slot(texture(0x3_0003_0000));
        memory[7] = slot(buffer(0x3_0003_0000, 0x1000));
        let runs = Runs::new(4);
        runs.taken(1, 2, 900);
        runs.given(1, 0xbeef, 905);
        let text = scan(&region(&memory, runs), VA, 1_935, Instant::now() + MOST);
        assert!(text.starts_with("; view slots that may show that address: 2; slot 6 (a list's own slot, taken 1035 frames before the loss, GIVEN BACK 1030 frames before (frame 905) by list 0x..beef) shows a texture at 0x300030000, 256x1"), "{text}");
        assert!(text.contains("; slot 9 (a staged view's slot"), "{text}");
        assert!(text.ends_with("(slots read: 4 of 4 lists', 4 of 4 title, 3 of 3 staged; nothing to check the reading against)"), "{text}");
    }

    /// Slots of pointers, as on an RX 5700 XT: followed where they run as the slots do, and never where they lead nowhere.
    #[test]
    fn slots_of_pointers_are_read_behind_them() {
        let mut copy = vec![[0u32; 8]; 12];
        copy[6] = slot(texture(0x3_0003_0000));
        let to = |start: usize| -> Vec<[u32; 8]> {
            (0..12).map(|i| start + i * 32).map(|p| [p as u32, (p >> 32) as u32, p as u32, (p >> 32) as u32, 7, 0, 0, 0]).collect()
        };
        let start = copy.as_ptr() as usize;
        let memory = to(start);
        let text = scan(&region(&memory, Runs::new(4)), VA, 10, Instant::now() + MOST);
        assert!(text.starts_with("; view slots that may show that address: 1; slot 6 ("), "{text}");
        assert!(text.contains("(slots read behind their pointer 1: 4 of 4 lists', 4 of 4 title, 3 of 3 staged;"), "{text}");
        let is = |s: &Shows| matches!(s, Shows::Texture { size: [256, 1], .. });
        assert_eq!(shown_right(memory[6].as_ptr() as usize, is).unwrap().1, Form::Behind(0));
        assert!(shown_right(memory[7].as_ptr() as usize, is).is_none());
        // One pointer out of line: no copy of the heap.
        let mut broken = to(start);
        broken[3][0] ^= 32;
        assert_eq!(copy_of(&region(&broken, Runs::new(4)), 0), None);
        // Nothing there: no copy, and no fault.
        let nowhere = to(0x10000 - 32 * 64);
        assert_eq!(copy_of(&region(&nowhere, Runs::new(4)), 0), None);
        assert!(all_there(start, 12 * 32) && !all_there(start, 1 << 46));
        let text = scan(&region(&nowhere, Runs::new(4)), VA, 10, Instant::now() + MOST);
        assert!(text.contains("address: 0 (slots read: 4 of 4 lists'"), "{text}");
    }

    /// A page of the heap goes while it is read, by the reader's own hand and by another thread's: the reading ends there,
    /// says so, and the process goes on.
    #[test]
    fn a_page_taken_away_ends_the_reading_and_no_more() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_DECOMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        // Four pages of 128 slots: title 0..128, lists 128..384, staged 384..512.
        let (pages, len) = (4usize, 4096usize);
        // SAFETY: memory of our own, used by this test alone.
        let at = unsafe { VirtualAlloc(std::ptr::null(), pages * len, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(at, 0);
        // SAFETY: a page of it.
        let gone = |page: usize| unsafe { VirtualFree((at + page * len) as *mut _, len, MEM_DECOMMIT) };
        // SAFETY: as above.
        let back = |page: usize| unsafe { VirtualAlloc((at + page * len) as *const _, len, MEM_COMMIT, PAGE_READWRITE) };
        let region = Region { cpu: at, step: 32, title: 128, lists: [128, 384], end: 512, runs: Arc::new(Runs::new(256)), held: |_, _| None, heap: 0 };
        let by = reading(&region, Instant::now() + MOST);
        assert_eq!(by.form, Form::Direct);
        let broken = Cell::new(None);
        let to = read(&region, &by, 0, 512, Instant::now() + MOST, &broken, |slot, _| {
            if slot == 300 {
                gone(3);
            }
        });
        assert_eq!((to, broken.get()), (384, Some(384)));
        assert_eq!(read(&region, &by, 0, 512, Instant::now() + MOST, &broken, |_, _| panic!("no more is read")), 0);
        // The report, with what was found before.
        // SAFETY: a slot of a page that is there.
        unsafe { ((at + 200 * 32) as *mut [u32; 4]).write(texture(0x3_0003_0000)) };
        let text = scan(&region, VA, 10, Instant::now() + MOST);
        assert!(text.starts_with("; view slots that may show that address: 1; slot 200 ("), "{text}");
        assert!(text.ends_with("(slots read: 256 of 256 lists', 128 of 128 title, 0 of 128 staged; nothing to check the reading against; the reading STOPPED at slot 384, whose memory could not be read)"), "{text}");
        // By another thread, again and again.
        let over = std::sync::atomic::AtomicBool::new(false);
        let mut stopped = 0;
        std::thread::scope(|s| {
            s.spawn(|| {
                while !over.load(Relaxed) {
                    gone(2);
                    back(2);
                }
            });
            let until = Instant::now() + Duration::from_secs(5);
            while stopped < 100 && Instant::now() < until {
                stopped += usize::from(scan(&region, VA, 10, Instant::now() + MOST).contains("STOPPED at slot 2") || broken.replace(None).is_some());
            }
            over.store(true, Relaxed);
        });
        assert!(stopped > 0);
        // A copy that goes away behind the pointers, and one that lies on no 16 bytes.
        assert!(words(at + 3 * len).is_none() && words(at + 3 * len + 4).is_none());
        // SAFETY: made above.
        unsafe { VirtualFree(at as *mut _, 0, MEM_RELEASE) };
    }

    /// Bounded in lines and in time.
    #[test]
    fn many_slots_are_few_lines_and_no_time_is_no_reading() {
        let memory = vec![slot(texture(0x3_0003_0000)); 12];
        let text = scan(&region(&memory, Runs::new(4)), VA, 10, Instant::now() + MOST);
        assert!(text.contains("address: 11;") && text.matches("; slot ").count() == 11, "{text}");
        assert!(text.contains("a title slot that HOLDS NOTHING"));
        let far = vec![slot(texture(0x3_0003_0000)); 3000];
        let r = Region { cpu: far.as_ptr() as usize, step: 32, title: 1024, lists: [1024, 2048], end: 3000, runs: Arc::new(Runs::new(1)), held: |_, _| None, heap: 0 };
        let text = scan(&r, VA, 10, Instant::now());
        assert!(text.contains("address: 0 (slots read: 0 of 1024 lists', 0 of 1024 title, 0 of 952 staged"), "{text}");
        let text = scan(&r, VA, 10, Instant::now() + MOST);
        assert!(text.contains("address: 3000;") && text.matches("; slot ").count() == LINES && text.len() < 4000, "{text}");
    }
}
