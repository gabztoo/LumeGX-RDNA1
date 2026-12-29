//! Where the card's small allocations lie, for a lost card whose page fault is at an address that many small
//! objects had in turn. `LARP_SMALL_WATCH=1` (off by default, nothing is touched then): every committed
//! resource of at most [`SMALL`] bytes is noted as it is made and as it is destroyed, ours and those of the
//! libraries that use our device (upscalers, frame generation), with the code that asked for it. After a loss
//! the log tells what lay at the address, who freed it and when, and which buffers lie beside it: a read past
//! the end of one of those and a read of something freed look the same in the device-removed data alone.
//!
//! `LARP_SMALL_KEEP=all` (`1` and `auto` are `crate::smallkeep`'s, for play), or `ours`, `libraries`, `buffers`, `textures`: those are never destroyed (a leak,
//! for a test run only), so none of their addresses is ever unmapped. It turns the watch on.
//!
//! The watch itself can hide such a loss. `LARP_SMALL_WATCH` takes its parts one by one for that, separated by
//! commas: `hook` (the calls go through here, no more), `pause=N` (N microseconds of nothing behind each small
//! creation), `stack` (the asking code looked up, not kept), `data` (the number as private data), `end` (an
//! object told of the resource's end, which takes no lock), `lock` (that object, taking the notes' lock).
//!
//! `LARP_SMALL_PAGES=0x30003c000-0x30003f000`, with the watch: each buffer made or ended in these addresses is a
//! line in the log at once, so a run that keeps the card names them too. (A texture tells no address.)

use std::collections::{BTreeMap, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Acquire, Ordering::Relaxed, Ordering::Release};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::{GUID, HRESULT, IUnknown, Interface};
use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};

/// The largest noted, in bytes (a texture's by 16 bytes a pixel at most).
const SMALL: u64 = 65536;
/// The most freed ones told of; the oldest go first.
const FREED: usize = 1 << 15;
/// The resource's number here, and the object that sees it go.
const NUMBER: GUID = GUID::from_u128(0x9b1d_4c02_71aa_4e0b_8d55_3f0a_c6e2_1d77);
const WITNESS: GUID = GUID::from_u128(0x9b1d_4c03_71aa_4e0b_8d55_3f0a_c6e2_1d77);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Keep {
    ours: bool,
    libraries: bool,
    buffers: bool,
    textures: bool,
}

impl Keep {
    fn of(text: &str) -> Keep {
        let all = Keep { ours: true, libraries: true, buffers: true, textures: true };
        match text.trim().to_ascii_lowercase().as_str() {
            "all" => all,
            "ours" => Keep { libraries: false, ..all },
            "libraries" => Keep { ours: false, ..all },
            "buffers" => Keep { textures: false, ..all },
            "textures" => Keep { buffers: false, ..all },
            _ => Keep::default(),
        }
    }

    fn takes(self, ours: bool, buffer: bool) -> bool {
        (if ours { self.ours } else { self.libraries }) && if buffer { self.buffers } else { self.textures }
    }
}

fn keep() -> Keep {
    static KEEP: OnceLock<Keep> = OnceLock::new();
    *KEEP.get_or_init(|| std::env::var("LARP_SMALL_KEEP").map(|v| Keep::of(&v)).unwrap_or_default())
}

/// What the watch does at a small creation: all, or parts of it to find the one that hides a loss.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Parts {
    hook: bool,
    pause: u32,
    stack: bool,
    data: bool,
    end: bool,
    lock: bool,
    /// The notes themselves, with every part but the pause.
    note: bool,
}

