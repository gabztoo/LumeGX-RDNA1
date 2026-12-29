//! Which buffer had an address of the card's, for the report of a page fault: every buffer with memory of its own,
//! with its address, size and name, the frame it was made and the frame it ended in, and the code that let the last
//! share of it go. Not the pieces of our heaps (`crate::shadow::near` tells of the title's copies in those), nor
//! textures, whose address D3D12 does not tell.
//!
//! The runtime's own data (`Host::removal_data`) names what *begins* below the address by at most the size the device
//! says, 64 KiB for the smallest thing, which takes 4 KiB of memory: a name there does not show that the address was
//! ever the thing's. Here each has its real size ([`takes`]), so the report can say whether it reached the address,
//! and what lies nearest on both sides.
//!
//! **Cost.** A note as a buffer is made and one as it ends, some thousands in an hour; nothing at a draw, a bind or a
//! frame. The ended ones are kept up to [`ENDED`], the oldest go first. On where page faults are reported
//! ([`crate::host::faults_on`]).
//!
//! **Libraries.** An upscaler's own buffers are seen where the device's creations come through `crate::smallmem`
//! (`LARP_SMALL_KEEP`, `LARP_SMALL_WATCH`); without those switches the device is left as it is.
//!
//! **Kept ones.** What `crate::smallkeep` holds has not ended for D3D12: the hold tells of it here ([`kept`]), so the
//! report does not call it alive. It is told as ended only once it is given back.
//!
//! **Heaps of streamed textures** stand here too, with the address and size of the heap ([`heap`]): a texture let go long
//! before says nothing of when its memory went, which is when its heap did.
//!
//! The end is seen by an object the buffer holds as private data, whose last release may come on any thread and with
//! any lock held: [`BOOK`]'s lock is taken for the note alone, and nothing is called or dropped under it.

