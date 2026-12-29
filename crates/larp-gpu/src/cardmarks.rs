//! What the card had begun and what it had finished when it was lost, in
//! every run.
//!
//! The runtime's own record of that (device-removed data,
//! [`crate::host::dred_on`]) follows every command of every list and is on
//! only in the run after a lost card, so the first loss on a PC said nothing
//! of where the card stood. This is the small form that is always on: at each
//! place where a list's work becomes another kind (the marks of
//! [`crate::cardzones`]: other targets, another program of dispatches, a pass
//! of the layer's own) the card writes two words of the list's,
//!
//! * the mark's number once the card's front end gets there ("begun"),
//! * the same number once everything before it is finished ("done").
//!
//! They lie in the process's own memory, handed to the device as a heap
//! (`OpenExistingHeapFromAddress`), so that they are there after the device is
//! gone. When it is, [`said`] names for each queue the work that was begun and
//! not finished: with a hang that is the pass that hangs, with a page fault
//! the ones the card read for.
//!
//! The words cost the card nothing to wait for: neither write is a barrier.
//! `LARP_CARD_MARKS=0`: none.

use std::borrow::Cow;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::Interface;

use crate::indirect::LOOKED;

/// `LARP_CARD_MARKS`, on unless `0`.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::perf_flags::speed_on("LARP_CARD_MARKS"))
}

/// Lists that can have words at a time; one more has none and is not told of.
const SLOTS: usize = 8192;
/// The words of a list, 32 bits each: begun, done.
const SLOT_BYTES: usize = 8;
/// Behind them, where [`crate::indirect::sizes_kept`]: four words of a list for each work of
/// [`crate::indirect::LOOKED`], what it took its size from ([`Marks::sizes`]). For the first: groups in x, y and
/// z, and the count they were made of; for the others their record, the last one's where a list has several.
const SIZES_BYTES: usize = 16 * LOOKED.len();
/// Those words where the card has copied nothing.
const NO_SIZES: u32 = u32::MAX;
/// Marks of a list with a name of their own; those past them share the last one's.
const NAMED: usize = 1024;
/// Programs a list keeps inside its marks' works ([`Marks::within`]).
const WITHIN: usize = 16384;
/// One mark in this many is written on the card, a list's first and then each so many; the names of
/// all are kept. A report so names up to as many works for the place the card stood at, for a
/// quarter of the cost.
const STEP: u32 = 4;

/// [`STEP`], or 1 with `LARP_CARD_MARKS_ALL=1`: every mark is written, so that a report names one work.
fn step() -> u32 {
    static ALL: OnceLock<bool> = OnceLock::new();
    step_of(*ALL.get_or_init(|| std::env::var("LARP_CARD_MARKS_ALL").is_ok_and(|v| v.trim() == "1")))
}

fn step_of(all: bool) -> u32 {
    if all { 1 } else { STEP }
}
/// Works with a mark on the card of their own, whatever [`STEP`] says, by the end of their name: where a card
/// stopped and four works were all that could be said.
const APART: [u128; 15] = [
    // The lamps' shadow masks and what follows them in one list.
    tail("0a5ecfee6b79e13b"),
    tail("5cf00dc39042edaf"),
    tail("495c6013589afd60"),
    tail("0ea6fac38d096770"),
    // The sky's mip levels and its atmosphere table: with these the sky's picture before them and the ambient
    // cube between them have marks too.
    tail("88994c3496045f51"),
    tail("e3d5f313df8f0bd0"),
    // The depth of field's tiles put on the picture, and our works behind them.
    tail("456f02b52910aabc"),
    tail("layer: screen probes, the lit colour kept"),
    tail("layer: the upscaler's evaluation"),
    tail("layer: upscaler (XeSS)"),
    tail("layer: NIS sharpening of DLSS's picture"),
    tail("layer: the second sharpening pass"),
    tail("layer: the frame's inputs copied for frame generation"),
    // The ray-tracing structures: what is decoded for them, the copies of positions behind it, and the builds.
    tail("layer: indices and positions decoded for the builds"),
    tail("layer: ray-tracing structure builds"),
];

/// The same on the cards of [`crate::indirect::skin_list_bound`] alone: the list of the light under skin, by the
/// last program of each work. Between them the others of the list have marks too.
const APART_SKIN: [u128; 5] = [
    tail("3ae51cc2b30eae9f"),
    tail("139e01b0f71621d9"),
    tail("e070816c3b889df0"),
    tail("c94c4c7b5775cc2b"),
    // The distant windows' glow ([`crate::indirect::GLOW`]).
    tail("b611cae927f41d36"),
];

/// The last 16 bytes of a name, a program's hash or the end of a pass's words, as one number: every mark is
/// held against all of [`APART`].
const fn tail(name: &str) -> u128 {
    match name.as_bytes().last_chunk::<16>() {
        Some(bytes) => u128::from_le_bytes(*bytes),
        None => 0,
    }
}

/// Whether mark `number` of a list whose marks have these `names` is written on the card.
fn written(number: u32, names: &[Cow<'static, str>], skin: bool) -> bool {
    written_by(step(), number, names, skin)
}

fn written_by(step: u32, number: u32, names: &[Cow<'static, str>], skin: bool) -> bool {
    // (A name ends with the program's hash, unless a file of names gives it another.)
    let apart = |n: u32| {
        names.get(n as usize - 1).map(|name| tail(name)).is_some_and(|t| APART.contains(&t) || skin && APART_SKIN.contains(&t))
    };
    (number - 1) % step == 0 || apart(number) || number > 1 && apart(number - 1)
}

/// The words' memory, for the run.
struct Words {
    at: *const AtomicU32,
    gpu: u64,
    /// Holds the memory for the card.
    buffer: ID3D12Resource,
    /// Whether it goes on with the words of [`SIZES_BYTES`].
    sizes: bool,
}

// SAFETY: the memory is never freed and is read and written as atomics; the resource is only held.
unsafe impl Send for Words {}
// SAFETY: as above.
unsafe impl Sync for Words {}

impl Words {
    fn new(device: &ID3D12Device, sizes: bool) -> windows::core::Result<Words> {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        let bytes = SLOTS * (SLOT_BYTES + if sizes { SIZES_BYTES } else { 0 });
        const { assert!(SLOTS * SLOT_BYTES == 1 << 16 && (SLOTS * SIZES_BYTES).is_multiple_of(1 << 16)) };
        // SAFETY: a plain allocation, kept for the run: a heap over it lives as long as the device.
        let at = unsafe { VirtualAlloc(std::ptr::null(), bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) };
        if at.is_null() {
            return Err(windows::core::Error::from_thread());
        }
        let device: ID3D12Device3 = device.cast()?;
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes as u64,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_CROSS_ADAPTER,
            ..Default::default()
        };
        let mut buffer: Option<ID3D12Resource> = None;
        // SAFETY: an allocation of our own, whole and never freed; plain creations.
        unsafe {
            let heap: ID3D12Heap = device.OpenExistingHeapFromAddress(at.cast_const().cast::<c_void>())?;
            device.CreatePlacedResource(&heap, 0, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut buffer)?;
        }
        let buffer = buffer.ok_or_else(windows::core::Error::empty)?;
        // SAFETY: a plain query.
        let gpu = unsafe { buffer.GetGPUVirtualAddress() };
        Ok(Words { at: at.cast(), gpu, buffer, sizes })
    }

    /// Slot `slot`'s words: begun, done.
    fn of(&self, slot: u32) -> [&AtomicU32; 2] {
        // SAFETY: inside the allocation, which stays.
        [0, 1].map(|i| unsafe { &*self.at.add(slot as usize * 2 + i) })
    }

    /// Where slot `slot`'s four words for work `which` of [`LOOKED`] begin.
    fn sizes_at(slot: u32, which: usize) -> usize {
        SLOTS * SLOT_BYTES + slot as usize * SIZES_BYTES + which * 16
    }

    /// Those words. None: this memory has none.
    fn sizes_of(&self, slot: u32, which: usize) -> Option<[&AtomicU32; 4]> {
        // SAFETY: inside the allocation, which was made with them and stays.
        self.sizes.then(|| [0, 1, 2, 3].map(|i| unsafe { &*self.at.add(Self::sizes_at(slot, which) / 4 + i) }))
    }
}

fn words() -> Option<&'static Words> {
    static WORDS: OnceLock<Option<Words>> = OnceLock::new();
    WORDS
        .get_or_init(|| {
            let host = crate::host::host()?;
            Words::new(&host.device, crate::indirect::sizes_kept())
                .inspect_err(|e| tracing::warn!(error = %e, "card marks: no memory for them; a lost card's work is not named"))
                .ok()
        })
        .as_ref()
}