impl Parts {
    fn of(text: &str) -> Parts {
        let mut p = Parts::default();
        for word in text.split(',').map(str::trim) {
            match word {
                "1" => p = Parts { hook: true, stack: true, data: true, end: true, lock: true, note: true, ..p },
                "hook" => p.hook = true,
                "stack" => (p.hook, p.stack) = (true, true),
                "data" => (p.hook, p.data) = (true, true),
                "end" => (p.hook, p.end) = (true, true),
                "lock" => (p.hook, p.end, p.lock) = (true, true, true),
                _ => {
                    if let Some(n) = word.strip_prefix("pause=").and_then(|n| n.parse().ok()) {
                        (p.hook, p.pause) = (true, n);
                    }
                }
            }
        }
        p
    }
}

fn parts() -> Parts {
    static PARTS: OnceLock<Parts> = OnceLock::new();
    *PARTS.get_or_init(|| {
        if cfg!(test) {
            return Parts::of("1");
        }
        let asked = Parts::of(&std::env::var("LARP_SMALL_WATCH").unwrap_or_default());
        if keep() == Keep::default() { asked } else { Parts { pause: asked.pause, ..Parts::of("1") } }
    })
}

/// The addresses of `LARP_SMALL_PAGES`, first and behind the last.
fn pages_of(text: &str) -> Option<(u64, u64)> {
    let number = |t: &str| u64::from_str_radix(t.trim().trim_start_matches("0x"), 16).ok();
    let (from, to) = text.split_once('-')?;
    Some((number(from)?, number(to)?)).filter(|(from, to)| from < to)
}

/// Says that `row` was made or ended if it lies in the pages asked for.
fn tell(what: &str, row: &Row) {
    static PAGES: OnceLock<Option<(u64, u64)>> = OnceLock::new();
    let pages = *PAGES.get_or_init(|| pages_of(&std::env::var("LARP_SMALL_PAGES").ok()?));
    if pages.is_some_and(|(from, to)| row.at < to && from < row.at + row.bytes) {
        tracing::info!("small card memory: {what} {:#x}+{:#x}: {}, asked by {}, frame {}", row.at, row.bytes, row.what, row.by, crate::frame::current());
    }
}

/// Whether the creations go through here.
pub(crate) fn on() -> bool {
    parts().hook
}

#[derive(Clone, Debug)]
struct Row {
    /// A buffer's address on the card; 0 for a texture, which D3D12 does not tell.
    at: u64,
    bytes: u64,
    what: String,
    /// The code that asked for it.
    by: String,
    made: When,
}

#[derive(Clone, Copy, Debug)]
struct When {
    at: Instant,
    frame: u64,
    started: u64,
    finished: u64,
}

impl When {
    fn now() -> When {
        When { at: Instant::now(), frame: crate::frame::current(), started: crate::host::started(), finished: crate::host::finished() }
    }

    fn said(&self, now: Instant) -> String {
        format!(
            "{:.3} s before, frame {}, submissions started {} finished {}",
            now.saturating_duration_since(self.at).as_secs_f64(),
            self.frame,
            self.started,
            self.finished
        )
    }
}

struct Book {
    live: BTreeMap<u64, Row>,
    freed: VecDeque<(u64, Row, When)>,
    kept: (u64, u64),
}

static BOOK: Mutex<Book> = Mutex::new(Book { live: BTreeMap::new(), freed: VecDeque::new(), kept: (0, 0) });

fn book() -> std::sync::MutexGuard<'static, Book> {
    BOOK.lock().unwrap_or_else(|e| e.into_inner())
}

impl Book {
    fn gone(&mut self, number: u64, when: When) {
        if let Some(row) = self.live.remove(&number) {
            if self.freed.len() >= FREED {
                self.freed.pop_front();
            }
            self.freed.push_back((number, row, when));
        }
    }