use std::collections::{BTreeMap, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::AcqRel, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

/// The most ended buffers told of: about 1 MB with their names.
const ENDED: usize = 4096;
/// The most characters kept of a name.
const NAME: usize = 80;
/// The callers noted at an end.
const CALLERS: usize = 10;
/// How many of each sort the report names.
const TOLD: usize = 3;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct When {
    frame: u64,
    started: u64,
}

impl When {
    fn now() -> When {
        When { frame: crate::frame::current(), started: crate::host::started() }
    }

    fn said(&self, now: &When) -> String {
        format!("{} frames ago (frame {}, submission {})", now.frame.saturating_sub(self.frame), self.frame, self.started)
    }
}

#[derive(Clone, Debug)]
struct Row {
    at: u64,
    bytes: u64,
    name: String,
    made: When,
}

#[derive(Clone, Copy, Debug, Default)]
struct End {
    when: When,
    thread: u32,
    by: [usize; CALLERS],
    /// Held by `crate::smallkeep` since then: `when` is when that gave it back.
    kept: Option<When>,
}

/// What became of a buffer that is not alive.
#[derive(Clone, Copy)]
enum Fate<'a> {
    Kept(&'a When),
    Ended(&'a End),
}

/// What a buffer of `bytes` takes of the card: its size in steps of 4 KiB, from more than half of 64 KiB on in steps of
/// 256 KiB (measured on an RX 5700 XT and an R9700, `crate::smallkeep`; between 32 and 64 KiB not measured).
fn takes(bytes: u64) -> u64 {
    let steps = bytes.max(1).next_multiple_of(4 << 10);
    if steps > 32 << 10 { steps.next_multiple_of(256 << 10) } else { steps }
}

struct Book {
    /// By number.
    alive: BTreeMap<u64, Row>,
    /// Ended for everybody else, and held since then, by number.
    kept: BTreeMap<u64, (Row, When)>,
    ended: VecDeque<(Row, End)>,
    /// Ended ones no longer told of, and the frame the last of them ended in.
    forgotten: (u64, u64),
}

static BOOK: Mutex<Book> = Mutex::new(Book::new());

fn book() -> MutexGuard<'static, Book> {
    BOOK.lock().unwrap_or_else(|e| e.into_inner())
}

impl Book {
    const fn new() -> Book {
        Book { alive: BTreeMap::new(), kept: BTreeMap::new(), ended: VecDeque::new(), forgotten: (0, 0) }
    }

    /// Buffer `number` ended. Back: the row that made room, for the caller to drop without the lock.
    fn end(&mut self, number: u64, mut end: End) -> Option<(Row, End)> {
        let row = match self.kept.remove(&number) {
            Some((row, since)) => {
                end.kept = Some(since);
                row
            }
            None => self.alive.remove(&number)?,
        };
        let old = if self.ended.len() >= ENDED { self.ended.pop_front() } else { None };
        if let Some((_, end)) = &old {
            self.forgotten = (self.forgotten.0 + 1, end.when.frame);
        }
        self.ended.push_back((row, end));
        old
    }

    /// Buffer `number` was found ended and is held from now on.
    fn keep(&mut self, number: u64, now: When) {
        if let Some(row) = self.alive.remove(&number) {
            self.kept.insert(number, (row, now));
        }
    }

    /// Of the page at `va`: who had it, and the nearest on both sides, alive, kept or ended. `libraries`: their buffers
    /// are noted too.
    fn said(&self, va: u64, now: &When, libraries: bool, callers: impl Fn(&End) -> String) -> String {
        let page = va & !0xfff;
        let reaches = |r: &Row| (r.at & !0xfff) <= page && page < (r.at & !0xfff) + takes(r.bytes);
        let alive = || self.alive.values().map(|r| (r, None));
        // (The last ended first.)
        let all = || {
            let kept = self.kept.values().map(|(r, since)| (r, Some(Fate::Kept(since))));
            alive().chain(kept).chain(self.ended.iter().rev().map(|(r, e)| (r, Some(Fate::Ended(e)))))
        };
        let tell = |(r, fate): (&Row, Option<Fate>)| {
            let life = match fate {
                None => format!("alive, made {}", r.made.said(now)),
                Some(Fate::Kept(since)) => {
                    format!("made {}, ended {} and kept since with its memory (LARP_SMALL_KEEP)", r.made.said(now), since.said(now))
                }
                Some(Fate::Ended(End { when, kept: Some(since), .. })) => {
                    format!("made {}, ended {}, kept from then on and given back {}", r.made.said(now), since.said(now), when.said(now))
                }
                Some(Fate::Ended(e)) => format!("made {}, ended {} on thread {} by {}", r.made.said(now), e.when.said(now), e.thread, callers(e)),
            };
            let away = if r.at > va {
                format!("begins {} KB above", (r.at - va).div_ceil(1024))
            } else {
                let reach = if reaches(r) { "reaches" } else { "does not reach" };
                format!("begins {} KB below and {reach} the address with the {} KB it takes", (va - r.at) >> 10, takes(r.bytes) >> 10)
            };
            format!("\"{}\" {:#x}+{:#x}: {away}, {life}", r.name, r.at, r.bytes)
        };
        let had: Vec<_> = all().filter(|(r, _)| reaches(r)).take(2 * TOLD).map(tell).collect();
        let mut text = if had.is_empty() {
            let but = if libraries { "" } else { " (those of upscalers and other libraries are not noted without LARP_SMALL_KEEP or LARP_SMALL_WATCH)" };
            format!("; no buffer noted ever had that page{but}")
        } else {
            format!("; buffers that had that page: {}", had.join("; "))
        };
        // The nearest of each sort and side, apart: many ended ones may lie at one place.
        let sort_of = |fate: &Option<Fate>| match fate {
            None => "alive",
            Some(Fate::Kept(_)) => "kept",
            Some(Fate::Ended(_)) => "ended",
        };
        for (side, above) in [("below", false), ("above", true)] {
            for sort in ["alive", "kept", "ended"] {
                if sort == "kept" && self.kept.is_empty() {
                    continue;
                }
                let mut rows: Vec<_> =
                    all().filter(|(r, f)| sort_of(f) == sort && !reaches(r) && (r.at > va) == above).collect();
                rows.sort_by_key(|(r, _)| r.at.abs_diff(va));
                rows.dedup_by_key(|(r, _)| r.at);
                match rows.first() {
                    Some(&nearest) => text.push_str(&format!("; nearest {sort} buffer {side}: {}", tell(nearest))),
                    None => text.push_str(&format!("; no {sort} buffer {side}")),
                }
            }
        }
        text.push_str(&format!(" ({} buffers alive, {} ended ones noted", self.alive.len(), self.ended.len()));
        if !self.kept.is_empty() {
            text.push_str(&format!(", {} ended and kept", self.kept.len()));
        }
        if self.forgotten.0 > 0 {
            text.push_str(&format!(", {} that ended up to frame {} forgotten", self.forgotten.0, self.forgotten.1));
        }
        text.push(')');
        text
    }
}

/// `text` as it is kept.
fn cut(text: &str) -> String {
    text.chars().take(NAME).collect()
}

/// `resource`, with memory of its own, was made: noted if it is a buffer and not noted yet.
pub(crate) fn made(resource: &ID3D12Resource, name: impl FnOnce() -> String) {
    if !crate::host::faults_on() || number_of(resource).is_some() {
        return;
    }
    // SAFETY: plain queries of a live object.
    let (desc, at) = unsafe { (resource.GetDesc(), resource.GetGPUVirtualAddress()) };
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_BUFFER || at == 0 {
        return;
    }
    note(resource, Row { at, bytes: desc.Width, name: cut(&name()), made: When::now() }, 0);
}

/// Whether `heap` stands here ([`heap`]), or nothing is noted at all.
pub(crate) fn knows(heap: &ID3D12Heap) -> bool {
    !crate::host::faults_on() || number_of(heap).is_some()
}

/// `heap`, one of streamed textures, lies at `at`: noted, and its end with it.
pub(crate) fn heap(heap: &ID3D12Heap, at: u64) {
    if !knows(heap) {
        // SAFETY: a plain query of a live object.
        let bytes = unsafe { heap.GetDesc() }.SizeInBytes;
        note(heap, Row { at, bytes, name: "heap of streamed textures".to_owned(), made: When::now() }, bytes);
    }
}

/// `object` is `row` from now on, until it ends. `heap`: its bytes, if it is a heap of textures.
fn note(object: &ID3D12Object, row: Row, heap: u64) {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let number = NEXT.fetch_add(1, Relaxed);
    book().alive.insert(number, row);
    // SAFETY: the 8 bytes are copied; the resource takes its own share of the witness, ours goes. (Without the
    // lock: refused, the last release is here, and ends the row.)
    unsafe {
        let _ = object.SetPrivateData(&NUMBER, 8, Some((&raw const number).cast()));
        let witness = Box::into_raw(Box::new(Witness { table: &WITNESS_TABLE, count: AtomicU32::new(1), number, heap }));
        let _ = object.SetPrivateDataInterface(&WITNESS, IUnknown::from_raw_borrowed(&witness.cast()));
        witness_release(witness);
    }
}

/// `object` is called `text` from now on ([`crate::host::name`]).
pub(crate) fn named(object: &ID3D12Object, text: &str) {
    if let Some(number) = number_of(object) {
        let name = cut(text);
        let old = book().alive.get_mut(&number).map(|row| std::mem::replace(&mut row.name, name));
        drop(old);
    }
}

/// `resource` ended for everybody but `crate::smallkeep`, which holds it from now on: noted, and said by its name in the
/// runtime's own lists, which know it as alive.
pub(crate) fn kept(resource: &ID3D12Resource) {
    if let Some(number) = number_of(resource) {
        book().keep(number, When::now());
    }
    if crate::host::names_on() {
        let name = format!("kept, ended in frame {}: {}", crate::frame::current(), name_of(resource));
        // SAFETY: a plain call on a live object.
        let _ = unsafe { resource.SetName(&windows::core::HSTRING::from(name)) };
    }
}

/// Where `SetName` puts a name (`WKPDID_D3DDebugObjectNameW`).
const DEBUG_NAME: GUID = GUID::from_u128(0x4cca_5fd8_921f_42c8_8566_70ca_f2a9_b741);

/// The name D3D12 has of `object`.
pub(crate) fn name_of(object: &ID3D12Object) -> String {
    let (mut name, mut size) = ([0u16; 256], 512u32);
    // SAFETY: a live object; at most `size` bytes are written. (A longer name is refused.)
    let read = unsafe { object.GetPrivateData(&DEBUG_NAME, &mut size, Some(name.as_mut_ptr().cast())) };
    match read {
        Ok(()) => String::from_utf16_lossy(&name[..(size as usize / 2).min(256)]).trim_end_matches('\0').to_owned(),
        Err(_) => "unnamed".to_owned(),
    }
}

/// For the report of a page fault at `va`.
pub(crate) fn near(va: u64) -> String {
    if !crate::host::faults_on() {
        return String::new();
    }
    // (A report must not wait for a thread that stopped with the lock.)
    let Some(book) = crate::lastword::try_lock(&BOOK) else {
        return "; the buffers near it are held by another thread".to_owned();
    };
    told(&book, va)
}

fn told(book: &Book, va: u64) -> String {
    book.said(va, &When::now(), crate::smallkeep::on() || crate::smallmem::on(), |end| callers_said(&end.by))
}

/// As [`near`], waiting for the lock, which other tests take.
#[cfg(test)]
pub(crate) fn near_waiting(va: u64) -> String {
    told(&book(), va)
}

const NUMBER: GUID = GUID::from_u128(0x71d3_08ae_52f6_4c1d_9a7b_e04c_66b1_3f25);
const WITNESS: GUID = GUID::from_u128(0x71d3_08af_52f6_4c1d_9a7b_e04c_66b1_3f25);

fn number_of(object: &ID3D12Object) -> Option<u64> {
    let (mut number, mut size) = (0u64, 8u32);
    // SAFETY: a live object; at most `size` bytes are written.
    unsafe { object.GetPrivateData(&NUMBER, &mut size, Some((&raw mut number).cast())) }.ok()?;
    (size == 8).then_some(number)
}

/// The object a buffer holds as private data: its last release is the buffer's end.
#[repr(C)]
struct Witness {
    table: &'static WitnessTable,
    count: AtomicU32,
    number: u64,
    /// A heap of textures: its bytes. 0: a buffer.
    heap: u64,
}

#[repr(C)]
struct WitnessTable {
    query: unsafe extern "system" fn(*mut Witness, *const GUID, *mut *mut c_void) -> HRESULT,
    add: unsafe extern "system" fn(*mut Witness) -> u32,
    release: unsafe extern "system" fn(*mut Witness) -> u32,
}

static WITNESS_TABLE: WitnessTable = WitnessTable { query: witness_query, add: witness_add, release: witness_release };

unsafe extern "system" fn witness_query(this: *mut Witness, id: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if out.is_null() {
        return windows::Win32::Foundation::E_POINTER;
    }
    // SAFETY: COM's contract: a live object, an id and a place for the pointer.
    unsafe {
        if id.is_null() || *id != IUnknown::IID {
            *out = std::ptr::null_mut();
            return windows::Win32::Foundation::E_NOINTERFACE;
        }
        witness_add(this);
        *out = this.cast();
    }
    windows::Win32::Foundation::S_OK
}

unsafe extern "system" fn witness_add(this: *mut Witness) -> u32 {
    // SAFETY: a live object.
    unsafe { (*this).count.fetch_add(1, Relaxed) + 1 }
}

unsafe extern "system" fn witness_release(this: *mut Witness) -> u32 {
    // SAFETY: a live object, made by `Box::into_raw`; the last share frees it.
    unsafe {
        let left = (*this).count.fetch_sub(1, AcqRel) - 1;
        if left == 0 {
            let Witness { number, heap, .. } = *Box::from_raw(this);
            if heap != 0 {
                crate::lastchanges::note(crate::lastchanges::Kind::TextureHeapGone, heap >> 10);
            }
            let end = End { when: When::now(), thread: windows_sys::Win32::System::Threading::GetCurrentThreadId(), by: callers(), kept: None };
            let old = book().end(number, end);
            drop(old);
        }
        left
    }
}

/// Who called, the nearest first; what module each is in is looked up for the report alone ([`callers_said`]).
fn callers() -> [usize; CALLERS] {
    let mut frames = [std::ptr::null_mut::<c_void>(); CALLERS];
    // SAFETY: the frames' places, and no hash asked for.
    unsafe {
        windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace(2, CALLERS as u32, frames.as_mut_ptr(), std::ptr::null_mut())
    };
    frames.map(|f| f as usize)
}

/// The first three of `by` outside D3D12, as module and offset.
fn callers_said(by: &[usize]) -> String {
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW, GetModuleHandleExW,
    };
    let mut said = Vec::new();
    for &frame in by.iter().filter(|&&f| f != 0) {
        let mut module = std::ptr::null_mut();
        let mut name = [0u16; 260];
        // SAFETY: an address, a place for the module it is in, and one for the module's name.
        let len = unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                frame as *const u16,
                &mut module,
            );
            if module.is_null() { 0 } else { GetModuleFileNameW(module, name.as_mut_ptr(), 260) }
        };
        let path = String::from_utf16_lossy(&name[..len as usize]);
        let file = path.rsplit('\\').next().unwrap_or("");
        if file.to_ascii_lowercase().starts_with("d3d12") {
            continue;
        }
        said.push(if len == 0 { format!("{frame:#x}") } else { format!("{file}+{:#x}", frame - module as usize) });
        if said.len() == 3 {
            break;
        }
    }
    if said.is_empty() { "unknown".to_owned() } else { said.join(" < ") }
}