/// A list with words, as a report tells of it.
struct Row {
    slot: u32,
    /// The marks' names; mark `i` is number `i + 1`.
    names: Mutex<Vec<Cow<'static, str>>>,
    /// Programs inside a mark's work, each with the mark's number ([`Marks::within`]).
    within: Mutex<Vec<(u32, &'static str)>>,
    /// The number its last mark has, the close's; 0 while it is open.
    closed: AtomicU32,
    /// The submission it went in (0: none since its reset), its place in it and the host queue.
    sent: Mutex<(u64, u32, usize)>,
    /// One of the layer's own lists ([`layer`]), which nothing says is finished.
    layer: bool,
    /// The works of [`LOOKED`] whose words the list copies, a bit each.
    sizes: AtomicU32,
    /// The ray-tracing structures it builds ([`Marks::builds`]), and how many more there are.
    builds: Mutex<(Vec<Build>, u32)>,
}

/// A ray-tracing structure a list builds, in counts alone, for a report.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Build {
    /// "built", "updated" or "rehydrated".
    pub(crate) how: &'static str,
    pub(crate) top: bool,
    /// Instances of a top level, geometries of a bottom level.
    pub(crate) count: u32,
    pub(crate) triangles: u64,
    pub(crate) vertices: u64,
    /// The most triangles of one geometry, and the vertices it has.
    pub(crate) largest: (u32, u32),
    /// Geometries whose indices, and whose positions, were decoded just before.
    pub(crate) decoded: (u32, u32),
    /// Bytes: the structure at most, the scratch it needs, and the scratch the title gave (none: the layer's own).
    pub(crate) bytes: u64,
    pub(crate) scratch: u64,
    pub(crate) given: Option<u64>,
}
/// Structures told of a list at most.
const BUILDS: usize = 24;