    /// What lies round `va` and what lay there, a line each.
    fn said(&self, va: u64, now: Instant) -> Vec<String> {
        let page = |r: &Row| r.at != 0 && r.at & !0xfff <= va && va < (r.at + r.bytes.max(1)).next_multiple_of(4096);
        let tell = |r: &Row| {
            let place = if r.at == 0 {
                "no address told".to_owned()
            } else {
                let sign = if r.at < va { '-' } else { '+' };
                format!("{:#x}+{:#x} ({sign}{:#x} from the fault)", r.at, r.bytes, r.at.abs_diff(va))
            };
            format!("{} at {place}, asked by {}, made {}", r.what, r.by, r.made.said(now))
        };
        let mut lines = vec![format!(
            "{} alive, {} freed noted, {} kept for good ({} KB)",
            self.live.len(),
            self.freed.len(),
            self.kept.0,
            self.kept.1 >> 10
        )];
        // The nearest alive below and above: a read past the end of one below lands here.
        let mut live: Vec<(&u64, &Row)> = self.live.iter().filter(|(_, r)| r.at != 0).collect();
        live.sort_by_key(|(_, r)| r.at);
        let at = live.partition_point(|(_, r)| r.at <= va);
        for (n, r) in &live[at.saturating_sub(24)..(at + 8).min(live.len())] {
            lines.push(format!("alive ~{n}: {}", tell(r)));
        }
        for (n, r, gone) in self.freed.iter().rev().filter(|(_, r, _)| page(r)).take(12) {
            lines.push(format!("lay at the fault ~{n}: {}; freed {}", tell(r), gone.said(now)));
        }
        let lately = |g: &When| now.saturating_duration_since(g.at).as_secs_f64() < 3.0;
        for (n, r, gone) in self.freed.iter().rev().filter(|(_, _, g)| lately(g)).take(150) {
            lines.push(format!("freed lately ~{n}: {}; freed {}", tell(r), gone.said(now)));
        }
        lines
    }
}

/// The report of a lost card with a page fault at `va`, into the log.
pub(crate) fn report(va: u64) {
    if !on() {
        return;
    }
    // (A report must not wait for a thread that stopped with the lock.)
    let Ok(book) = BOOK.try_lock() else { return };
    let lines = book.said(va, Instant::now());
    drop(book);
    for line in lines {
        tracing::error!("small card memory at the fault {va:#x}: {line}");
    }
}

/// `object` is named `text` ([`crate::host::name`]).
pub(crate) fn named(object: &ID3D12Object, text: &str) {
    if parts().note
        && let Some(number) = number_of(object)
        && let Some(row) = book().live.get_mut(&number)
    {
        row.what = text.to_owned();
    }
}

fn number_of(object: &ID3D12Object) -> Option<u64> {
    let (mut number, mut size) = (0u64, 8u32);
    // SAFETY: a live object; at most `size` bytes are written.
    unsafe { object.GetPrivateData(&NUMBER, &mut size, Some((&raw mut number).cast())) }.ok()?;
    (size == 8).then_some(number)
}

/// An object a resource holds as private data: its last release is the resource's end.
#[repr(C)]
struct Witness {
    table: &'static WitnessTable,
    count: AtomicU32,
    number: u64,
}

#[repr(C)]
struct WitnessTable {
    query: unsafe extern "system" fn(*mut Witness, *const GUID, *mut *mut c_void) -> HRESULT,
    add: unsafe extern "system" fn(*mut Witness) -> u32,
    release: unsafe extern "system" fn(*mut Witness) -> u32,
}

static WITNESS_TABLE: WitnessTable = WitnessTable { query: witness_query, add: witness_add, release: witness_release };

unsafe extern "system" fn witness_query(this: *mut Witness, id: *const GUID, out: *mut *mut c_void) -> HRESULT {
    // SAFETY: COM's contract: a live object, an id and a place for the pointer.
    unsafe {
        if *id != IUnknown::IID {
            *out = std::ptr::null_mut();
            return HRESULT(0x8000_4002_u32 as i32);
        }
        witness_add(this);
        *out = this.cast();
    }
    HRESULT(0)
}

unsafe extern "system" fn witness_add(this: *mut Witness) -> u32 {
    // SAFETY: a live object.
    unsafe { (*this).count.fetch_add(1, Relaxed) + 1 }
}

