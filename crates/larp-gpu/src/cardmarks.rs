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

/// `LARP_CARD_MARKS`, on unless `0`.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::perf_flags::speed_on("LARP_CARD_MARKS"))
}

/// Lists that can have words at a time; one more has none and is not told of.
const SLOTS: usize = 8192;
/// The words of a list, 32 bits each: begun, done.
const SLOT_BYTES: usize = 8;
/// Marks of a list with a name of their own; those past them share the last one's.
const NAMED: usize = 1024;
/// One mark in this many is written on the card, a list's first and then each so many; the names of
/// all are kept. A report so names up to as many works for the place the card stood at, for a
/// quarter of the cost.
const STEP: u32 = 4;
/// Programs with a mark on the card of their own, whatever [`STEP`] says: the lamps' shadow masks and what
/// follows them in one list, where a card stopped and four works were all that could be said.
const APART: [&str; 4] = ["0a5ecfee6b79e13b", "5cf00dc39042edaf", "495c6013589afd60", "0ea6fac38d096770"];

/// Whether mark `number` of a list whose marks have these `names` is written on the card.
fn written(number: u32, names: &[Cow<'static, str>]) -> bool {
    // (A name ends with the program's hash, unless a file of names gives it another.)
    let apart = |n: u32| names.get(n as usize - 1).is_some_and(|name| APART.iter().any(|hash| name.ends_with(hash)));
    number % STEP == 1 || apart(number) || number > 1 && apart(number - 1)
}

/// The words' memory, for the run.
struct Words {
    at: *const AtomicU32,
    gpu: u64,
    /// Holds the memory for the card.
    _buffer: ID3D12Resource,
}

// SAFETY: the memory is never freed and is read and written as atomics; the resource is only held.
unsafe impl Send for Words {}
// SAFETY: as above.
unsafe impl Sync for Words {}

impl Words {
    fn new(device: &ID3D12Device) -> windows::core::Result<Words> {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        let bytes = SLOTS * SLOT_BYTES;
        const { assert!(SLOTS * SLOT_BYTES == 1 << 16) };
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
        Ok(Words { at: at.cast(), gpu, _buffer: buffer })
    }

    /// Slot `slot`'s words: begun, done.
    fn of(&self, slot: u32) -> [&AtomicU32; 2] {
        // SAFETY: inside the allocation, which stays.
        [0, 1].map(|i| unsafe { &*self.at.add(slot as usize * 2 + i) })
    }
}

fn words() -> Option<&'static Words> {
    static WORDS: OnceLock<Option<Words>> = OnceLock::new();
    WORDS
        .get_or_init(|| {
            let host = crate::host::host()?;
            Words::new(&host.device)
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
    /// The number its last mark has, the close's; 0 while it is open.
    closed: AtomicU32,
    /// The submission it went in (0: none since its reset), its place in it and the host queue.
    sent: Mutex<(u64, u32, usize)>,
    /// One of the layer's own lists ([`layer`]), which nothing says is finished.
    layer: bool,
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
    let row = std::sync::Arc::new(Row { slot, names: Mutex::default(), closed: AtomicU32::new(0), sent: Mutex::default(), layer });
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
            (number, written(number, &names))
        };
        if written {
            write(words, row.slot, list, number);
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
        }
    }

    /// The list goes in submission `number` as its `place`th on host queue `queue`.
    pub(crate) fn sent(&self, number: u64, place: usize, queue: usize) {
        if let (Some(words), Some(row)) = (words(), self.row()) {
            // (One sent again with no reset has run: its words would say it is done already.)
            for word in words.of(row.slot) {
                word.store(0, Relaxed);
            }
            *lock(&row.sent) = (number, place as u32, queue);
        }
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
        row.closed.store(0, Relaxed);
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
        layer(list, true, "layer: copies from upload memory, on the copy queue");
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
}

/// Of a list's works those that may be begun and not finished.
fn open<'a>(begun: u32, done: u32, closed: u32, names: &'a [Cow<'static, str>]) -> &'a [Cow<'static, str>] {
    let from = done.max(1);
    let to = (begun.max(done).max(1) + 1..closed).find(|&n| written(n, names)).unwrap_or(closed) - 1;
    names.get(from as usize - 1..(to as usize).min(names.len())).unwrap_or_default()
}

/// The most works of a list a line names.
const SAID: usize = 12;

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
            let names = open(begun, done, closed, &names).iter().map(|n| n.to_string()).collect();
            Some(Stand { queue, submission, place, begun, done, closed, names })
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
            lines.push(format!(
                "card marks: {name} queue, submission {}, {place}: done up to mark {} of {}, begun up to {}; not finished: {names}",
                s.submission, s.done, s.closed, s.begun
            ));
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
        Stand { queue: crate::queues::GRAPHICS, submission, place, begun, done, closed: 9, names: names.iter().map(|n| n.to_string()).collect() }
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

    #[test]
    fn the_shadow_masks_are_told_apart() {
        let list = |names: &[&str]| names.iter().map(|n| Cow::Owned(n.to_string())).collect::<Vec<Cow<'static, str>>>();
        let said = |begun, done, closed, names: &[Cow<'static, str>]| open(begun, done, closed, names).iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let masks = list(&["compute 0a5ecfee6b79e13b", "compute 5cf00dc39042edaf", "compute 495c6013589afd60", "compute 0ea6fac38d096770", "compute a"]);
        assert_eq!((1..=5).filter(|&n| written(n, &masks)).collect::<Vec<_>>(), [1, 2, 3, 4, 5]);
        assert_eq!(said(1, 1, 6, &masks), ["compute 0a5ecfee6b79e13b"]);
        assert_eq!(said(3, 2, 6, &masks), ["compute 5cf00dc39042edaf", "compute 495c6013589afd60"]);
        // Others share a mark by fours, and the work behind one of these has its own, so that its end is seen.
        let mixed = list(&["compute a", "compute b", "compute 0a5ecfee6b79e13b", "compute c", "compute d", "compute e", "compute f"]);
        assert_eq!((1..=7).filter(|&n| written(n, &mixed)).collect::<Vec<_>>(), [1, 3, 4, 5]);
        assert_eq!(said(1, 1, 8, &mixed), ["compute a", "compute b"]);
        assert_eq!(said(3, 3, 8, &mixed), ["compute 0a5ecfee6b79e13b"]);
        assert_eq!(said(5, 5, 8, &mixed), ["compute d", "compute e", "compute f"]);
        assert_eq!(said(0, 0, 8, &mixed), ["compute a", "compute b"]);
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
            use windows::core::s;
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
                let device = device.expect("a device");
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
        let b = Bench::new(true);
        let words = Words::new(&b.device).expect("the software device takes a heap over our memory");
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
            let words = Words::new(&b.device).expect("a heap over our memory");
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

    /// What marks cost: `LARP_MARKS_BENCH` (300) small dispatches a list with a mark at each and with none, the recording
    /// time and the card's, the middle of 200 lists each, in turn.
    #[test]
    #[ignore = "a measurement on the card"]
    fn what_marks_cost() {
        let n: u32 = std::env::var("LARP_MARKS_BENCH").ok().and_then(|v| v.parse().ok()).unwrap_or(300);
        // `LARP_MARKS_BARRIERS=1`: each dispatch waited for by the next, as most of the title's are.
        let barriers = std::env::var("LARP_MARKS_BARRIERS").is_ok_and(|v| v.trim() == "1");
        let b = Bench::new(false);
        let words = Words::new(&b.device).expect("a heap over our memory");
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