/// The title's last frame reset, for the report of any lost card.
struct Reset {
    at: std::time::Instant,
    when: When,
    /// Resets so far.
    count: u64,
    /// The textures that ended in it, and the small ones among them by shape, the most frequent first.
    ended: usize,
    small: Vec<(String, usize)>,
}

static RESET: Mutex<Option<Reset>> = Mutex::new(None);
/// The shapes of small textures the report names.
const SHAPES: usize = 24;

/// The title's frame reset lets go of `ended` ([`crate::poolheap::pool_reserved`]).
pub(crate) fn reset(ended: &[ID3D12Resource]) {
    if !crate::host::faults_on() {
        return;
    }
    let small = shapes(ended.iter().map(|t| {
        // SAFETY: a plain query of a live object.
        let d = unsafe { t.GetDesc() };
        (d.Width, d.Height, d.DepthOrArraySize, d.Format.0, d.Flags.0)
    }));
    let mut last = RESET.lock().unwrap_or_else(|e| e.into_inner());
    let count = last.as_ref().map_or(0, |r| r.count) + 1;
    *last = Some(Reset { at: std::time::Instant::now(), when: When::now(), count, ended: ended.len(), small });
}

/// The small ones of `all` (up to 4,096 texels: 64 KiB at the most a texel takes) by shape and count.
fn shapes(all: impl Iterator<Item = (u64, u32, u16, i32, i32)>) -> Vec<(String, usize)> {
    let mut by = BTreeMap::new();
    for shape in all.filter(|&(w, h, d, ..)| w * u64::from(h) * u64::from(d) <= 4096) {
        *by.entry(shape).or_insert(0usize) += 1;
    }
    let mut by: Vec<_> = by.into_iter().collect();
    by.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
    by.into_iter()
        .map(|((w, h, d, format, flags), n)| {
            let layers = if d > 1 { format!("x{d}") } else { String::new() };
            (format!("{w}x{h}{layers} f{format} flags {flags:#x}"), n)
        })
        .collect()
}