unsafe extern "system" fn witness_release(this: *mut Witness) -> u32 {
    // SAFETY: a live object, made by `Box::into_raw`; the last share frees it.
    unsafe {
        let left = (*this).count.fetch_sub(1, std::sync::atomic::Ordering::AcqRel) - 1;
        if left == 0 {
            let number = Box::from_raw(this).number;
            if parts().lock {
                let gone = {
                    let mut book = book();
                    book.gone(number, When::now());
                    book.freed.back().filter(|(n, ..)| *n == number).map(|(_, row, _)| row.clone())
                };
                if let Some(row) = gone {
                    tell("ended", &row);
                }
            }
        }
        left
    }
}

/// The code outside D3D12 that asked, nearest first, and whether that is this program. Called by [`noted`]
/// in a hook, neither inlined: their frames are the first two.
#[inline(never)]
fn asker() -> (String, bool) {
    use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW, GetModuleHandleExW,
    };
    let module_of = |at: *const c_void| {
        let mut module = std::ptr::null_mut();
        let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        // SAFETY: an address, and a place for the module it is in.
        unsafe { GetModuleHandleExW(flags, at.cast(), &mut module) };
        module
    };
    let mut frames = [std::ptr::null_mut::<c_void>(); 16];
    // SAFETY: the frames' places, and no hash asked for.
    let n = unsafe { RtlCaptureStackBackTrace(1, frames.len() as u32, frames.as_mut_ptr(), std::ptr::null_mut()) };
    let own = module_of(asker as *const c_void);
    let (mut said, mut ours) = (Vec::new(), None);
    for &frame in frames[..usize::from(n)].iter().skip(2) {
        let module = module_of(frame);
        let mut name = [0u16; 260];
        // SAFETY: a loaded module and a place for its name.
        let len = if module.is_null() { 0 } else { unsafe { GetModuleFileNameW(module, name.as_mut_ptr(), 260) } };
        let path = String::from_utf16_lossy(&name[..len as usize]);
        let file = path.rsplit('\\').next().unwrap_or("");
        if file.to_ascii_lowercase().starts_with("d3d12") {
            continue;
        }
        ours.get_or_insert(module == own);
        said.push(if len == 0 { format!("{frame:p}") } else { format!("{file}+{:#x}", frame as usize - module as usize) });
        if said.len() == 4 {
            break;
        }
    }
    (said.join(" < "), ours.unwrap_or(false))
}

/// Notes the resource at `out` that a creation of ours or a library's gave back, if it is a small one.
#[inline(never)]
fn noted(result: HRESULT, out: *mut *mut c_void) {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    if result.is_err() || out.is_null() {
        return;
    }
    // SAFETY: the creation gave a live object back, which the caller holds.
    let made = unsafe { *out };
    let Some(Ok(resource)) = (unsafe { IUnknown::from_raw_borrowed(&made) }).map(|o| o.cast::<ID3D12Resource>()) else { return };
    crate::bufferbook::made(&resource, || "one of a library's, or unnamed".to_owned());
    if let Some(size) = crate::smallkeep::takes(&resource) {
        // (Asked from here: the frames above this one are counted.)
        let (by, ours) = asker();
        crate::smallkeep::keep(resource.clone(), size, &by, ours);
    }
    if !parts().hook {
        return;
    }
    // SAFETY: plain queries of a live object.
    let desc = unsafe { resource.GetDesc() };
    let buffer = desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER;
    let bytes = if buffer { desc.Width } else { desc.Width * u64::from(desc.Height) * u64::from(desc.DepthOrArraySize) * 16 };
    if bytes > SMALL || number_of(&resource).is_some() {
        return;
    }
    let parts = parts();
    if parts.pause != 0 {
        let start = Instant::now();
        while start.elapsed().as_micros() < u128::from(parts.pause) {
            std::hint::spin_loop();
        }
    }
    if !parts.note {
        if parts.stack {
            std::hint::black_box(asker());
        }
        if parts.data || parts.end {
            marked(&resource, NEXT.fetch_add(1, Relaxed), parts);
        }
        return;
    }
    let what = if buffer {
        "unnamed buffer".to_owned()
    } else {
        format!("unnamed texture {}x{} f{} flags {:#x}", desc.Width, desc.Height, desc.Format.0, desc.Flags.0)
    };
    // SAFETY: as above.
    let at = if buffer { unsafe { resource.GetGPUVirtualAddress() } } else { 0 };
    let (by, ours) = asker();
    let number = NEXT.fetch_add(1, Relaxed);
    {
        let mut book = book();
        let row = Row { at, bytes, what, by, made: When::now() };
        tell("made", &row);
        book.live.insert(number, row);
        if keep().takes(ours, buffer) {
            book.kept = (book.kept.0 + 1, book.kept.1 + bytes.next_multiple_of(4096));
        }
    }
    marked(&resource, number, parts);
    if keep().takes(ours, buffer) {
        std::mem::forget(resource);
    }
}