impl Row {
    /// Nothing is copied yet, for a list that copies them.
    fn no_sizes(&self, words: &Words) {
        let copied = self.sizes.load(Relaxed);
        for which in (0..LOOKED.len()).filter(|w| copied & 1 << w != 0) {
            for word in words.sizes_of(self.slot, which).into_iter().flatten() {
                word.store(NO_SIZES, Relaxed);
            }
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The rows in use, by slot, and the slots free.
struct Table {
    rows: Vec<Option<std::sync::Arc<Row>>>,
    free: Vec<u32>,
}

static TABLE: Mutex<Table> = Mutex::new(Table { rows: Vec::new(), free: Vec::new() });

/// The marks of a list, from its first one on.
#[derive(Default)]
pub(crate) struct Marks(OnceLock<Option<std::sync::Arc<Row>>>);

impl Drop for Marks {
    fn drop(&mut self) {
        if let Some(Some(row)) = self.0.get() {
            let mut table = lock(&TABLE);
            table.rows[row.slot as usize] = None;
            table.free.push(row.slot);
        }
    }
}

fn take(words: &Words, layer: bool) -> Option<std::sync::Arc<Row>> {
    let mut table = lock(&TABLE);
    let slot = match table.free.pop() {
        Some(slot) => slot,
        None if table.rows.len() < SLOTS => {
            table.rows.push(None);
            table.rows.len() as u32 - 1
        }
        None => return None,
    };
    for word in words.of(slot) {
        word.store(0, Relaxed);
    }
    let row = std::sync::Arc::new(Row { slot, names: Mutex::default(), within: Mutex::default(), closed: AtomicU32::new(0), sent: Mutex::default(), layer, sizes: AtomicU32::new(0), builds: Mutex::default() });
    table.rows[slot as usize] = Some(row.clone());
    Some(row)
}

impl Marks {
    fn row(&self) -> Option<&Row> {
        self.0.get()?.as_deref()
    }

    /// Work named `name` begins in `list`, an open one.
    pub(crate) fn mark(&self, list: &ID3D12GraphicsCommandList, name: Cow<'static, str>) {
        let Some(words) = words() else { return };
        let Some(row) = self.0.get_or_init(|| take(words, false)) else { return };
        let (number, written) = {
            let mut names = lock(&row.names);
            if names.len() == NAMED {
                return;
            }
            names.push(name);
            let number = names.len() as u32;
            (number, written(number, &names, crate::indirect::skin_list_bound()))
        };
        if written {
            write(words, row.slot, list, number);
        }
    }

    /// The work marked last runs `program` too, one of many in it (a batch of mesh records): kept for a
    /// report, in the order recorded, with nothing written on the card (`LARP_LOST_LOOK`).
    pub(crate) fn within(&self, program: &'static str) {
        self.within_all([program]);
    }

    /// [`Marks::within`] for several programs in turn, noted at once.
    pub(crate) fn within_all(&self, programs: impl IntoIterator<Item = &'static str>) {
        let Some(row) = self.row() else { return };
        let number = lock(&row.names).len() as u32;
        if number == 0 {
            return;
        }
        let mut within = lock(&row.within);
        for program in programs {
            if within.len() < WITHIN && within.last() != Some(&(number, program)) {
                within.push((number, program));
            }
        }
    }

    /// Where the list is to copy the sizes of work `which` of [`LOOKED`], right before it: the buffer
    /// and the byte, room for four words. None: the list has no marks, or the memory no room for them.
    pub(crate) fn sizes(&self, which: usize) -> Option<(&'static ID3D12Resource, u64)> {
        let (words, row) = (words()?, self.row()?);
        words.sizes_of(row.slot, which)?;
        row.sizes.fetch_or(1 << which, Relaxed);
        row.no_sizes(words);
        Some((&words.buffer, Words::sizes_at(row.slot, which) as u64))
    }

    /// The list is to build these, in turn: kept for a report, with nothing written on the card.
    pub(crate) fn builds(&self, builds: impl IntoIterator<Item = Build>) {
        let Some(row) = self.row() else { return };
        let (kept, more) = &mut *lock(&row.builds);
        for build in builds {
            if kept.len() < BUILDS { kept.push(build) } else { *more += 1 }
        }
    }

    /// `list` is about to be closed.
    pub(crate) fn close(&self, list: &ID3D12GraphicsCommandList) {
        let (Some(words), Some(row)) = (words(), self.row()) else { return };
        let count = lock(&row.names).len() as u32;
        if count != 0 {
            row.closed.store(count + 1, Relaxed);
            write(words, row.slot, list, count + 1);
        }
    }

    /// `list`, an open one, is to run in the place of this list, whose commands were lost for want of
    /// memory or are left out behind such a list: it writes the words, at its start and `end`. This
    /// list has not run, so they stand at 0.
    pub(crate) fn in_place(&self, list: &ID3D12GraphicsCommandList, end: bool) {
        if let (Some(words), Some(row)) = (words(), self.row()) {
            write(words, row.slot, list, if end { 2 } else { 1 });
        }
    }

    /// The list of [`Marks::in_place`] is closed and will be sent: what is told of this one is told of
    /// it. Without this the words never came to the lost marks' count, and a report named work as not
    /// finished that no card was given.
    pub(crate) fn replaced(&self) {
        if let Some(row) = self.row() {
            *lock(&row.names) = vec![Cow::Borrowed("layer: a list's barriers alone, its work lost or left out for want of memory")];
            row.closed.store(2, Relaxed);
            row.sizes.store(0, Relaxed);
            *lock(&row.builds) = Default::default();
        }
    }

    /// The list goes in submission `number` as its `place`th on host queue `queue`.
    pub(crate) fn sent(&self, number: u64, place: usize, queue: usize) {
        if let (Some(words), Some(row)) = (words(), self.row()) {
            // (One sent again with no reset has run: its words would say it is done already.)
            for word in words.of(row.slot) {
                word.store(0, Relaxed);
            }
            row.no_sizes(words);
            *lock(&row.sent) = (number, place as u32, queue);
        }
    }

    /// Its marks' names, and the programs within them with the marks' numbers.
    #[cfg(test)]
    pub(crate) fn named(&self) -> (Vec<String>, Vec<(u32, &'static str)>) {
        self.row().map_or_else(Default::default, |row| {
            (lock(&row.names).iter().map(|n| n.to_string()).collect(), lock(&row.within).clone())
        })
    }

    /// Its words, begun and done, and the number of its close.
    #[cfg(test)]
    pub(crate) fn stand(&self) -> Option<[u32; 3]> {
        let row = self.row()?;
        let [begun, done] = words()?.of(row.slot).map(|w| w.load(Relaxed));
        Some([begun, done, row.closed.load(Relaxed)])
    }

    /// The card is done with the list, which is recorded anew.
    pub(crate) fn reset(&self) {
        let (Some(words), Some(row)) = (words(), self.row()) else { return };
        lock(&row.names).clear();
        lock(&row.within).clear();
        row.closed.store(0, Relaxed);
        row.sizes.store(0, Relaxed);
        {
            let (kept, more) = &mut *lock(&row.builds);
            kept.clear();
            *more = 0;
        }
        *lock(&row.sent) = (0, 0, 0);
        for word in words.of(row.slot) {
            word.store(0, Relaxed);
        }
    }
}

/// The layer's own lists ([`crate::cardzones::layer`]) that have words: far more than are in flight, used in turn.
const LAYER_LISTS: usize = 512;

static LAYERS: Mutex<(usize, Vec<std::sync::Arc<Row>>)> = Mutex::new((0, Vec::new()));

thread_local! {
    /// The layer's own lists open on this thread: the list, its row and whether it goes ahead of its submission's.
    static OPEN: std::cell::RefCell<Vec<(usize, std::sync::Arc<Row>, bool)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// `list`, one of the layer's own, open, begins: all of it is `name`.
pub(crate) fn layer(list: &ID3D12GraphicsCommandList, ahead: bool, name: &'static str) {
    if !on() {
        return;
    }
    let Some(words) = words() else { return };
    let row = {
        let mut layers = lock(&LAYERS);
        let (next, rows) = &mut *layers;
        if rows.len() < LAYER_LISTS {
            let Some(row) = take(words, true) else { return };
            rows.push(row.clone());
            row
        } else {
            *next = (*next + 1) % LAYER_LISTS;
            rows[*next].clone()
        }
    };
    row.closed.store(0, Relaxed);
    *lock(&row.names) = vec![Cow::Borrowed(name)];
    for word in words.of(row.slot) {
        word.store(0, Relaxed);
    }
    write(words, row.slot, list, 1);
    OPEN.with_borrow_mut(|open| {
        // (One that did not come to its close stays here no longer than the thread's next few.)
        if open.len() == 8 {
            open.remove(0);
        }
        open.push((list.as_raw() as usize, row, ahead));
    });
}

static COPIES_MARKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// [`layer`] for `list` of the copy queue's, where the device can write words there. (A report has it
/// among the graphics queue's, which waits for it, by this name.)
pub(crate) fn copies(list: &ID3D12GraphicsCommandList) {
    static CAN: OnceLock<bool> = OnceLock::new();
    let can = || {
        let mut o = D3D12_FEATURE_DATA_D3D12_OPTIONS3::default();
        // SAFETY: a plain query into a structure of the size given.
        let asked = crate::host::host().is_some_and(|host| unsafe {
            host.device
                .CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS3, (&raw mut o).cast(), size_of_val(&o) as u32)
                .is_ok()
        });
        asked && o.WriteBufferImmediateSupportFlags.0 & D3D12_COMMAND_LIST_SUPPORT_FLAG_COPY.0 != 0
    };
    if on() && *CAN.get_or_init(can) {
        layer(list, true, COPIES);
        COPIES_MARKED.store(true, Relaxed);
    }
}

/// `list` ([`layer`]) is about to be closed.
pub(crate) fn layer_close(list: &ID3D12GraphicsCommandList) {
    if !on() {
        return;
    }
    let Some(words) = words() else { return };
    let row = OPEN.with_borrow_mut(|open| {
        let at = open.iter().rposition(|(l, ..)| *l == list.as_raw() as usize)?;
        Some(open.swap_remove(at))
    });
    if let Some((_, row, ahead)) = row {
        *lock(&row.sent) = (crate::host::started(), if ahead { 0 } else { u32::MAX }, crate::queues::GRAPHICS);
        row.closed.store(2, Relaxed);
        write(words, row.slot, list, 2);
    }
}

fn write(words: &Words, slot: u32, list: &ID3D12GraphicsCommandList, number: u32) {
    let Ok(list2) = list.cast::<ID3D12GraphicsCommandList2>() else { return };
    let at = words.gpu + u64::from(slot) * SLOT_BYTES as u64;
    let what = [0, 4].map(|by| D3D12_WRITEBUFFERIMMEDIATE_PARAMETER { Dest: at + by, Value: number });
    let how = [D3D12_WRITEBUFFERIMMEDIATE_MODE_MARKER_IN, D3D12_WRITEBUFFERIMMEDIATE_MODE_MARKER_OUT];
    // SAFETY: an open list; two words of our buffer, which stays, in the state writes of this kind ask for.
    unsafe { list2.WriteBufferImmediate(2, what.as_ptr(), Some(how.as_ptr())) };
}

/// A list sent and not finished, as its words and names have it.
#[derive(Clone, Debug, PartialEq)]
struct Stand {
    queue: usize,
    submission: u64,
    place: u32,
    begun: u32,
    done: u32,
    closed: u32,
    /// Of the work begun and not finished, or for a list not begun its first.
    names: Vec<String>,
    /// Its words of [`SIZES_BYTES`], if it copies them.
    /// Those the list copies, each with its place in [`LOOKED`].
    sizes: Vec<(usize, [u32; 4])>,
    /// The structures it builds, and how many more.
    builds: (Vec<Build>, u32),
}

/// Of a list's works those that may be begun and not finished.
fn open<'a>(begun: u32, done: u32, closed: u32, names: &'a [Cow<'static, str>]) -> &'a [Cow<'static, str>] {
    let from = done.max(1);
    let to = (begun.max(done).max(1) + 1..closed).find(|&n| written(n, names, crate::indirect::skin_list_bound())).unwrap_or(closed) - 1;
    names.get(from as usize - 1..(to as usize).min(names.len())).unwrap_or_default()
}

/// What stands between a mark's name and its work's programs ([`with_programs`]).
pub(crate) const PROGRAMS: &str = " [programs, ";
/// The characters of a line: a crash record cuts longer ones.
const WIDE: usize = 1_400;
const ON: &str = "card marks: (goes on) ";

/// Whether `line` is the rest of the one before it.
pub(crate) fn goes_on(line: &str) -> bool {
    line.starts_with(ON)
}

/// `line` in lines short enough for a crash record, parted at spaces.
fn parted(line: &str) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in line.split_inclusive(' ') {
        if lines[lines.len() - 1].len() + word.len() > WIDE {
            lines.push(ON.to_owned());
        }
        lines.last_mut().expect("one at least").push_str(word);
    }
    lines
}

/// The name `name` of mark `number` with the programs `within` its work, if any were kept.
fn with_programs(name: &str, number: u32, within: &[(u32, &'static str)]) -> String {
    let short = |program: &str| program.trim_start_matches("draws: ").replace("-records", "").replace("vertex ", "").replace("mesh ", "").replace(" + pixel ", "+");
    let programs: Vec<String> = within.iter().filter(|w| w.0 == number).map(|w| short(w.1)).collect();
    if programs.is_empty() { name.to_owned() } else { format!("{name}{PROGRAMS}{} in turn: {}]", programs.len(), programs.join("; ")) }
}

/// The most works of a list a line names.
const SAID: usize = 12;

/// The name of the copy queue's lists ([`copies`]).
const COPIES: &str = "layer: copies from upload memory, on the copy queue";

/// Of the copy queue's lists sent and not finished how many there are, and the first: its submission and
/// whether the card began it. None: the marks could not be read, or the queue's lists have none.
pub(crate) fn first_copies() -> Option<(usize, Option<(u64, bool)>)> {
    // (Asked once a list of the queue had words.)
    if !on() || !COPIES_MARKED.load(Relaxed) {
        return None;
    }
    let all = stands()?;
    let copies: Vec<&Stand> = all.iter().filter(|s| s.names.first().is_some_and(|n| n == COPIES)).collect();
    Some((copies.len(), copies.first().map(|s| (s.submission, s.begun != 0))))
}

/// Which of the places with a switch of its own ([`crate::losslearned`]) the card stands at.
pub(crate) fn stands_at() -> Option<crate::losslearned::Place> {
    if on() { place_of(&stands()?) } else { None }
}

/// By the first list begun and not finished, if a mark or two of works are open in it (more are no
/// place); with none begun, by the first in line.
fn place_of(all: &[Stand]) -> Option<crate::losslearned::Place> {
    use crate::losslearned::Place;
    let Some(first) = all.iter().find(|s| s.begun != 0) else {
        return all.first().filter(|s| s.names.first().is_some_and(|n| n == COPIES)).map(|_| Place::Copies);
    };
    let has = |program: &str| first.names.len() <= 8 && first.names.iter().any(|n| n.contains(program));
    if has(crate::indirect::WINDOWS) {
        Some(Place::Windows)
    } else if has("25ebc92075b62822") {
        // (`VS_TiledLighting`: draws in a row share one name, the first one's.)
        Some(Place::Light)
    } else {
        None
    }
}

fn stands() -> Option<Vec<Stand>> {
    let words = words()?;
    let finished = crate::host::finished();
    // (A report must not wait for a thread that stopped with a lock.)
    let table = TABLE.try_lock().ok()?;
    let mut all: Vec<Stand> = table
        .rows
        .iter()
        .flatten()
        .filter_map(|row| {
            let (submission, place, queue) = *row.sent.try_lock().ok()?;
            let [begun, done] = words.of(row.slot).map(|w| w.load(Relaxed));
            let closed = row.closed.load(Relaxed);
            // (A list of the layer's own that was not sent after all is as old as its number says.)
            let old = row.layer && submission < finished;
            if submission == 0 || closed == 0 || done >= closed || old {
                return None;
            }
            let names = row.names.try_lock().ok()?;
            // Mark `done` was reached with all before it finished: its own work is the first not finished.
            // (Those up to the next mark written may have begun with the last.)
            let within = row.within.try_lock().ok()?;
            let from = done.max(1);
            let names = open(begun, done, closed, &names).iter().zip(from..).map(|(n, at)| with_programs(n, at, &within)).collect();
            let copied = row.sizes.load(Relaxed);
            let sizes = (0..LOOKED.len())
                .filter(|w| copied & 1 << w != 0)
                .filter_map(|w| Some((w, words.sizes_of(row.slot, w)?.map(|word| word.load(Relaxed)))))
                .collect();
            let builds = row.builds.try_lock().ok()?.clone();
            Some(Stand { queue, submission, place, begun, done, closed, names, sizes, builds })
        })
        .collect();
    all.sort_by_key(|s| (s.queue, s.submission, s.place));
    Some(all)
}

/// Lines for the report of a lost card: for each host queue the lists the card had begun and not
/// finished, with the work in them, and the first it had not begun.
pub(crate) fn said() -> Vec<String> {
    if !on() {
        return Vec::new();
    }
    match stands() {
        Some(all) => told(&all),
        None => vec!["card marks: none could be read".to_owned()],
    }
}

fn place(place: u32) -> String {
    match place {
        u32::MAX => "a list of the layer's own".to_owned(),
        n => format!("list {n}"),
    }
}

/// What the card had copied of the sizes of work `which` of [`LOOKED`].
fn sizes_said(which: usize, [x, y, z, count]: [u32; 4]) -> String {
    let of = LOOKED[which];
    let draws = of == crate::indirect::GLOW;
    if [x, y, z, count] == [NO_SIZES; 4] {
        let kind = if draws { "draws: vertex" } else { "compute" };
        return format!("no sizes of {kind} {of} arrived: not reached, or not written out in time");
    }
    if draws {
        return format!("draws: vertex {of}, the last record given: count {x:#x}, instances {y:#x}, then {z:#x}, {count:#x} (one that asks for too much ran empty)");
    }
    if which != 0 {
        return format!("compute {of}, the record given: {x} x {y} x {z} groups (over 65535 in one it ran empty)");
    }
    let count = if count == NO_SIZES { "not read".to_owned() } else { count.to_string() };
    format!("compute {of} was given {x} x {y} x {z} groups, made of a count of {count} (32 a group; at most 163840 are expected)")
}

/// The structures a list builds, in turn.
fn builds_said((builds, more): &(Vec<Build>, u32)) -> String {
    let kb = |bytes: u64| bytes.div_ceil(1024);
    let one = |b: &Build| {
        let scratch = b.given.map_or("of the layer's own".to_owned(), |g| format!("of {} KB given", kb(g)));
        let sizes = format!("{} KB, scratch {} KB {scratch}", kb(b.bytes), kb(b.scratch));
        if b.top {
            return format!("top level {}, {} instances, {sizes}", b.how, b.count);
        }
        let (indices, positions) = b.decoded;
        format!(
            "bottom level {}, {} geometries ({indices} with indices decoded, {positions} with positions), {} triangles, {} vertices, \
             the largest {} triangles of {} vertices, {sizes}",
            b.how, b.count, b.triangles, b.vertices, b.largest.0, b.largest.1
        )
    };
    let left = if *more > 0 { format!("; {more} more") } else { String::new() };
    format!("builds {} structures in turn: {}{left}", builds.len() + *more as usize, builds.iter().map(one).collect::<Vec<_>>().join("; "))
}

fn told(all: &[Stand]) -> Vec<String> {
    let mut lines = Vec::new();
    for queue in all.chunk_by(|a, b| a.queue == b.queue) {
        let name = crate::queues::name(queue[0].queue);
        let begun: Vec<&Stand> = queue.iter().filter(|s| s.begun != 0).collect();
        lines.push(format!(
            "card marks: {name} queue: {} lists sent and not finished, {} of them begun",
            queue.len(),
            begun.len()
        ));
        for s in begun.iter().take(8) {
            // The first is what the rest wait for; many at once are named from both ends.
            let names = if s.names.len() <= SAID {
                s.names.join(" | ")
            } else {
                let (head, tail) = (&s.names[..SAID / 2], &s.names[s.names.len() - SAID / 2..]);
                format!("{} | ({} more) | {}", head.join(" | "), s.names.len() - SAID, tail.join(" | "))
            };
            let place = place(s.place);
            lines.extend(parted(&format!(
                "card marks: {name} queue, submission {}, {place}: done up to mark {} of {}, begun up to {}; not finished: {names}",
                s.submission, s.done, s.closed, s.begun
            )));
            for &(which, sizes) in &s.sizes {
                lines.push(format!("card marks: {name} queue, submission {}, {place}: {}", s.submission, sizes_said(which, sizes)));
            }
            if !s.builds.0.is_empty() {
                lines.extend(parted(&format!("card marks: {name} queue, submission {}, {place}: {}", s.submission, builds_said(&s.builds))));
            }
        }
        if let Some(next) = queue.iter().find(|s| s.begun == 0) {
            lines.push(format!(
                "card marks: {name} queue, the first list not begun: submission {}, {}: {}",
                next.submission,
                place(next.place),
                next.names.first().map_or("no work named", String::as_str)
            ));
        }
    }
    if lines.is_empty() {
        lines.push("card marks: every list sent was finished".to_owned());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;

    fn stand(submission: u64, place: u32, begun: u32, done: u32, names: &[&str]) -> Stand {
        Stand { queue: crate::queues::GRAPHICS, submission, place, begun, done, closed: 9, names: names.iter().map(|n| n.to_string()).collect(), sizes: Vec::new(), builds: Default::default() }
    }

    #[test]
    fn a_report_says_the_sizes_the_card_was_given() {
        let at = |sizes| Stand { sizes: vec![(0, sizes)], ..stand(7, 8, 1, 1, &["compute ba8d7e9186d13c60"]) };
        let line = |sizes| told(&[at(sizes)])[2].clone();
        assert_eq!(told(&[at([12, 1, 1, 371])]).len(), 3);
        assert_eq!(
            line([12, 1, 1, 371]),
            "card marks: graphics queue, submission 7, list 8: compute ba8d7e9186d13c60 was given 12 x 1 x 1 groups, made of a \
             count of 371 (32 a group; at most 163840 are expected)"
        );
        assert!(line([1 << 27, 1, 1, NO_SIZES]).contains("given 134217728 x 1 x 1 groups, made of a count of not read"));
        assert!(line([NO_SIZES; 4]).ends_with("no sizes of compute ba8d7e9186d13c60 arrived: not reached, or not written out in time"));
        // Of a list not begun, and of one without them, nothing.
        assert_eq!(told(&[Stand { begun: 0, done: 0, ..at([12, 1, 1, 371]) }]).len(), 2);
        assert_eq!(told(&[stand(7, 8, 1, 1, &["compute a"])]).len(), 2);
        // The works of the skin's list, those the list copied.
        let lines = told(&[Stand { sizes: vec![(1, [240, 1, 1, NO_SIZES]), (3, [6, 0x3f5f_aabd, 0, 1])], ..stand(7, 8, 1, 1, &["compute a"]) }]);
        assert!(lines[2].contains("compute e3730d3d043e0d90, the record given: 240 x 1 x 1 groups"), "{}", lines[2]);
        assert!(lines[3].contains("vertex 5661fc67ffeefd94, the last record given: count 0x6, instances 0x3f5faabd, then 0x0, 0x1"), "{}", lines[3]);
        assert!(sizes_said(3, [NO_SIZES; 4]).starts_with("no sizes of draws: vertex 5661fc67ffeefd94 arrived"));
    }

    #[test]
    fn a_report_says_what_structures_the_list_builds() {
        let bottom = Build { how: "built", count: 3, triangles: 900, vertices: 700, largest: (500, 400), decoded: (1, 2), bytes: 70_000, scratch: 9_000, given: Some(65_536), ..Default::default() };
        let top = Build { how: "built", top: true, count: 40, bytes: 1, scratch: 2, ..Default::default() };
        let with = |builds| Stand { builds, ..stand(7, 8, 1, 1, &["layer: ray-tracing structure builds"]) };
        let lines = told(&[with((vec![bottom, top], 0))]);
        assert_eq!(
            lines[2],
            "card marks: graphics queue, submission 7, list 8: builds 2 structures in turn: bottom level built, 3 geometries (1 with \
             indices decoded, 2 with positions), 900 triangles, 700 vertices, the largest 500 triangles of 400 vertices, 69 KB, scratch \
             9 KB of 64 KB given; top level built, 40 instances, 1 KB, scratch 1 KB of the layer's own"
        );
        // A full list stays readable in a crash record, and one not begun says nothing.
        let long = told(&[with((vec![bottom; BUILDS], 9))]);
        assert!(long.iter().all(|l| l.len() <= WIDE + 40) && long[2].contains("builds 33 structures") && long[long.len() - 1].ends_with("; 9 more"), "{long:?}");
        assert!(long[3..].iter().all(|l| goes_on(l)));
        assert_eq!(told(&[Stand { begun: 0, done: 0, ..with((vec![top], 0)) }]).len(), 2);
    }

    /// The decoders of a build's inputs, the copies behind them and the builds each have a mark of their own.
    #[test]
    fn the_works_of_a_build_are_told_apart() {
        let names: Vec<Cow<'static, str>> = [
            "compute 72f552f4553fb5f9",
            "layer: indices and positions decoded for the builds",
            "layer: position copies for the builds",
            "layer: ray-tracing structure builds",
            "compute 969c1cef8b783b39",
            "compute a",
        ]
        .map(Cow::Borrowed)
        .to_vec();
        assert_eq!((1..=6).filter(|&n| written(n, &names, false)).collect::<Vec<_>>(), [1, 2, 3, 4, 5]);
    }

    /// Each work of the light under skin and the windows' glow behind it has a mark on the card where it is
    /// asked for, and there alone.
    #[test]
    fn the_works_of_the_light_under_skin_are_told_apart() {
        let names: Vec<Cow<'static, str>> = [
            "layer: a list start",
            "compute 6f3102255ddcda63",
            "compute 49460c1d1b5fafa0",
            "compute 3ae51cc2b30eae9f",
            "compute e3730d3d043e0d90",
            "compute 3ae51cc2b30eae9f",
            "compute 139e01b0f71621d9",
            "draws: vertex 1d2c970773ce2183 + pixel e070816c3b889df0",
            "draws: vertex 5d3a25d932263bb7 + pixel c94c4c7b5775cc2b",
            "draws: vertex 5661fc67ffeefd94 + pixel b611cae927f41d36",
            "draws: vertex 39936c25c221af47 + pixel 1407289e381df336",
            "compute 2cfa4a6ad9ef005a",
        ]
        .map(Cow::Borrowed)
        .to_vec();
        let on = |skin| (1..=names.len() as u32).filter(|&n| written(n, &names, skin)).collect::<Vec<_>>();
        assert_eq!(on(false), [1, 5, 9], "one in four, as before");
        assert_eq!(on(true), [1, 4, 5, 6, 7, 8, 9, 10, 11]);
    }

    #[test]
    fn every_mark_is_written_when_asked() {
        let names: Vec<Cow<'static, str>> = (0..9).map(|k| Cow::Owned(format!("compute {k:016x}"))).collect();
        let of = |all| (1..=9).filter(|&n| written_by(step_of(all), n, &names, false)).collect::<Vec<_>>();
        assert_eq!(of(true), (1..=9).collect::<Vec<_>>());
        assert_eq!(of(false), [1, 5, 9]);
    }

    #[test]
    fn the_sizes_lie_behind_the_marks_words() {
        assert_eq!(Words::sizes_at(0, 0), SLOTS * SLOT_BYTES);
        assert_eq!(Words::sizes_at(SLOTS as u32 - 1, 0) + SIZES_BYTES, SLOTS * (SLOT_BYTES + SIZES_BYTES));
        assert_eq!(SLOTS * (SLOT_BYTES + SIZES_BYTES) % (1 << 16), 0, "a heap over memory is of whole 64 KB");
    }

    #[test]
    fn a_report_names_what_was_begun_and_the_first_not_begun() {
        let all = [stand(7, 2, 4, 3, &["layer: a pass", "compute b"]), stand(7, 3, 0, 0, &["draws: c"]), stand(8, 0, 0, 0, &["draws: d"])];
        let lines = told(&all);
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines[0].contains("graphics queue: 3 lists sent and not finished, 1 of them begun"), "{lines:?}");
        assert!(lines[1].contains("submission 7, list 2: done up to mark 3 of 9, begun up to 4; not finished: layer: a pass | compute b"), "{lines:?}");
        assert!(lines[2].contains("submission 7, list 3: draws: c"), "{lines:?}");
        assert_eq!(told(&[]), ["card marks: every list sent was finished"]);
    }

    /// Names and marks as players' reports had them.
    #[test]
    fn a_stand_is_a_place_with_a_switch_or_none() {
        use crate::losslearned::Place;
        let copies = stand(25629, 0, 0, 0, &[COPIES]);
        let next = stand(25629, 1, 0, 0, &["compute b4db8c3785b6fbc5"]);
        assert_eq!(place_of(&[copies.clone(), next.clone()]), Some(Place::Copies));
        assert_eq!(place_of(&[next.clone(), copies.clone()]), None, "not the first in line");
        let windows = ["compute 5741294cf872ffb9", "compute f11c3ddeaeb7d602", "compute a1f6cdf8874960a9", "draws: vertex 81749e9de9a48b7b + pixel a09dcf112c9345a7"];
        assert_eq!(place_of(&[stand(7, 31, 1, 1, &windows), copies.clone()]), Some(Place::Windows));
        assert_eq!(place_of(&[stand(7, 31, 1, 1, &windows[..2])]), None);
        let light = ["draws: vertex cb47fdb3b37b7880 + pixel b335d5633b1ed53f", "draws: vertex 25ebc92075b62822 + pixel 1cd9bc634417a981"];
        assert_eq!(place_of(&[stand(7, 31, 1, 1, &light)]), Some(Place::Light));
        assert_eq!(place_of(&[stand(7, 30, 1, 1, &["compute a"]), stand(7, 31, 1, 1, &light)]), None, "a list before it is open");
        let many: Vec<&str> = std::iter::repeat_n("compute a", 8).chain([light[1]]).collect();
        assert_eq!(place_of(&[stand(7, 31, 9, 1, &many)]), None);
        assert_eq!(place_of(&[]), None);
    }

    #[test]
    fn the_shadow_masks_are_told_apart() {
        let list = |names: &[&str]| names.iter().map(|n| Cow::Owned(n.to_string())).collect::<Vec<Cow<'static, str>>>();
        let said = |begun, done, closed, names: &[Cow<'static, str>]| open(begun, done, closed, names).iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let masks = list(&["compute 0a5ecfee6b79e13b", "compute 5cf00dc39042edaf", "compute 495c6013589afd60", "compute 0ea6fac38d096770", "compute a"]);
        assert_eq!((1..=5).filter(|&n| written(n, &masks, false)).collect::<Vec<_>>(), [1, 2, 3, 4, 5]);
        assert_eq!(said(1, 1, 6, &masks), ["compute 0a5ecfee6b79e13b"]);
        assert_eq!(said(3, 2, 6, &masks), ["compute 5cf00dc39042edaf", "compute 495c6013589afd60"]);
        // Others share a mark by fours, and the work behind one of these has its own, so that its end is seen.
        let mixed = list(&["compute a", "compute b", "compute 0a5ecfee6b79e13b", "compute c", "compute d", "compute e", "compute f"]);
        assert_eq!((1..=7).filter(|&n| written(n, &mixed, false)).collect::<Vec<_>>(), [1, 3, 4, 5]);
        assert_eq!(said(1, 1, 8, &mixed), ["compute a", "compute b"]);
        assert_eq!(said(3, 3, 8, &mixed), ["compute 0a5ecfee6b79e13b"]);
        assert_eq!(said(5, 5, 8, &mixed), ["compute d", "compute e", "compute f"]);
        assert_eq!(said(0, 0, 8, &mixed), ["compute a", "compute b"]);
    }

    #[test]
    fn the_first_works_of_the_sky_are_told_apart() {
        let names = [
            "draws: vertex 88dc833624e2c5ec + pixel a7cfe758751c20aa",
            "compute 88994c3496045f51",
            "compute fb9c7f430da14c4c",
            "compute e3d5f313df8f0bd0",
            "compute 5fae02b711504eee",
            "compute a64f464c720ebaed",
        ]
        .map(Cow::Borrowed);
        assert_eq!((1..=6).filter(|&n| written(n, &names, false)).collect::<Vec<_>>(), [1, 2, 3, 4, 5]);
        // Two real losses stood at 1 and could name all four.
        for n in 1..=4 {
            assert_eq!(open(n, n, 7, &names), &names[n as usize - 1..n as usize]);
        }
    }

    #[test]
    fn the_works_behind_the_depth_of_field_are_told_apart() {
        let names = [
            "compute a",
            "compute b",
            "compute c",
            "compute d",
            "draws: vertex e732a8b4bea4c0dd + pixel 456f02b52910aabc",
            "layer: screen probes, the lit colour kept",
            "layer: the upscaler's evaluation",
            "layer: NIS sharpening of DLSS's picture",
            "layer: the frame's inputs copied for frame generation",
            "compute e",
            "compute f",
        ]
        .map(Cow::Borrowed);
        assert_eq!((1..=11).filter(|&n| written(n, &names, false)).collect::<Vec<_>>(), [1, 5, 6, 7, 8, 9, 10]);
        // A real loss stood at 5 of 9 and could name all four.
        for n in 5..=8 {
            assert_eq!(open(n, n, 9, &names), &names[n as usize - 1..n as usize]);
        }
        assert!(!APART.contains(&0), "each is 16 bytes or longer");
        assert!(!APART.contains(&tail("layer: a")) && !APART.contains(&tail("")));
    }

    #[test]
    fn the_programs_of_a_batch_are_named_with_its_mark() {
        let within = [(3, "draws: vertex a-records"), (5, "draws: vertex b-records + pixel c"), (5, "mesh a")];
        assert_eq!(with_programs("batch, draws", 5, &within), "batch, draws [programs, 2 in turn: b+c; a]");
        // A full batch: nothing is cut in a crash record, which takes 1,500 characters a line.
        let program: &'static str = "draws: vertex f2b41c6914a39f9f-records + pixel e6bc7adbe2d3542b";
        let full = with_programs("batch, draws", 1, &[(1, program); 128]);
        let lines = told(&[stand(1, 1, 1, 1, &[&full])]);
        assert!(lines.len() <= 6 && lines.iter().all(|l| l.len() <= 1_500), "{}", lines.len());
        assert_eq!(lines.join("").matches("f2b41c6914a39f9f+e6bc7adbe2d3542b").count(), 128);
        assert_eq!(with_programs("batch, draws", 4, &within), "batch, draws");
    }

    /// A list's marks as [`Marks::mark`] leaves them, on no device and in no table.
    fn marks_of(names: Vec<Cow<'static, str>>) -> std::mem::ManuallyDrop<Marks> {
        let row = Row { slot: 0, names: Mutex::new(names), within: Mutex::default(), closed: AtomicU32::new(0), sent: Mutex::default(), builds: Mutex::default(), layer: false, sizes: AtomicU32::new(0) };
        std::mem::ManuallyDrop::new(Marks(OnceLock::from(Some(std::sync::Arc::new(row)))))
    }

    #[test]
    fn a_whole_batch_is_noted_as_its_programs_one_by_one() {
        let programs = ["draws: vertex a", "draws: vertex a", "draws: vertex b", "draws: vertex a"];
        let (one, all) = (marks_of(vec!["x".into(), "batch, draws".into()]), marks_of(vec!["x".into(), "batch, draws".into()]));
        programs.iter().for_each(|p| one.within(p));
        all.within_all(programs);
        let noted = |m: &Marks| lock(&m.row().unwrap().within).clone();
        assert_eq!(noted(&all), noted(&one));
        assert_eq!(noted(&all), [(2, programs[0]), (2, programs[2]), (2, programs[0])]);
        let none = marks_of(Vec::new());
        none.within_all(programs);
        assert!(noted(&none).is_empty(), "no mark, nothing to be within");
        // Past the marks a list may name the programs go to the last of them, and past what it keeps nowhere.
        let full = marks_of((0..NAMED).map(|n| Cow::Owned(format!("batch {n}"))).collect());
        full.within_all(programs);
        assert!(noted(&full).iter().all(|w| w.0 == NAMED as u32));
        full.within_all(programs.into_iter().cycle().take(3 * WITHIN));
        assert_eq!(noted(&full).len(), WITHIN);
    }

    #[test]
    fn many_works_are_named_from_both_ends() {
        let names: Vec<String> = (0..40).map(|i| format!("w{i}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let lines = told(&[stand(1, 1, 8, 1, &names)]);
        assert!(lines[1].contains("w0 | w1") && lines[1].contains("(28 more)") && lines[1].ends_with("w39"), "{lines:?}");
    }

    struct Bench {
        device: ID3D12Device,
        queue: ID3D12CommandQueue,
        fence: ID3D12Fence,
        root: ID3D12RootSignature,
        work: ID3D12PipelineState,
        buffer: ID3D12Resource,
    }

    impl Bench {
        /// On the first card, or the system's software device.
        fn new(software: bool) -> Bench {
            use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
            // SAFETY: plain creations.
            unsafe {
                let mut device: Option<ID3D12Device> = None;
                if software {
                    let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
                    let adapter: IDXGIAdapter = factory.EnumWarpAdapter().expect("the software adapter");
                    D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device");
                } else {
                    D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device");
                }
                Self::on(device.expect("a device"))
            }
        }

        fn on(device: ID3D12Device) -> Bench {
            use windows::core::s;
            // SAFETY: plain creations.
            unsafe {
                let queue = device
                    .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                    .expect("a queue");
                let fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
                let uav = D3D12_ROOT_PARAMETER {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE_UAV,
                    Anonymous: D3D12_ROOT_PARAMETER_0 { Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: 0, RegisterSpace: 0 } },
                    ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
                };
                let desc = D3D12_ROOT_SIGNATURE_DESC { NumParameters: 1, pParameters: &uav, ..Default::default() };
                let mut blob = None;
                D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None).expect("serialized");
                let blob = blob.expect("a blob");
                let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
                let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes).expect("a root signature");
                let text = b"RWByteAddressBuffer b : register(u0); [numthreads(64,1,1)] void main(uint3 i : SV_DispatchThreadID) { uint v; for (uint k = 0; k < 8; k++) b.InterlockedAdd(i.x * 4, k, v); }";
                let mut code = None;
                windows::Win32::Graphics::Direct3D::Fxc::D3DCompile(
                    text.as_ptr().cast(), text.len(), None, None, None, s!("main"), s!("cs_5_0"), 0, 0, &mut code, None,
                )
                .expect("compiled");
                let code = code.expect("code");
                let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.GetBufferPointer(), BytecodeLength: code.GetBufferSize() },
                    ..Default::default()
                };
                let work = device.CreateComputePipelineState(&desc).expect("a pipeline");
                let buffer = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: 1 << 20,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                    ..Default::default()
                };
                let mut made: Option<ID3D12Resource> = None;
                device
                    .CreateCommittedResource(
                        &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                        D3D12_HEAP_FLAG_NONE,
                        &buffer,
                        D3D12_RESOURCE_STATE_COMMON,
                        None,
                        &mut made,
                    )
                    .expect("a buffer");
                Bench { device, queue, fence, root, work, buffer: made.expect("a buffer") }
            }
        }

        fn list(&self) -> (ID3D12CommandAllocator, ID3D12GraphicsCommandList) {
            // SAFETY: plain creations.
            unsafe {
                let alloc: ID3D12CommandAllocator = self.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("a pool");
                let list: ID3D12GraphicsCommandList =
                    self.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).expect("a list");
                list.SetComputeRootSignature(&self.root);
                list.SetPipelineState(&self.work);
                list.SetComputeRootUnorderedAccessView(0, self.buffer.GetGPUVirtualAddress());
                (alloc, list)
            }
        }

        fn run(&self, list: &ID3D12GraphicsCommandList, value: u64) {
            // SAFETY: a closed list, our queue and fence.
            unsafe {
                self.queue.ExecuteCommandLists(&[Some(list.cast().expect("a list"))]);
                self.queue.Signal(&self.fence, value).expect("signalled");
                self.fence.SetEventOnCompletion(value, windows::Win32::Foundation::HANDLE::default()).expect("run");
            }
        }
    }