/// For the report: when the last frame reset was and what ended in it.
pub(crate) fn reset_said() -> String {
    if !crate::host::faults_on() {
        return String::new();
    }
    let Some(last) = crate::lastword::try_lock(&RESET) else { return String::new() };
    let Some(r) = last.as_ref() else { return "; no frame reset of the title's in this run".to_owned() };
    let small: usize = r.small.iter().map(|s| s.1).sum();
    let named: Vec<String> = r.small.iter().take(SHAPES).map(|(shape, n)| format!("{n} of {shape}")).collect();
    let more = if r.small.len() > SHAPES { format!(" and {} shapes more", r.small.len() - SHAPES) } else { String::new() };
    format!(
        "; the title's last frame reset (number {}) {}, {:.0} s: {} textures written by the card ended in it, {small} small ones: {}{more}",
        r.count,
        r.when.said(&When::now()),
        r.at.elapsed().as_secs_f64(),
        r.ended,
        if named.is_empty() { "none".to_owned() } else { named.join(", ") }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(frame: u64) -> When {
        When { frame, started: frame * 10 }
    }

    fn row(at_: u64, bytes: u64, name: &str) -> Row {
        Row { at: at_, bytes, name: name.to_owned(), made: at(1) }
    }

    fn end(frame: u64) -> End {
        End { when: at(frame), thread: 7, by: [0; CALLERS], kept: None }
    }

    fn said(b: &Book, va: u64) -> String {
        b.said(va, &at(100), true, |_| "x.dll+0x10".to_owned())
    }

    #[test]
    fn a_buffer_takes_what_was_measured() {
        assert_eq!([0, 8, 4096, 4097, 32 << 10].map(|b| takes(b) >> 10), [4, 4, 4, 8, 32]);
        assert_eq!([(32 << 10) + 1, 64 << 10, 256 << 10, 300 << 10].map(|b| takes(b) >> 10), [256, 256, 256, 512]);
    }

    #[test]
    fn the_report_tells_a_neighbour_from_who_had_the_page() {
        let mut b = Book::new();
        b.alive.insert(1, row(0x3000_3b000, 0x100, "below"));
        b.alive.insert(2, row(0x3000_3d000, 1024, "clock"));
        b.alive.insert(3, row(0x3000_40000, 64, "above"));
        b.end(2, end(60));
        // The page the clock had.
        let t = said(&b, 0x3000_3d800);
        assert!(t.contains("buffers that had that page: \"clock\" 0x30003d000+0x400: begins 2 KB below and reaches the address with the 4 KB it takes"), "{t}");
        assert!(t.contains("ended 40 frames ago (frame 60, submission 600) on thread 7 by x.dll+0x10"), "{t}");
        assert!(t.contains("nearest alive buffer below: \"below\" 0x30003b000+0x100: begins 10 KB below and does not reach the address"), "{t}");
        assert!(t.contains("nearest alive buffer above: \"above\" 0x300040000+0x40: begins 10 KB above, alive"), "{t}");
        assert!(t.contains("no ended buffer above") && t.ends_with("(2 buffers alive, 1 ended ones noted)"), "{t}");
        // The next page: the clock is a neighbour there and never had it.
        let t = said(&b, 0x3000_3e000);
        assert!(t.starts_with("; no buffer noted ever had that page"), "{t}");
        assert!(t.contains("nearest ended buffer below: \"clock\" 0x30003d000+0x400: begins 4 KB below and does not reach"), "{t}");
    }

    #[test]
    fn of_ended_ones_at_one_place_the_last_is_told_first() {
        let mut b = Book::new();
        for (n, frame) in [(1, 10), (2, 50), (3, 30)] {
            b.alive.insert(n, row(0x5000, 16, &format!("no {n}")));
            b.end(n, end(frame));
        }
        let t = said(&b, 0x9000);
        assert!(t.contains("nearest ended buffer below: \"no 3\""), "{t}");
        assert_eq!(said(&b, 0x5000).matches("reaches the address").count(), 3);
    }

    #[test]
    fn the_book_stays_small_and_says_what_it_forgot() {
        let mut b = Book::new();
        for n in 0..ENDED as u64 + 100 {
            b.alive.insert(n, row(n << 12, 1, "b"));
            assert_eq!(b.end(n, end(n)).is_some(), n >= ENDED as u64);
        }
        assert_eq!((b.alive.len(), b.ended.len(), b.forgotten), (0, ENDED, (100, 99)));
        assert!(said(&b, 0).contains("100 that ended up to frame 99 forgotten"));
        assert!(b.end(12345, end(1)).is_none(), "one never noted");
        assert!(std::mem::size_of::<(Row, End)>() + NAME <= 288, "{}", std::mem::size_of::<(Row, End)>());
        assert_eq!(cut(&"a".repeat(200)).len(), NAME);
    }

    #[test]
    fn what_the_hold_keeps_is_not_called_alive() {
        let mut b = Book::new();
        b.alive.insert(1, row(0x3000_3d000, 1024, "clock"));
        b.keep(1, at(40));
        let t = said(&b, 0x3000_3d800);
        assert!(t.contains("made 99 frames ago (frame 1, submission 10), ended 60 frames ago (frame 40, submission 400) and kept since"), "{t}");
        assert!(!t.contains("alive, made") && t.ends_with("(0 buffers alive, 0 ended ones noted, 1 ended and kept)"), "{t}");
        let t = said(&b, 0x3000_3e000);
        assert!(t.contains("nearest kept buffer below: \"clock\"") && t.contains("no ended buffer below"), "{t}");
        // Given back at the limit.
        b.end(1, end(90));
        let t = said(&b, 0x3000_3d800);
        assert!(t.contains("ended 60 frames ago (frame 40, submission 400), kept from then on and given back 10 frames ago"), "{t}");
        assert!(!t.contains("kept buffer") && t.ends_with("(0 buffers alive, 1 ended ones noted)"), "{t}");
        // One never noted, and one that is kept twice.
        b.keep(1, at(95));
        assert!(b.kept.is_empty());
    }

    #[test]
    fn the_report_says_whose_buffers_are_not_noted() {
        let b = Book::new();
        let t = b.said(0x5000, &at(1), false, |_| String::new());
        assert!(t.starts_with("; no buffer noted ever had that page (those of upscalers and other libraries are not noted"), "{t}");
        assert!(!said(&b, 0x5000).contains("libraries"));
    }

    #[test]
    fn a_resets_small_textures_are_counted_by_shape() {
        let water = (64, 64, 1, 16, 5);
        let s = shapes([water, (1920, 1080, 1, 10, 5), (15, 9, 1, 2, 4), water, (8, 8, 8, 10, 4)].into_iter());
        assert_eq!(s[0], ("64x64 f16 flags 0x5".to_owned(), 2));
        assert_eq!(s.len(), 3);
        assert!(s.contains(&("8x8x8 f10 flags 0x4".to_owned(), 1)));
    }

    /// On Windows' software device: a buffer of the layer's is noted as it is made, has the name it gets later, and is
    /// seen to end.
    #[test]
    fn a_buffer_is_seen_to_come_and_go() {
        let Some(host) = crate::host::host() else {
            println!("no device");
            return;
        };
        if !crate::host::faults_on() {
            println!("page faults are not reported: nothing noted");
            return;
        }
        let made = host.uav_buffer(crate::hostmem::Pool::Bind, 1040).expect("a buffer");
        let number = number_of(&made).expect("noted");
        // SAFETY: a plain query of a live buffer.
        let va = unsafe { made.GetGPUVirtualAddress() };
        crate::host::name(&made, || "a test's".to_owned());
        {
            let book = book();
            let row = &book.alive[&number];
            assert_eq!((row.at, row.bytes), (va, 1040));
            assert!(row.name.starts_with("a test's"), "{}", row.name);
        }
        assert!(near(va).contains("a test's"), "{}", near(va));
        kept(&made);
        assert!(book().kept.contains_key(&number) && name_of(&made).starts_with("kept, ended in frame"), "{}", name_of(&made));
        assert!(name_of(&made).contains("a test's"), "{}", name_of(&made));
        drop(made);
        let book = book();
        assert!(!book.alive.contains_key(&number) && !book.kept.contains_key(&number));
        let (_, end) = book.ended.iter().rev().find(|(r, _)| r.at == va && r.name.starts_with("a test's")).expect("ended");
        assert!(callers_said(&end.by).contains(".exe+"), "{}", callers_said(&end.by));
    }
}