/// `resource` gets `number` and the object that sees it go, as `parts` says.
fn marked(resource: &ID3D12Resource, number: u64, parts: Parts) {
    // SAFETY: the 8 bytes are copied; the resource takes its own share of the witness, ours goes. (Without
    // the book's lock: the last release takes it.)
    unsafe {
        if parts.data {
            let _ = resource.SetPrivateData(&NUMBER, 8, Some((&raw const number).cast()));
        }
        if parts.end {
            let witness = Box::into_raw(Box::new(Witness { table: &WITNESS_TABLE, count: AtomicU32::new(1), number }));
            let _ = resource.SetPrivateDataInterface(&WITNESS, IUnknown::from_raw_borrowed(&witness.cast()));
            witness_release(witness);
        }
    }
}

/// The runtime's own functions, by what [`install`] hooked.
static ORIGINALS: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

type Create = unsafe extern "system" fn(
    *mut c_void,
    *const D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_FLAGS,
    *const D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_STATES,
    *const D3D12_CLEAR_VALUE,
    *const GUID,
    *mut *mut c_void,
) -> HRESULT;
type Create1 = unsafe extern "system" fn(
    *mut c_void,
    *const D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_FLAGS,
    *const D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_STATES,
    *const D3D12_CLEAR_VALUE,
    *mut c_void,
    *const GUID,
    *mut *mut c_void,
) -> HRESULT;
type Create2 = unsafe extern "system" fn(
    *mut c_void,
    *const D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_FLAGS,
    *const D3D12_RESOURCE_DESC1,
    D3D12_RESOURCE_STATES,
    *const D3D12_CLEAR_VALUE,
    *mut c_void,
    *const GUID,
    *mut *mut c_void,
) -> HRESULT;
type Create3 = unsafe extern "system" fn(
    *mut c_void,
    *const D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_FLAGS,
    *const D3D12_RESOURCE_DESC1,
    D3D12_BARRIER_LAYOUT,
    *const D3D12_CLEAR_VALUE,
    *mut c_void,
    u32,
    *const DXGI_FORMAT,
    *const GUID,
    *mut *mut c_void,
) -> HRESULT;

unsafe extern "system" fn create(
    this: *mut c_void,
    heap: *const D3D12_HEAP_PROPERTIES,
    flags: D3D12_HEAP_FLAGS,
    desc: *const D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
    clear: *const D3D12_CLEAR_VALUE,
    id: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: the runtime's function, stored before the entry was replaced, with the caller's arguments.
    let result = unsafe { std::mem::transmute::<usize, Create>(ORIGINALS[0].load(Acquire))(this, heap, flags, desc, state, clear, id, out) };
    noted(result, out);
    result
}

unsafe extern "system" fn create1(
    this: *mut c_void,
    heap: *const D3D12_HEAP_PROPERTIES,
    flags: D3D12_HEAP_FLAGS,
    desc: *const D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
    clear: *const D3D12_CLEAR_VALUE,
    session: *mut c_void,
    id: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: as in `create`.
    let result =
        unsafe { std::mem::transmute::<usize, Create1>(ORIGINALS[1].load(Acquire))(this, heap, flags, desc, state, clear, session, id, out) };
    noted(result, out);
    result
}