    /// The words lie in memory of our own, hold what the queue has reached, and stand where a queue stops: held at a wait
    /// inside a submission, the second list is not begun and the first is done.
    #[test]
    fn the_words_say_how_far_a_queue_came() {
        let _one = crate::softdevice::one();
        let b = Bench::new(true);
        let words = Words::new(&b.device, false).expect("the software device takes a heap over our memory");
        let ((_a, one), (_b, two)) = (b.list(), b.list());
        write(&words, 0, &one, 1);
        // SAFETY: open lists of ours.
        unsafe { one.Dispatch(1, 1, 1) };
        write(&words, 0, &one, 2);
        write(&words, 1, &two, 1);
        // SAFETY: as above.
        unsafe {
            one.Close().expect("closed");
            two.Close().expect("closed");
        }
        b.run(&one, 1);
        assert_eq!(words.of(0).map(|w| w.load(Relaxed)), [2, 2]);
        assert_eq!(words.of(1).map(|w| w.load(Relaxed)), [0, 0]);
        b.run(&two, 2);
        assert_eq!(words.of(1).map(|w| w.load(Relaxed)), [1, 1]);
    }

    /// The sizes come to their own list's four words, and no others change.
    #[test]
    fn the_card_copies_the_sizes_behind_the_words() {
        let _one = crate::softdevice::one();
        let b = Bench::new(true);
        let words = Words::new(&b.device, true).expect("the software device takes a heap over our memory");
        for slot in 0..3 {
            for word in words.sizes_of(slot, 0).expect("made with them") {
                word.store(NO_SIZES, Relaxed);
            }
        }
        let ((_a, one), (_b, two)) = (b.list(), b.list());
        // SAFETY: open lists of ours, closed before they run. (Each of the first 64 dwords is 0 + 1 + .. + 7 then.)
        unsafe {
            one.Dispatch(1, 1, 1);
            one.Close().expect("closed");
            crate::indirect::copy_sizes(&two, (&words.buffer, Words::sizes_at(1, 0) as u64), (&b.buffer, 248), Some((&b.buffer, 16)));
            two.Close().expect("closed");
        }
        b.run(&one, 1);
        b.run(&two, 2);
        let read = |slot| words.sizes_of(slot, 0).expect("made with them").map(|w| w.load(Relaxed));
        assert_eq!(read(1), [28, 28, 0, 28], "three dwords from the 62nd on, and the counter's");
        assert_eq!([read(0), read(2)], [[NO_SIZES; 4]; 2]);
        assert_eq!(words.of(1).map(|w| w.load(Relaxed)), [0, 0]);
    }