unsafe extern "system" fn create2(
    this: *mut c_void,
    heap: *const D3D12_HEAP_PROPERTIES,
    flags: D3D12_HEAP_FLAGS,
    desc: *const D3D12_RESOURCE_DESC1,
    state: D3D12_RESOURCE_STATES,
    clear: *const D3D12_CLEAR_VALUE,
    session: *mut c_void,
    id: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: as in `create`.
    let result =
        unsafe { std::mem::transmute::<usize, Create2>(ORIGINALS[2].load(Acquire))(this, heap, flags, desc, state, clear, session, id, out) };
    noted(result, out);
    result
}

unsafe extern "system" fn create3(
    this: *mut c_void,
    heap: *const D3D12_HEAP_PROPERTIES,
    flags: D3D12_HEAP_FLAGS,
    desc: *const D3D12_RESOURCE_DESC1,
    layout: D3D12_BARRIER_LAYOUT,
    clear: *const D3D12_CLEAR_VALUE,
    session: *mut c_void,
    count: u32,
    castable: *const DXGI_FORMAT,
    id: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: as in `create`.
    let result = unsafe {
        std::mem::transmute::<usize, Create3>(ORIGINALS[3].load(Acquire))(
            this, heap, flags, desc, layout, clear, session, count, castable, id, out,
        )
    };
    noted(result, out);
    result
}

/// With a switch set, hooks the committed creations in `device`'s method table (as
/// [`crate::fgcar`] hooks another entry): called while the device is new and no other thread has it.
pub(crate) fn prepare(device: &ID3D12Device) {
    let keeps = crate::smallkeep::prepare(device);
    if !on() && !keeps {
        return;
    }
    let hooked = install(device);
    if keeps {
        crate::smallkeep::said(hooked);
    }
    if !on() {
        return;
    }
    tracing::warn!(
        "small card memory is watched (LARP_SMALL_WATCH): {hooked} of 4 kinds of creation; kept for good (LARP_SMALL_KEEP): {:?}",
        keep()
    );
}