    /// The copy queue's lists write the words too, where the device says so ([`copies`]).
    #[test]
    #[ignore = "a check on the card"]
    fn a_list_of_the_copy_queue_writes_the_words() {
        let b = Bench::new(false);
        let mut o = D3D12_FEATURE_DATA_D3D12_OPTIONS3::default();
        // SAFETY: a plain query; plain creations; an open list of ours, closed before it runs and
        // finished before anything it names goes.
        unsafe {
            b.device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS3, (&raw mut o).cast(), size_of_val(&o) as u32).expect("asked");
            println!("lists that can write words: {:#x}", o.WriteBufferImmediateSupportFlags.0);
            assert_ne!(o.WriteBufferImmediateSupportFlags.0 & D3D12_COMMAND_LIST_SUPPORT_FLAG_COPY.0, 0);
            let kind = D3D12_COMMAND_LIST_TYPE_COPY;
            let queue: ID3D12CommandQueue =
                b.device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: kind, ..Default::default() }).expect("a queue");
            let alloc: ID3D12CommandAllocator = b.device.CreateCommandAllocator(kind).expect("a pool");
            let list: ID3D12GraphicsCommandList = b.device.CreateCommandList(0, kind, &alloc, None).expect("a list");
            let words = Words::new(&b.device, false).expect("a heap over our memory");
            write(&words, 0, &list, 1);
            list.Close().expect("closed");
            queue.ExecuteCommandLists(&[Some(list.cast().expect("a list"))]);
            queue.Signal(&b.fence, 1).expect("signalled");
            b.fence.SetEventOnCompletion(1, windows::Win32::Foundation::HANDLE::default()).expect("run");
            assert_eq!(words.of(0).map(|w| w.load(Relaxed)), [1, 1]);
            b.device.GetDeviceRemovedReason().expect("the card stays");
        }
    }

    /// What the runtime's note of each address costs a creation: 4,000 placed buffers made, named and let go, with
    /// `LARP_FAULT_BENCH=1` with the note on and without it off (a setting of the process).
    #[test]
    #[ignore = "a measurement on the card"]
    fn what_fault_data_costs() {
        let on = std::env::var("LARP_FAULT_BENCH").is_ok_and(|v| v == "1");
        // SAFETY: plain creations; nothing made here is used by a list.
        unsafe {
            if on {
                let mut dred: Option<ID3D12DeviceRemovedExtendedDataSettings> = None;
                D3D12GetDebugInterface(&mut dred).expect("the settings");
                dred.expect("the settings").SetPageFaultEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
            }
            let b = Bench::new(false);
            let mut heap: Option<ID3D12Heap> = None;
            let whole = D3D12_HEAP_DESC {
                SizeInBytes: 1 << 26,
                Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
                ..Default::default()
            };
            b.device.CreateHeap(&whole, &mut heap).expect("a heap");
            let heap = heap.expect("a heap");
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: 65536,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let mut us = [Vec::new(), Vec::new(), Vec::new()];
            for k in 0..4000u64 {
                let mut made: Option<ID3D12Resource> = None;
                let from = std::time::Instant::now();
                b.device.CreatePlacedResource(&heap, k % 1024 * 65536, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut made).expect("a buffer");
                let made = made.expect("a buffer");
                us[0].push(from.elapsed().as_secs_f64() * 1e6);
                let from = std::time::Instant::now();
                made.SetName(&windows::core::HSTRING::from(format!("Geometry, placed, {k} bytes"))).expect("named");
                us[1].push(from.elapsed().as_secs_f64() * 1e6);
                let from = std::time::Instant::now();
                drop(made);
                us[2].push(from.elapsed().as_secs_f64() * 1e6);
            }
            let sums = us.map(|v| v.iter().sum::<f64>() / v.len() as f64);
            println!("note of addresses {on}: made in {:.2} us, named in {:.2}, let go in {:.2}", sums[0], sums[1], sums[2]);
        }
    }

    /// What the guard before the windows' glow costs (`LARP_SKIN_LIST_BOUND`): 23 small works a list, each with
    /// the copy of its record, the bound and the waits before it, and with none; the card's time, the middle of 200.
    #[test]
    #[ignore = "a measurement on the card"]
    fn what_the_guard_of_the_skins_list_costs() {
        let b = Bench::on(crate::softdevice::card());
        let words = Words::new(&b.device, true).expect("a heap over our memory");
        let guard = crate::indirect::guard_on(&b.device);
        let buffer = |kind, flags, state| {
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: 1 << 16,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: flags,
                ..Default::default()
            };
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: plain creation of a buffer.
            unsafe { b.device.CreateCommittedResource(&D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() }, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made) }.expect("a buffer");
            made.expect("a buffer")
        };
        let dst = buffer(D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON);
        let src = buffer(D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON);
        let back = buffer(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
        let mut times: [Vec<f64>; 2] = Default::default();
        // SAFETY: plain creations, open lists of ours, and reads of mapped memory after they have run.
        unsafe {
            let mut heap: Option<ID3D12QueryHeap> = None;
            b.device
                .CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2, NodeMask: 0 }, &mut heap)
                .expect("timestamps");
            let heap = heap.expect("timestamps");
            let mut at = std::ptr::null_mut();
            back.Map(0, None, Some(&mut at)).expect("mapped");
            let clock = b.queue.GetTimestampFrequency().expect("a clock") as f64;
            for turn in 0..400u64 {
                let (_alloc, list) = b.list();
                list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0);
                for k in 0..23 {
                    if turn % 2 == 1 {
                        guard(&list, &src, (&dst, 16 * k), &words.buffer);
                    } else {
                        crate::barriers::wait_on(&list.cast().expect("a list"), crate::barriers::Wait::ClampAfter);
                    }
                }
                list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 1);
                list.ResolveQueryData(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &back, 0);
                list.Close().expect("closed");
                b.run(&list, turn + 1);
                let [first, last] = at.cast::<[u64; 2]>().read_volatile();
                times[(turn % 2) as usize].push((last - first) as f64 / clock * 1e6);
            }
            b.device.GetDeviceRemovedReason().expect("the device stays");
        }
        for (name, t) in ["one wait each", "the guard"].iter().zip(times.iter_mut()) {
            t.sort_by(f64::total_cmp);
            println!("{name}: 23 works in {:.1} us (95 of 100 under {:.1})", t[t.len() / 2], t[t.len() * 95 / 100]);
        }
    }

    /// What marks cost: `LARP_MARKS_BENCH` (300) small dispatches a list with a mark at each and with none, the recording
    /// time and the card's, the middle of 200 lists each, in turn.
    #[test]
    #[ignore = "a measurement on the card"]
    fn what_marks_cost() {
        let n: u32 = std::env::var("LARP_MARKS_BENCH").ok().and_then(|v| v.parse().ok()).unwrap_or(300);
        // `LARP_MARKS_BARRIERS=1`: each dispatch waited for by the next, as most of the title's are.
        let barriers = std::env::var("LARP_MARKS_BARRIERS").is_ok_and(|v| v.trim() == "1");
        let b = Bench::new(false);
        let words = Words::new(&b.device, false).expect("a heap over our memory");
        let mut times: [[Vec<f64>; 2]; 2] = Default::default();
        // SAFETY: plain creations and reads of mapped memory after the lists have run.
        unsafe {
            let mut heap: Option<ID3D12QueryHeap> = None;
            b.device
                .CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2, NodeMask: 0 }, &mut heap)
                .expect("timestamps");
            let heap = heap.expect("timestamps");
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: 16,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let mut back: Option<ID3D12Resource> = None;
            b.device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut back,
                )
                .expect("a buffer");
            let back = back.expect("a buffer");
            let mut at = std::ptr::null_mut();
            back.Map(0, None, Some(&mut at)).expect("mapped");
            let clock = b.queue.GetTimestampFrequency().expect("a clock") as f64;
            for turn in 0..400u64 {
                let marks = turn % 2 == 1;
                let (_alloc, list) = b.list();
                list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0);
                let from = std::time::Instant::now();
                for k in 0..n {
                    if marks {
                        write(&words, 0, &list, k + 1);
                    }
                    list.Dispatch(64, 1, 1);
                    if barriers {
                        list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() }]);
                    }
                }
                let recorded = from.elapsed().as_secs_f64() * 1e6;
                list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 1);
                list.ResolveQueryData(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &back, 0);
                list.Close().expect("closed");
                b.run(&list, turn + 1);
                let [first, last] = at.cast::<[u64; 2]>().read_volatile();
                times[usize::from(marks)][0].push(recorded);
                times[usize::from(marks)][1].push((last - first) as f64 / clock * 1e6);
            }
        }
        let middle = |v: &mut Vec<f64>| {
            v.sort_by(f64::total_cmp);
            v[v.len() / 2]
        };
        for (name, [cpu, card]) in ["without", "with"].iter().zip(times.iter_mut()) {
            println!("{name} marks: {n} dispatches recorded in {:.1} us, run in {:.1} us", middle(cpu), middle(card));
        }
    }
}