fn install(device: &ID3D12Device) -> usize {
    use std::mem::offset_of;
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: an interface pointer points at its method table's address.
    let table = |object: *mut c_void| unsafe { *(object as *const usize) };
    let mut entries = vec![(0, table(device.as_raw()) + offset_of!(ID3D12Device_Vtbl, CreateCommittedResource), create as Create as usize)];
    if let Ok(d) = device.cast::<ID3D12Device4>() {
        entries.push((1, table(d.as_raw()) + offset_of!(ID3D12Device4_Vtbl, CreateCommittedResource1), create1 as Create1 as usize));
    }
    if let Ok(d) = device.cast::<ID3D12Device8>() {
        entries.push((2, table(d.as_raw()) + offset_of!(ID3D12Device8_Vtbl, CreateCommittedResource2), create2 as Create2 as usize));
    }
    if let Ok(d) = device.cast::<ID3D12Device10>() {
        entries.push((3, table(d.as_raw()) + offset_of!(ID3D12Device10_Vtbl, CreateCommittedResource3), create3 as Create3 as usize));
    }
    let mut done = 0;
    for (i, entry, hook) in entries {
        // SAFETY: an entry of the device's method table, one aligned word, made writable and replaced by a
        // function of its type; the old one is stored first.
        unsafe {
            let word = AtomicUsize::from_ptr(entry as *mut usize);
            if ORIGINALS[i].load(Acquire) != 0 {
                continue;
            }
            let mut old = 0;
            if VirtualProtect(entry as *const c_void, 8, PAGE_READWRITE, &mut old) == 0 {
                continue;
            }
            ORIGINALS[i].store(word.load(Acquire), Release);
            word.store(hook, Release);
            VirtualProtect(entry as *const c_void, 8, old, &mut old);
            done += 1;
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(at: u64, bytes: u64, what: &str) -> Row {
        Row { at, bytes, what: what.to_owned(), by: "x.dll+0x10".to_owned(), made: When::now() }
    }

    #[test]
    fn the_report_names_what_lay_there_and_what_lies_beside_it() {
        let mut b = Book { live: BTreeMap::new(), freed: VecDeque::new(), kept: (0, 0) };
        b.live.insert(1, row(0x3000_3b000, 0x100, "below"));
        b.live.insert(2, row(0x3000_3d000, 1024, "clock"));
        b.live.insert(3, row(0x3000_3e000, 64, "above"));
        b.live.insert(4, row(0, 4096, "texture"));
        b.gone(2, When::now());
        b.gone(4, When::now());
        let said = b.said(0x3000_3d800, Instant::now()).join("\n");
        assert!(said.starts_with("2 alive, 2 freed"), "{said}");
        assert!(said.contains("alive ~1: below at 0x30003b000+0x100 (-0x2800 from the fault)"), "{said}");
        assert!(said.contains("alive ~3: above"), "{said}");
        assert!(said.contains("lay at the fault ~2: clock"), "{said}");
        assert!(said.contains("freed lately ~4: texture at no address told"), "{said}");
        // Another page: nothing lay there.
        assert!(!b.said(0x3000_3f000, Instant::now()).join("\n").contains("lay at the fault"));
    }

    #[test]
    fn what_is_kept() {
        assert!(Keep::of("all").takes(true, true) && Keep::of("all").takes(false, false));
        assert!(Keep::of("libraries").takes(false, true) && !Keep::of("libraries").takes(true, true));
        assert!(Keep::of("textures").takes(true, false) && !Keep::of("textures").takes(true, true));
        assert_eq!(Keep::of("0"), Keep::default());
    }

    /// On WARP: a buffer is noted with its address as it is made and seen to go.
    #[test]
    fn a_small_buffer_is_seen_to_come_and_go() {
        let _one = crate::softdevice::one();
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Dxgi::{Common::DXGI_SAMPLE_DESC, CreateDXGIFactory2, IDXGIAdapter, IDXGIFactory4};
        // SAFETY: plain creations on the software adapter.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(Default::default()).expect("a factory");
            let adapter: IDXGIAdapter = factory.EnumWarpAdapter().expect("WARP");
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device");
            let device = device.expect("a device");
            install(&device);
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: 1040,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
            let mut made: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut made)
                .expect("a buffer");
            let made = made.expect("a buffer");
            let number = number_of(&made).expect("noted");
            let row = book().live.get(&number).cloned().expect("alive");
            assert_eq!((row.at, row.bytes), (made.GetGPUVirtualAddress(), 1040));
            assert!(row.by.contains(".exe+"), "{}", row.by);
            drop(made);
            let book = book();
            assert!(!book.live.contains_key(&number));
            assert!(book.freed.iter().any(|(n, ..)| *n == number));
        }
    }

    #[test]
    fn the_watch_is_taken_apart() {
        let all = Parts::of("1");
        assert!(all.note && all.stack && all.data && all.end && all.lock && all.pause == 0);
        assert_eq!(Parts::of("hook"), Parts { hook: true, ..Parts::default() });
        assert_eq!(Parts::of("end"), Parts { hook: true, end: true, ..Parts::default() });
        assert_eq!(Parts::of("stack, pause=50"), Parts { hook: true, stack: true, pause: 50, ..Parts::default() });
        assert_eq!(pages_of("0x30003c000-0x30003f000"), Some((0x3000_3c000, 0x3000_3f000)));
        assert!(pages_of("0x2-0x1").is_none() && pages_of("x").is_none());
        for off in ["", "0", "off", "pause=x"] {
            assert_eq!(Parts::of(off), Parts::default());
        }
    }
}
