//! Title memory by address, for translated shaders that read and write
//! through raw 40-bit addresses (`larp_shader::emit::SLOT_MEMORY`: the
//! title's programs that walk the console's ray-tracing structures, the
//! only ones whose translations do; the structures lie in plain title
//! memory, in no buffer object, and nothing builds them).
//!
//! The copies are the ones every other access uses ([`crate::shadow`]: a
//! title buffer's copy, or the 4 MiB window of memory outside buffers), so
//! a root view and a raw address reach the same host bytes. This module
//! keeps what a shader needs to find them:
//!
//! - the **directory**: per 64 KiB page of title address space the number
//!   of the copy that holds the page (0: none) and the page's byte offset
//!   in it; one buffer for all lists, entries only ever go from empty to
//!   filled;
//! - per view heap a run of slots with a raw unordered access view of each
//!   numbered copy (slot 0 of the run: a null view, for pages without a
//!   copy);
//! - the **faults**: the page numbers shaders found empty, read back here
//!   once a frame, so the copies exist from the next frame on. A pointer a
//!   shader takes out of memory cannot be known before it runs; the
//!   addresses a dispatch is given as root views are made ready before it.
//!
//! **A page that is not there when a shader touches it is a lost access**:
//! the read gives 0, the store is dropped, and the fault note only helps
//! the next frame. So before a dispatch the host makes ready everything it
//! can see the dispatch name: the whole copy around each root view, around
//! each pair of root constants that is a title address and around each
//! root constant that is one in 256-byte units, and the 4 MiB after each
//! (a structure may cross a window's end).
//!
//! shortcut: a copy that is numbered is kept until nothing named it for
//! [`IDLE_FRAMES`] frames, and there are at most [`COPIES`] of them (4 MiB
//! windows mostly: 4 GiB at most). Every list of such a shader brings up
//! to date the numbered copies something named in the last [`IDLE_FRAMES`]
//! frames and, if it can store by address, declares them written (the
//! bytes are compared on the CPU afterwards, as for any unordered access
//! view): a dirty-page mask written by the shader would bound both.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use larp_shader::emit::{MEMORY_FAULTS, MEMORY_PAGES, MEMORY_PART_VIEWS, MEMORY_PARTS};
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use crate::askwhy::{Ask, Who};
use crate::descriptor::host::HostHeap;
use crate::host::{HostList, host};
use crate::shadow::Shadow;

/// Copies that can be numbered (the run of heap slots is one longer). A
/// listed frame of the opening cutscene names about 50 windows.
const COPIES: u32 = 1023;
/// The parts of title memory with structures (`crate::trees`) that have a view of their own behind the copies'
/// (`larp_shader::emit::MEMORY_PARTS`), and the most of one its view shows: the shader's offset is of 32 bits.
const PARTS: u32 = 2;
const PART_MOST: u64 = (4 << 30) - PAGE;

/// The pages the directory says a part of `len` bytes has in its view: one less where the view ends before the part does, so
/// that a node of 128 bytes that begins in the last of them lies in the view whole. What is behind them goes by the directory.
fn part_pages(len: u64) -> u32 {
    if len > PART_MOST { (PART_MOST / PAGE - 1) as u32 } else { (len / PAGE) as u32 }
}
const _: () = assert!(MEMORY_PART_VIEWS == COPIES + 1);
type CopyNumber = u16;
const _: () = assert!(COPIES <= CopyNumber::MAX as u32);
/// A window of memory outside buffers (`shadow.rs`).
const CELL: u64 = 4 << 20;
/// A directory page.
const PAGE: u64 = 1 << 16;
/// A buffer of pieces (`crate::pieces`) is numbered in sections of this
/// size (a large one is one section): a raw view reaches 2^27 dwords at
/// most, and a directory offset is 32 bits.
const SECTION: u64 = crate::pieces::LARGE;
/// `Numbered::used` of the copies of the title's own ray structures (`crate::trees`): never idle.
const PINNED: u64 = u64::MAX / 2;

struct Memory {
    /// Buffer, its mapping, its GPU address.
    directory: (ID3D12Resource, *mut u32, u64),
    /// CPU mirror of directory copy numbers only. Zero means no copy;
    /// page offsets live only in the GPU-facing directory.
    copy_numbers: Vec<CopyNumber>,
    faults: (ID3D12Resource, *mut u32, u64),
    /// Copy `n` is `copies[n - 1]`; None: a number given back
    /// ([`Memory::give_back`]), free for the next copy.
    copies: Vec<Option<Numbered>>,
    /// Numbered copies by their `Arc` (its address while numbered) and
    /// section ([`Numbered::section`]; `u64::MAX` for a whole copy).
    by_shadow: HashMap<(usize, u64), CopyNumber>,
    /// Zero-based copy indices given back, free.
    free: Vec<CopyNumber>,
    /// Numbers handed out so far: each hand-out's id (`Numbered::id`).
    handed: u64,
    /// Per host view heap (by address): the first slot of its run, the
    /// hand-out whose view each slot shows (0: the null view), and
    /// `handed` when the run was last brought up to date.
    heaps: HashMap<usize, HeapRun>,
    /// The frame the faults were last read in.
    frame: u64,
    /// The frame now, for `Numbered::used`.
    now: u64,
    /// The page of the stand-in addresses to look from for the next ([`stand_in`]).
    stood: u64,
    /// Pages asked for this frame that are not the title's memory.
    refused: std::collections::HashSet<u64>,
}

/// A numbered copy.
struct Numbered {
    shadow: Arc<Shadow>,
    /// Which hand-out of its number this is (unique over the run).
    id: u64,
    /// The last frame something named one of its pages (a root view, a
    /// constant, a fault).
    used: std::cell::Cell<u64>,
    /// The directory pages that show it.
    pages: Vec<u32>,
    /// Of a buffer of pieces: the section numbered, as its offset in the
    /// copy and its bytes; the directory's offsets and the
    /// raw view are the section's.
    section: Option<(u64, u64)>,
    /// Held by the lists with stand-ins that show it ([`Stood`]), besides here.
    held: Arc<Held>,
    /// Its title buffer is released ([`let_go_of`]), but such a list has not run yet: let go once it has.
    leaving: std::cell::Cell<bool>,
    /// A shader came to it by a pointer it had read, when it had no number: it keeps this one ([`Memory::windows`]).
    missed: std::cell::Cell<bool>,
    /// The frame its pages were emptied in, before its number goes ([`Memory::windows`]); 0: it is shown.
    closed: std::cell::Cell<u64>,
}

impl Numbered {
    /// Whether no list names it any more: nothing for [`IDLE_FRAMES`] frames, and no stand-in of it in use.
    fn idle(&self, now: u64) -> bool {
        self.used.get() + IDLE_FRAMES <= now && self.unheld(now)
    }

    /// Whether every list with a stand-in of it has run, the last [`IDLE_FRAMES`] frames ago.
    fn unheld(&self, now: u64) -> bool {
        Arc::strong_count(&self.held) == 1 && over(self.held.0.load(std::sync::atomic::Ordering::Acquire), now)
    }

    /// The title memory the number stands for: the copy's, or its section's.
    fn span(&self) -> (u64, u64) {
        let (start, len) = self.shadow.span();
        self.section.map_or((start, len), |(at, n)| (start + at, n))
    }

    fn key(&self) -> (usize, u64) {
        (Arc::as_ptr(&self.shadow) as usize, self.section.map_or(u64::MAX, |s| s.0))
    }
}

struct HeapRun {
    base: u32,
    shown: Vec<u64>,
    handed: u64,
    /// How many of the parts with a view of their own ([`PARTS`]) it shows.
    parts: usize,
}

/// A number is given back only if nothing named its copy for this many
/// frames: lists recorded since have run by then, and none of those after
/// reaches the copy through the directory (they find the page empty, note
/// a fault, and it gets a number again).
const IDLE_FRAMES: u64 = 8;

/// Frames nothing named a window of title memory for, after which it gives its number back ([`Memory::windows`]).
const WINDOW_FRAMES: u64 = 300;

/// The lists not yet cleared whose programs read title memory by address: the frame of each one's first ask ([`ready`]),
/// by a number of its own.
struct Readers(Mutex<std::collections::BTreeMap<u64, u64>>);

static READERS: Readers = Readers(Mutex::new(std::collections::BTreeMap::new()));

impl Readers {
    fn open(&self) -> std::sync::MutexGuard<'_, std::collections::BTreeMap<u64, u64>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether one began to read in `frame` or before: it may have named what was named by then, and read what the
    /// directory showed then.
    fn since(&self, frame: u64) -> bool {
        self.open().values().any(|&first| first <= frame)
    }
}

/// A list's place among [`READERS`], until it is cleared, which is after its last submission has finished.
pub(crate) struct Reading {
    id: u64,
    of: &'static Readers,
}

impl Reading {
    /// The list reads in frame `now`.
    fn note(reading: &mut Option<Reading>, of: &'static Readers, now: u64) {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        if reading.is_none() {
            let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            of.open().insert(id, now);
            *reading = Some(Reading { id, of });
        }
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        self.of.open().remove(&self.id);
    }
}

/// `LARP_WINDOWS_LET_GO` (on; 0: not): [`Memory::windows`] runs.
fn windows_let_go() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("LARP_WINDOWS_LET_GO").is_ok_and(|v| v.trim() == "0"))
}

/// Whether what ended in frame `end` (as frame + 1; 0: never was) did so [`IDLE_FRAMES`] frames ago. (A title list recorded in
/// parts has its stand-ins with the part they were asked in: the later parts run with it, and have these frames to end.)
fn over(end: u64, now: u64) -> bool {
    end == 0 || end - 1 + IDLE_FRAMES <= now
}

/// The frame + 1 in which the last list that held a copy's number by a stand-in let it go.
#[derive(Default)]
struct Held(std::sync::atomic::AtomicU64);

/// A stand-in address a list's shaders are given: its pages, and the number of the copy they show, are nobody else's until
/// the list is cleared, which is after its last submission has finished.
pub(crate) struct Stood {
    place: usize,
    pages: usize,
    copy: Arc<Held>,
}

impl Stood {
    fn new(place: u64, pages: u64, copy: &Arc<Held>) -> Stood {
        let stood = Stood { place: place as usize, pages: pages as usize, copy: copy.clone() };
        for page in &STAND_PAGES[stood.place..stood.place + stood.pages] {
            page.store(TAKEN, std::sync::atomic::Ordering::Release);
        }
        stood
    }
}

impl Drop for Stood {
    /// (Takes no lock: lists are cleared under their own.)
    fn drop(&mut self) {
        let end = crate::frame::current() + 1;
        self.copy.0.fetch_max(end, std::sync::atomic::Ordering::Release);
        for page in &STAND_PAGES[self.place..self.place + self.pages] {
            page.store(end, std::sync::atomic::Ordering::Release);
        }
    }
}

/// The first of `all` pages in a row of `pages` that are free in frame `now`, from `from` on and round; none if there are none.
fn free_run(pages: &[std::sync::atomic::AtomicU64], from: usize, all: usize, now: u64) -> Option<usize> {
    let (mut at, mut looked) = (from, 0);
    while looked < pages.len() + all {
        if at + all > pages.len() {
            looked += pages.len() - at;
            at = 0;
        }
        let taken = pages.get(at..at + all)?.iter().rposition(|p| {
            let end = p.load(std::sync::atomic::Ordering::Acquire);
            end == TAKEN || !over(end, now)
        });
        match taken {
            None => return Some(at),
            Some(k) => (at, looked) = (at + k + 1, looked + k + 1),
        }
    }
    None
}

/// Per frame: numbers given back, pages left without a copy for want of a
/// number (diagnostics).
static GIVEN_BACK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static NO_NUMBER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Copies let go because only this table still held them
/// ([`Memory::orphans`]), since the start, and their bytes.
static ORPHANS: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// Whether a numbered copy is let go: only this table holds it (`holders`,
/// the strong count of its `Arc`, is 1) and nothing named it for
/// [`IDLE_FRAMES`] frames. Every table that hands a copy out holds it (a
/// title buffer's entry, the windows', the pieces', the fed heap), and so
/// does every list that reads or writes it until its reset: held by none,
/// its title buffer was released or replaced, no ask finds it again and
/// nothing brings it up to date. Its pages are emptied as for any number
/// given back, so a shader that still reaches one notes a fault and the
/// page gets the copy that answers for the memory now.
fn orphaned(holders: usize, used: u64, now: u64) -> bool {
    holders == 1 && used + IDLE_FRAMES <= now
}

/// Whether [`Memory::orphans`] runs: `LARP_MEMORY_ORPHANS=1`, off unless
/// set. A shader that reaches such a copy's pages after it is let go reads
/// zeros for a frame where it read the copy's last contents, which no run
/// in the world has been checked for yet (#468).
fn orphans_let_go() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LARP_MEMORY_ORPHANS").is_some_and(|v| v == "1"))
}

/// What [`Memory::orphans`] gave, let go when dropped: declared before the
/// table's guard, so with its lock let go, and once no submission running
/// now may still read them (`crate::host::retire`).
struct LetGo(Vec<Arc<Shadow>>);

impl Drop for LetGo {
    fn drop(&mut self) {
        for shadow in self.0.drain(..) {
            crate::host::retire(shadow);
        }
    }
}

/// At the title's frame reset (`crate::poolheap`): the numbers of copies on
/// the host buffers `stale`, whose title buffers are released, are taken
/// back and the copies let go once the card is done with them. How many.
pub(crate) fn let_go_of(stale: &std::collections::HashSet<usize>) -> usize {
    let Ok(mut memory) = MEMORY.try_lock().map(Locked) else { return 0 };
    let gone = LetGo(memory.as_mut().map_or_else(Vec::new, |m| m.numbered_of(stale)));
    drop(memory);
    gone.0.len()
}

/// For the memory line (`crate::shadow::memory_line`): the copies numbered
/// now and their bytes, of them those nothing named in the last
/// [`IDLE_FRAMES`] frames and their bytes, and [`ORPHANS`].
pub(crate) fn held() -> [u64; 6] {
    use std::sync::atomic::Ordering::Relaxed;
    let mut out = [0u64; 6];
    if let Some(m) = memory().as_ref() {
        let now = crate::frame::current();
        for c in m.copies.iter().flatten() {
            let (_, len) = c.span();
            out[0] += 1;
            out[1] += len;
            if c.used.get() + IDLE_FRAMES <= now {
                out[2] += 1;
                out[3] += len;
            }
        }
    }
    out[4] = ORPHANS[0].load(Relaxed);
    out[5] = ORPHANS[1].load(Relaxed);
    out
}

/// Per frame, what the lists of shaders that read title memory by address
/// asked of the refreshes ([`ready`]): lists that looked over the numbered
/// copies, then copies and bytes brought up to date, and left out as idle.
static WHOLE: [std::sync::atomic::AtomicU64; 5] = [const { std::sync::atomic::AtomicU64::new(0) }; 5];
const W_LISTS: usize = 0;
const W_REFRESHED: usize = 1;
const W_IDLE: usize = 3;

// SAFETY: the mappings are of buffers the struct owns; all access is under
// the mutex.
unsafe impl Send for Memory {}

static MEMORY: Mutex<Option<Memory>> = Mutex::new(None);

/// What a draw binds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Ready {
    pub(crate) directory: u64,
    pub(crate) faults: u64,
    /// The view heap slot of the null view; copy `n`'s view is `n` further.
    pub(crate) base: u32,
    /// What it was found by: the frame, the numbers handed out by then and the parts of title memory its heap shows.
    by: (u64, u64, u64),
}

/// What [`ready`] gave a list, for its next dispatch ([`again`]).
#[derive(Clone, Copy)]
pub(crate) struct Kept {
    list: (u64, u64),
    heap: usize,
    writes: bool,
    ready: Ready,
}

impl Kept {
    pub(crate) fn new(list: &HostList, heap: &HostHeap, writes: bool, ready: Ready) -> Kept {
        Kept { list: list.refresh_key(), heap: std::ptr::from_ref(heap) as usize, writes, ready }
    }
}

/// `kept`, where [`ready`] would give the same again and leave nothing changed, whatever the dispatch names: the same list,
/// heap and frame, no number handed out or given back since, and no page of the title's ray structures waiting. Everything
/// [`ready`] does is once a frame, once a number and heap, or once a number and list. What a dispatch names matters only
/// where windows are made for it ([`names_guessed`]); else it is the title's structures alone, whose pages are all shown.
/// No lock is taken.
pub(crate) fn again(kept: &Kept, list: &HostList, heap: &HostHeap, writes: bool) -> Option<Ready> {
    use std::sync::atomic::Ordering::Acquire;
    // (The pages first: [`Locked`]'s drop.)
    let stands = !names_guessed()
        && !crate::trees::pages_wait()
        && !TREE_REFUSED.load(Acquire)
        && kept.list == list.refresh_key()
        && kept.heap == std::ptr::from_ref(heap) as usize
        && (kept.writes || !writes)
        && kept.ready.by == (crate::frame::current(), HANDED.load(Acquire), crate::trees::part_count());
    stands.then_some(kept.ready)
}

impl Memory {
    fn new() -> Option<Memory> {
        let host = host()?;
        let make = |dwords: u64, what: &str| {
            let (buffer, data) = host.shared_buffer(crate::hostmem::Pool::Bind, dwords * 4)?;
            crate::host::name(&buffer, || format!("title memory by address: {what}"));
            // SAFETY: a fresh mapping of at least that many bytes.
            unsafe { std::ptr::write_bytes(data, 0, (dwords * 4) as usize) };
            // SAFETY: a live buffer.
            let gpu = unsafe { buffer.GetGPUVirtualAddress() };
            Some((buffer, data.cast::<u32>(), gpu))
        };
        tracing::debug!("title memory by address: a shader reads or writes through raw addresses");
        let dwords = u64::from(MEMORY_PAGES) * 2;
        // The directory is in the card's memory where the host can map it
        // there: every access of a shader that walks a structure reads it
        // first, and the next node's address waits for the read. In the
        // PC's memory each was a trip over the bus.
        let directory = match host.card_mapped_buffer(crate::hostmem::Pool::Bind, dwords * 4) {
            Some((buffer, data)) => {
                crate::host::name(&buffer, || "title memory by address: directory, in the card's memory".into());
                // SAFETY: a fresh mapping of that many bytes.
                unsafe { std::ptr::write_bytes(data, 0, (dwords * 4) as usize) };
                // SAFETY: a live buffer.
                let gpu = unsafe { buffer.GetGPUVirtualAddress() };
                tracing::debug!("title memory by address: the directory is in the card's memory");
                (buffer, data.cast::<u32>(), gpu)
            }
            None => {
                tracing::debug!(
                    "title memory by address: the host maps no buffer in the card's memory; the directory is in the PC's"
                );
                make(dwords, "directory")?
            }
        };
        #[cfg(feature = "diagnostics")]
        DIRECTORY_ON_CARD.store(
            if crate::host::heap_kind(&directory.0).contains("PC memory") { 1 } else { 2 },
            std::sync::atomic::Ordering::Relaxed,
        );
        // The faults: in the PC's memory. Shaders store to them only for a
        // page that has no copy, and the host reads them once a frame (16
        // KiB; from the card's write-combined memory that is a read over the
        // bus).
        // LoadInstances' count, first rejected address, coordinate and reason.
        let fault_dwords = u64::from(MEMORY_FAULTS) + 5;
        let faults = make(fault_dwords, "faults")?;
        Some(Memory {
            directory,
            copy_numbers: vec![0; MEMORY_PAGES as usize],
            faults,
            copies: Vec::new(),
            by_shadow: HashMap::new(),
            free: Vec::new(),
            handed: 0,
            heaps: HashMap::new(),
            frame: u64::MAX,
            now: crate::frame::current(),
            stood: 0,
            refused: Default::default(),
        })
    }

    /// Gives the page of `address` its copy, if it has none and the memory
    /// is the title's; why not, if it has none after. A page that has one is
    /// noted used this frame.
    fn map(&mut self, address: u64) -> Result<(), &'static str> {
        let page = address / PAGE;
        // The last entry stays empty: addresses past the directory read it.
        if page >= u64::from(MEMORY_PAGES) - 1 {
            return Err("past the directory");
        }
        let n = self.copy_number(page);
        if n != 0 {
            if let Some(Some(c)) = self.copies.get(usize::from(n) - 1) {
                c_used(c, self.now);
            }
            return Ok(());
        }
        let start = page * PAGE;
        if let Some(copy) = crate::trees::copy_of_page(start) {
            return self.show_tree(page, copy);
        }
        // A shader's pointer, or a constant taken for an address, may be
        // anything: only memory the title has.
        if self.refused.contains(&page) {
            return Err("not the title's memory");
        }
        // A piece's address is no memory of the process's (`crate::pieces`).
        if !crate::pieces::holds(start, PAGE) && !crate::texture::committed(start as *const u8, PAGE as usize) {
            if crate::regions::owned(start as usize, PAGE as usize) {
                // The title's pool on the card (the builder's scratch memory): what a program stores there
                // by address is lost, and a root view of the same place does not see it ([`stand_in`]).
                return Err("memory only the card has");
            }
            self.refused.insert(page);
            return Err("not the title's memory");
        }
        // The copy a root view at that address would get; a buffer that
        // ends inside the page is passed over for what holds all of it.
        let whole = |s: &Arc<Shadow>| s.offset_in(start).is_some_and(|_| s.left(start) >= PAGE);
        let Some(shadow) = crate::shadow::find(start, 1)
            .filter(whole)
            .or_else(|| crate::shadow::find(start, PAGE).filter(whole))
        else {
            return Err("no copy holds the page");
        };
        let (n, section) = self.numbered(&shadow, start)?;
        let offset = (start - shadow.span().0) - section.map_or(0, |s| s.0);
        if self.copy_number(page) == 0 {
            self.fill(
                page,
                CopyNumber::try_from(n + 1).expect("copy number is bounded by COPIES"),
                offset as u32,
            );
            if let Some(Some(c)) = self.copies.get_mut(n) {
                c.pages.push(page as u32);
            }
        }
        if let Some(Some(c)) = self.copies.get(n) {
            c_used(c, self.now);
        }
        Ok(())
    }

    /// The number (an index) of `shadow`, or of its section around `start`, and that section: the
    /// one it has, or a new one, whose whole pages then show it.
    fn numbered(&mut self, shadow: &Arc<Shadow>, start: u64) -> Result<(usize, Option<(u64, u64)>), &'static str> {
        // SAFETY: a live buffer.
        let flags = unsafe { shadow.buffer.GetDesc() }.Flags;
        if flags.0 & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0 == 0 {
            return Err("its copy cannot be written by shaders");
        }
        // A buffer of pieces: the section around the page.
        let section = shadow.pieces_buffer().then(|| {
            let (first, len) = shadow.span();
            let at = (start - first) / SECTION * SECTION;
            (at, SECTION.min(len - at))
        });
        let key = (Arc::as_ptr(shadow) as usize, section.map_or(u64::MAX, |s| s.0));
        let n = match self.by_shadow.get(&key) {
            Some(&n) => {
                self.shown_again(usize::from(n));
                usize::from(n)
            }
            None => {
                let Some(n) = self.number() else {
                    NO_NUMBER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    static ONCE: std::sync::Once = std::sync::Once::new();
                    ONCE.call_once(|| {
                        tracing::warn!(
                            COPIES,
                            "title memory by address: no number left for another copy (none given back: every \
                             numbered copy was named in the last frames); its pages read zeros"
                        )
                    });
                    return Err("no number left for another copy");
                };
                self.handed += 1;
                self.by_shadow.insert(
                    key,
                    CopyNumber::try_from(n).expect("copy index is bounded by COPIES"),
                );
                // Every page the copy holds whole, not only the one asked
                // for: a structure is more than 64 KiB.
                // shortcut: a page of a title buffer inside this one that
                // has a copy of its own is given this copy too.
                let (first, len) = shadow.span();
                let pages = self.show(n, section.map_or((first, len), |(at, n)| (first + at, n)));
                self.copies[n] = Some(Numbered {
                    shadow: shadow.clone(),
                    id: self.handed,
                    used: std::cell::Cell::new(self.now),
                    pages,
                    section,
                    held: Arc::default(),
                    leaving: std::cell::Cell::new(false),
                    missed: std::cell::Cell::new(false),
                    closed: std::cell::Cell::new(0),
                });
                n
            }
        };
        Ok((n, section))
    }

    /// Every whole page of `[first, first + len)` that shows nothing shows number `n` (an index): those pages.
    fn show(&mut self, n: usize, (first, len): (u64, u64)) -> Vec<u32> {
        let number = CopyNumber::try_from(n + 1).expect("copy number is bounded by COPIES");
        let mut pages = Vec::new();
        let mut at = first.next_multiple_of(PAGE);
        while at + PAGE <= first + len && at / PAGE < u64::from(MEMORY_PAGES) - 1 {
            if self.copy_number(at / PAGE) == 0 {
                self.fill(at / PAGE, number, (at - first) as u32);
                pages.push((at / PAGE) as u32);
            }
            at += PAGE;
        }
        pages
    }

    /// Number `n` is asked for again before it went ([`Memory::windows`]): its pages show it as before.
    fn shown_again(&mut self, n: usize) {
        let Some(c) = self.copies[n].as_ref().filter(|c| c.closed.get() != 0) else { return };
        c.closed.set(0);
        let span = c.span();
        // (A list that passed it over as named by none looks at it again.)
        self.handed += 1;
        let id = self.handed;
        let pages = self.show(n, span);
        if let Some(c) = self.copies[n].as_mut() {
            (c.pages, c.id) = (pages, id);
        }
    }

    /// The pages that show number `n` (an index) show nothing.
    fn hide(&mut self, n: usize, pages: &[u32]) {
        let number = CopyNumber::try_from(n + 1).expect("copy number is bounded by COPIES");
        for &page in pages {
            if self.copy_number(u64::from(page)) == number {
                self.empty(u64::from(page));
            }
        }
    }

    /// An address of the layer's for `[at, at + len)` of title memory that `shadow` holds: pages of
    /// their own in the directory ([`stand_in`]).
    fn stand(&mut self, base: u64, shadow: &Arc<Shadow>, at: u64, len: u64) -> Result<(u64, Stood), &'static str> {
        let (n, section) = self.numbered(shadow, at)?;
        let c = self.copies[n].as_ref().ok_or("no number left for another copy")?;
        c_used(c, self.now);
        let (first, reach) = c.span();
        let into = at - first;
        if into + len > reach {
            return Err("it goes past its section");
        }
        debug_assert!(section.is_none_or(|(_, n)| n == reach));
        // (An address keeps its place in 256 bytes.)
        let low = into & 0xFF;
        let pages = (low + len).div_ceil(PAGE);
        // The page ahead of the first: the builder names a place up to 128 bytes before its vertices.
        let all = pages + 1;
        if all > STANDS / 8 {
            return Err("it is too long");
        }
        // Never pages, nor a copy's number, that a list not run yet still names, however long it waits.
        let place = free_run(&STAND_PAGES, self.stood as usize, all as usize, self.now).ok_or("all stand-ins are in use")? as u64;
        self.stood = (place + all) % STANDS;
        let stood = Stood::new(place, all, &c.held);
        let number = CopyNumber::try_from(n + 1).expect("copy number is bounded by COPIES");
        for k in 0..all {
            let page = base / PAGE + place + k;
            ORIGINS[(place + k) as usize].store((at - low + k * PAGE).wrapping_sub(PAGE), std::sync::atomic::Ordering::Release);
            // Emptied first: no shader sees another copy's number with this one's offset.
            self.empty(page);
            if let Some(offset) = (into - low + k * PAGE).checked_sub(PAGE) {
                self.fill(page, number, offset as u32);
            }
        }
        Ok((base + (place + 1) * PAGE + low, stood))
    }

    /// The page of the title's own ray structures (`crate::trees`) shows their copy, whatever it
    /// showed before: that section of it which holds the page, numbered for good.
    fn show_tree(&mut self, page: u64, copy: Arc<Shadow>) -> Result<(), &'static str> {
        let (first, len) = copy.span();
        let into = page * PAGE - first;
        let at = into / SECTION * SECTION;
        let key = (Arc::as_ptr(&copy) as usize, at);
        let n = match self.by_shadow.get(&key) {
            Some(&n) => usize::from(n),
            None => {
                let Some(n) = self.number() else {
                    TREE_REFUSED.store(true, std::sync::atomic::Ordering::Release);
                    static ONCE: std::sync::Once = std::sync::Once::new();
                    ONCE.call_once(|| tracing::error!("title memory by address: no number for the title's ray structures; they read zeros"));
                    return Err("no number left for another copy");
                };
                self.handed += 1;
                self.by_shadow.insert(key, CopyNumber::try_from(n).expect("copy index is bounded by COPIES"));
                self.copies[n] = Some(Numbered {
                    shadow: copy,
                    id: self.handed,
                    used: std::cell::Cell::new(PINNED),
                    pages: Vec::new(),
                    section: Some((at, SECTION.min(len - at))),
                    held: Arc::default(),
                    leaving: std::cell::Cell::new(false),
                    missed: std::cell::Cell::new(false),
                    closed: std::cell::Cell::new(0),
                });
                n
            }
        };
        self.fill(page, CopyNumber::try_from(n + 1).expect("copy number is bounded by COPIES"), (into - at) as u32);
        Ok(())
    }

    /// Brings the pages of the title's own ray structures up to date: every page one lies in shows
    /// it before a program can come to it, and one it left shows it no more.
    fn trees(&mut self) {
        crate::trees::changed_pages(|start| {
            let page = start / PAGE;
            if page >= u64::from(MEMORY_PAGES) - 1 {
                return;
            }
            if let Some(copy) = crate::trees::copy_of_page(start) {
                let _ = self.show_tree(page, copy);
                return;
            }
            let n = usize::from(self.copy_number(page));
            if n != 0 && self.copies[n - 1].as_ref().is_some_and(|c| c.used.get() == PINNED) {
                self.empty(page);
            }
        });
    }

    /// Copy number for a directory page (0: no copy).
    fn copy_number(&self, page: u64) -> CopyNumber {
        self.copy_numbers[page as usize]
    }

    /// Fills directory entry `page`: the offset first, then the number, so
    /// that a shader that sees the number sees the offset too (the fence
    /// keeps the order for a directory in the card's memory, whose mapping
    /// combines writes).
    fn fill(&mut self, page: u64, n: CopyNumber, offset: u32) {
        let page = page as usize;
        let at = page * 2;
        self.copy_numbers[page] = n;
        // SAFETY: inside the directory's mapping.
        unsafe {
            let entry = self.directory.1.add(at);
            entry.add(1).write_volatile(offset);
            std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
            entry.write_volatile(u32::from(n));
        }
    }

    /// Empties directory entry `page`: the number first, so that a shader
    /// that sees no number reads no offset.
    fn empty(&mut self, page: u64) {
        let page = page as usize;
        let at = page * 2;
        self.copy_numbers[page] = 0;
        // SAFETY: inside the directory's mapping.
        unsafe {
            let entry = self.directory.1.add(at);
            entry.write_volatile(0);
            std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
            entry.add(1).write_volatile(0);
        }
    }

    /// A free number (index into `copies`, whose entry is then None): a
    /// new one while there are, else one given back, else the one whose
    /// copy was named longest ago, if that was [`IDLE_FRAMES`] or more ago.
    fn number(&mut self) -> Option<usize> {
        if let Some(n) = self.free.pop() {
            return Some(usize::from(n));
        }
        if self.copies.len() < COPIES as usize {
            self.copies.push(None);
            return Some(self.copies.len() - 1);
        }
        let n = self
            .copies
            .iter()
            .enumerate()
            .filter_map(|(n, c)| c.as_ref().map(|c| (n, c)))
            // (Not one on its way out: a list may still read by its number.)
            .filter(|(_, c)| c.closed.get() == 0 && c.idle(self.now))
            .min_by_key(|(_, c)| c.used.get())
            .map(|(n, _)| n)?;
        self.give_back(n);
        self.free.pop().map(usize::from)
    }

    /// Takes number `n` (an index) from its copy: the directory pages that
    /// show it are emptied (a shader that reaches one notes a fault), the
    /// view heaps' slots show the next copy given the number when they are
    /// next brought up to date, and the copy is let go by its other holders
    /// in their time.
    fn give_back(&mut self, n: usize) {
        drop(self.take_back(n));
    }

    /// [`Memory::give_back`], with the copy that had the number.
    fn take_back(&mut self, n: usize) -> Option<Numbered> {
        let c = self.copies.get_mut(n).and_then(Option::take)?;
        self.hide(n, &c.pages);
        self.by_shadow.remove(&c.key());
        self.free
            .push(CopyNumber::try_from(n).expect("copy index is bounded by COPIES"));
        GIVEN_BACK.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some(c)
    }

    /// Takes the numbers from the copies only this table still holds
    /// ([`orphaned`]) and gives the copies to the caller, who lets them go
    /// with the table's lock let go. A number was given back only for
    /// another copy once all [`COPIES`] were out: until then the copy of a
    /// buffer the title released long ago stayed here, with its host
    /// buffers, and no other holder was left to free it.
    fn orphans(&mut self) -> Vec<Arc<Shadow>> {
        let now = self.now;
        let numbers: Vec<usize> = self
            .copies
            .iter()
            .enumerate()
            .filter_map(|(n, c)| c.as_ref().map(|c| (n, c)))
            .filter(|(_, c)| c.unheld(now) && orphaned(Arc::strong_count(&c.shadow), c.used.get(), now))
            .map(|(n, _)| n)
            .collect();
        let gone: Vec<Arc<Shadow>> = numbers.into_iter().filter_map(|n| self.take_back(n)).map(|c| c.shadow).collect();
        if !gone.is_empty() {
            // No number was handed out, but the view heaps' slots of these
            // show the null view from their next look on (`ready`): a slot
            // keeps the buffer it views.
            self.handed += 1;
            ORPHANS[0].fetch_add(gone.len() as u64, std::sync::atomic::Ordering::Relaxed);
            ORPHANS[1].fetch_add(gone.iter().map(|s| s.span().1).sum::<u64>(), std::sync::atomic::Ordering::Relaxed);
        }
        gone
    }

    /// Takes the numbers from the copies whose host buffer is one of `stale`
    /// (by interface pointer), as [`Memory::orphans`] does from those no one
    /// else holds. One a list still has a stand-in of goes later ([`Memory::left`]).
    fn numbered_of(&mut self, stale: &std::collections::HashSet<usize>) -> Vec<Arc<Shadow>> {
        for c in self.copies.iter().flatten().filter(|c| stale.contains(&(c.shadow.buffer.as_raw() as usize))) {
            c.leaving.set(true);
        }
        self.left(crate::frame::current())
    }

    /// Takes the numbers from the windows of title memory outside buffers that nothing named for
    /// [`WINDOW_FRAMES`] frames, and gives their copies to the caller as [`Memory::orphans`] does.
    ///
    /// The structure builder is told of triangles all over streamed memory, each time in another
    /// window of 4 MiB. The number, and the view of it in each heap's run, kept the window from
    /// `crate::shadow::let_go_idle` until all [`COPIES`] numbers were out: 350 windows, 1.4 GB of the PC's
    /// memory, after ten minutes, and 4 GB in the end. One the card alone holds (`Shadow::owned`) stays.
    ///
    /// In two steps. Once the lists that named it have run (`readers`) its pages are emptied. The number, its view in the
    /// heaps and the copy stay as they are until every list that began to read by address up to then has run too: one that
    /// had looked the page up reads on in the same copy, never in another that has the number since. What names it or
    /// misses a page of it meanwhile has it back.
    ///
    /// A program that comes to it by a pointer alone, and hit, is not seen: the directory's read leaves no mark. Its first
    /// read after this gives 0, or its write is dropped, for the frames until its fault is seen; then it stays for good.
    fn windows(&mut self, readers: &Readers) -> Vec<Arc<Shadow>> {
        let now = self.now;
        let cold = |c: &Numbered| {
            c.closed.get() == 0
                && c.shadow.window()
                && !c.shadow.owned()
                && !c.missed.get()
                && c.used.get() + WINDOW_FRAMES <= now
                && c.idle(now)
                && !readers.since(c.used.get())
        };
        for n in 0..self.copies.len() {
            let Some(c) = self.copies[n].as_mut().filter(|c| cold(c)) else { continue };
            c.closed.set(now.max(1));
            let pages = std::mem::take(&mut c.pages);
            self.hide(n, &pages);
        }
        let over = |c: &Numbered| c.closed.get() != 0 && c.idle(now) && !readers.since(c.closed.get());
        let numbers: Vec<usize> = (0..self.copies.len()).filter(|&n| self.copies[n].as_ref().is_some_and(over)).collect();
        let gone: Vec<Arc<Shadow>> = numbers.into_iter().filter_map(|n| self.take_back(n)).map(|c| c.shadow).collect();
        // (The heaps' slots of them show the null view from their next look on.)
        self.handed += u64::from(!gone.is_empty());
        gone
    }

    /// Those of [`Memory::numbered_of`] no list has a stand-in of any more.
    fn left(&mut self, now: u64) -> Vec<Arc<Shadow>> {
        let numbers: Vec<usize> =
            (0..self.copies.len()).filter(|&n| self.copies[n].as_ref().is_some_and(|c| c.leaving.get() && c.unheld(now))).collect();
        let gone: Vec<Arc<Shadow>> = numbers.into_iter().filter_map(|n| self.take_back(n)).map(|c| c.shadow).collect();
        self.handed += u64::from(!gone.is_empty());
        gone
    }

    /// The pages shaders found empty since the last frame: each gets its
    /// copy now.
    fn take_faults(&mut self) {
        // SAFETY: five dwords reserved after the page notes in Memory::new.
        // The card may still be writing the example. Try again next frame.
        let (count, reason, rejected, coordinate) = unsafe {
            let at = self.faults.1.add(MEMORY_FAULTS as usize);
            let count = at.read_volatile();
            let reason = at.add(4).read_volatile();
            let address = u64::from(at.add(1).read_volatile()) | (u64::from(at.add(2).read_volatile()) << 32);
            (count, reason, address, f32::from_bits(at.add(3).read_volatile()))
        };
        let cause = match reason {
            1 => "bound",
            2 => "transform",
            3 => "zero header",
            _ => "",
        };
        if count != 0 && rejected != 0 && !cause.is_empty() && (reason == 3 || !coordinate.is_finite() || coordinate.abs() > 1e6) {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::warn!(count, blas = format_args!("{rejected:#x}"), cause, coordinate,
                    "the title's ray structures: instances left out of the top level so far, first example");
            });
        }
        let mut pages = Vec::new();
        for i in 1..MEMORY_FAULTS as usize {
            // SAFETY: inside the faults' mapping; the GPU may be writing, a
            // number missed now is written again next frame.
            let at = unsafe { self.faults.1.add(i) };
            // SAFETY: as above.
            let page = unsafe { at.read_volatile() };
            if page != 0 {
                pages.push(page);
                // SAFETY: as above.
                unsafe { at.write_volatile(0) };
            }
        }
        if !pages.is_empty() {
            // Each is an access that read 0 or was dropped.
            static SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            if SAID.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 50 {
                tracing::warn!(
                    pages = pages.len(),
                    first = format_args!("{:#x}", u64::from(pages[0]) * PAGE),
                    "title memory by address: shaders touched pages that had no copy (those accesses read 0 or were dropped); the copies are made now"
                );
            }
        }
        for page in pages {
            // (Past the directory: no page of the title's, and the last entry is nobody's.)
            if page >= MEMORY_PAGES - 1 {
                continue;
            }
            let outcome = self.map(u64::from(page) * PAGE);
            let n = usize::from(self.copy_number(u64::from(page)));
            if let Some(Some(c)) = n.checked_sub(1).and_then(|n| self.copies.get(n)) {
                c.missed.set(true);
            }
            if larp_shader::emit::lowered_walks() {
                note_fault(page, outcome.err().unwrap_or("copied now"), self.now);
            }
        }
    }

    /// What a dispatch names: the copy around `address` and the 4 MiB
    /// after it.
    fn name(&mut self, address: u64) {
        let _ = self.map(address);
        // A structure of the title's own is there whole ([`Memory::trees`]): what lies behind is not its.
        if crate::trees::end_at(address).is_some() {
            return;
        }
        let _ = self.map((address & !(CELL - 1)) + CELL);
    }
}

/// Pages of stand-in addresses: 4 GiB of address space that no memory is behind, used in turn, each again only
/// when the list that names it has run ([`Stood`]).
const STANDS: u64 = 1 << 16;
/// Of each: [`TAKEN`], or the frame + 1 it was let go in (0: not used yet).
static STAND_PAGES: [std::sync::atomic::AtomicU64; STANDS as usize] = [const { std::sync::atomic::AtomicU64::new(0) }; STANDS as usize];
const TAKEN: u64 = u64::MAX;
/// The title's address behind each of them.
static ORIGINS: [std::sync::atomic::AtomicU64; STANDS as usize] = [const { std::sync::atomic::AtomicU64::new(0) }; STANDS as usize];
/// Where they begin (0: not taken yet, or none free).
static STAND_BASE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The stand-in addresses' range, taken from the process below the directory's end on the first call.
fn stand_base() -> Option<u64> {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        use windows_sys::Win32::System::Memory::{MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        let (len, end) = (STANDS * PAGE, u64::from(MEMORY_PAGES) * PAGE);
        // Not the last: the directory's last entry stays empty.
        let base = (1..end / len - 1).rev().map(|i| i * len).find(|&at| {
            // SAFETY: address space alone, where it is free; never memory.
            !unsafe { VirtualAlloc(at as *const _, len as usize, MEM_RESERVE, PAGE_READWRITE) }.is_null()
        });
        match base {
            Some(at) => STAND_BASE.store(at, std::sync::atomic::Ordering::Release),
            None => tracing::error!("title memory by address: no address range for stand-ins; structures updated or unpacked read their triangles by page"),
        }
    });
    Some(STAND_BASE.load(std::sync::atomic::Ordering::Acquire)).filter(|&b| b != 0)
}

/// An address for `[at, at + len)` of title memory that programs which go by address reach the very
/// copy of that memory through, brought up to date with `list`.
///
/// The directory answers by 64 KiB pages, with a copy that holds the whole page. Memory of a buffer
/// that begins or ends inside a page is there in the copy of what lies around it: skinned vertices,
/// a few KB the card itself wrote, are not. Nor is a page there before a shader has missed it once,
/// or up to date when only pointers have named it for some frames. A range whose address the host
/// is told before the programs run has none of that: it gets pages of its own, which show the copy
/// from the range's own place on.
pub(crate) fn stand_in(list: &HostList, at: u64, len: u64) -> Result<u64, &'static str> {
    let base = stand_base().ok_or("no address range")?;
    let copy = crate::shadow::find(at, len).filter(|c| c.offset_in(at).is_some() && c.left(at) >= len).ok_or("no copy holds it")?;
    stand_in_copy(list, base, &copy, at, len)
}

/// [`stand_in`] for a range that programs reach through root views as well: the copy is the one such a
/// view of its first byte binds, and of its last. (Buffers of the title's pool may lie over one another:
/// what holds the whole range need not be what holds a byte of it.)
pub(crate) fn stand_in_with_views(list: &HostList, at: u64, len: u64) -> Result<u64, &'static str> {
    let base = stand_base().ok_or("no address range")?;
    let copy = crate::shadow::find(at, 1).filter(|c| c.offset_in(at).is_some()).ok_or("no copy holds it")?;
    let last = crate::shadow::find(at + len.max(1) - 1, 1);
    if copy.left(at) < len || last.is_none_or(|l| !Arc::ptr_eq(&l, &copy)) {
        return Err("its views bind more than one copy");
    }
    stand_in_copy(list, base, &copy, at, len)
}

fn stand_in_copy(list: &HostList, base: u64, copy: &Arc<Shadow>, at: u64, len: u64) -> Result<u64, &'static str> {
    copy.refresh(list, at, len, Ask::sized(Who::RtRange, len));
    let mut guard = memory();
    if guard.is_none() {
        *guard = Memory::new();
    }
    let m = guard.as_mut().ok_or("no directory")?;
    m.now = crate::frame::current();
    let (stand, stood) = m.stand(base, copy, at, len)?;
    drop(guard);
    list.stands.lock().unwrap_or_else(|e| e.into_inner()).push(stood);
    Ok(stand)
}

/// The title's address behind a stand-in ([`stand_in`]); any other as it is.
pub(crate) fn original(at: u64) -> u64 {
    let base = STAND_BASE.load(std::sync::atomic::Ordering::Acquire);
    let into = at.wrapping_sub(base);
    if base == 0 || into >= STANDS * PAGE {
        return at;
    }
    ORIGINS[(into / PAGE) as usize].load(std::sync::atomic::Ordering::Acquire).wrapping_add(into % PAGE)
}

/// The pages shaders found empty, told every 300 frames in which there were any: how often each
/// was, by what came of it, for as long as the run goes (the warning at each frame's stops early).
fn note_fault(page: u32, outcome: &'static str, now: u64) {
    type Seen = (u64, std::collections::BTreeMap<(&'static str, u32), u32>);
    static SEEN: Mutex<Option<Seen>> = Mutex::new(None);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let (since, pages) = seen.get_or_insert_with(|| (now, Default::default()));
    *pages.entry((outcome, page)).or_default() += 1;
    if now < *since + 300 {
        return;
    }
    let mut by: std::collections::BTreeMap<&'static str, Vec<(u32, u32)>> = Default::default();
    for (&(outcome, page), &n) in pages.iter() {
        by.entry(outcome).or_default().push((n, page));
    }
    for (outcome, mut of) in by {
        of.sort_unstable_by(|a, b| b.cmp(a));
        let most: Vec<String> = of.iter().take(12).map(|(n, page)| format!("{:#x} x{n}", u64::from(*page) * PAGE)).collect();
        tracing::info!(
            frames = now - *since,
            pages = of.len(),
            times = of.iter().map(|&(n, _)| u64::from(n)).sum::<u64>(),
            most = %most.join(", "),
            "title memory by address: pages read as zeros: {outcome}"
        );
    }
    *since = now;
    pages.clear();
}

/// Notes copy `c` named in frame `now`.
fn c_used(c: &Numbered, now: u64) {
    c.used.set(c.used.get().max(now));
}

fn memory() -> Locked {
    Locked(MEMORY.lock().unwrap_or_else(|e| e.into_inner()))
}

/// [`Memory::handed`] of the table as its lock was last let go ([`again`]).
static HANDED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// A page of the title's ray structures found no number ([`Memory::show_tree`]): each ask tries again.
static TREE_REFUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// [`MEMORY`], locked.
struct Locked(std::sync::MutexGuard<'static, Option<Memory>>);

impl std::ops::Deref for Locked {
    type Target = Option<Memory>;
    fn deref(&self) -> &Option<Memory> {
        &self.0
    }
}

impl std::ops::DerefMut for Locked {
    fn deref_mut(&mut self) -> &mut Option<Memory> {
        &mut self.0
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        HANDED.store(self.0.as_ref().map_or(0, |m| m.handed), std::sync::atomic::Ordering::Release);
        // (After the count: who finds no page waiting reads the count that came with them.)
        crate::trees::pages_shown();
    }
}

/// Where the directory is (diagnostics): 0 not made yet, 1 the PC's
/// memory, 2 the card's.
#[cfg(feature = "diagnostics")]
static DIRECTORY_ON_CARD: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Whether the directory of title memory by address is in the PC's memory
/// (diagnostics; `None` before it is made).
#[cfg(feature = "diagnostics")]
pub(crate) fn directory_in_pc() -> Option<bool> {
    match DIRECTORY_ON_CARD.load(std::sync::atomic::Ordering::Relaxed) {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

/// What a program that reads title memory by address may reach, for the
/// timing run's report on the slowest programs (diagnostics): the heaps of
/// the directory and the fault notes, and the numbered copies by
/// placement (how many, MB), with those named this frame apart.
#[cfg(feature = "diagnostics")]
pub(crate) fn where_text() -> String {
    let guard = memory();
    let Some(m) = guard.as_ref() else {
        return "directory not made yet".into();
    };
    let mut by: Vec<(&'static str, u64, u64, u64, u64)> = Vec::new();
    for c in m.copies.iter().flatten() {
        let (_, len) = c.span();
        let now = c.used.get() == m.now;
        let place = c.shadow.placement();
        match by.iter_mut().find(|b| b.0 == place) {
            Some(b) => {
                b.1 += 1;
                b.2 += len;
                b.3 += u64::from(now);
                b.4 += if now { len } else { 0 };
            }
            None => by.push((place, 1, len, u64::from(now), if now { len } else { 0 })),
        }
    }
    let copies: Vec<String> = by
        .iter()
        .map(|(p, n, len, n_now, len_now)| {
            format!("{p} {n} ({:.1} MB; named this frame {n_now}, {:.1} MB)", *len as f64 / 1e6, *len_now as f64 / 1e6)
        })
        .collect();
    format!(
        "directory {}, fault notes {}, numbered copies by placement: {}",
        crate::host::heap_kind(&m.directory.0),
        crate::host::heap_kind(&m.faults.0),
        copies.join(", ")
    )
}

/// Copies numbered now, of them named in the last [`IDLE_FRAMES`] frames,
/// how many can be, and since the last call: numbers given back, pages
/// left without a copy for want of a number (diagnostics).
#[cfg(feature = "diagnostics")]
pub(crate) fn numbered() -> (usize, usize, u32, u64, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    let (now, recent) = memory().as_ref().map_or((0, 0), |m| {
        let now = crate::frame::current();
        let live = m.copies.iter().flatten();
        (live.clone().count(), live.filter(|c| c.used.get() + IDLE_FRAMES > now).count())
    });
    (now, recent, COPIES, GIVEN_BACK.swap(0, Relaxed), NO_NUMBER.swap(0, Relaxed))
}

/// The report's line of title memory by address (diagnostics): the numbered copies and what
/// the lists of shaders that read it asked of the refreshes ([`WHOLE`]) since the last call.
#[cfg(feature = "diagnostics")]
pub(crate) fn report(frames: f64) {
    use std::sync::atomic::Ordering::Relaxed;
    if memory().is_none() {
        return;
    }
    let (copies, recent, cap, given_back, no_number) = numbered();
    let w: [u64; 5] = std::array::from_fn(|i| WHOLE[i].swap(0, Relaxed));
    let per = |v: u64| v as f64 / frames;
    let mb = |v: u64| v as f64 / frames / (1 << 20) as f64;
    tracing::debug!(
        "  title memory by address: numbered copies {copies} of {cap}, {recent} of them named in the last \
         {IDLE_FRAMES} frames; per frame {:.1} numbers given back, {:.1} pages left without a copy for want of a \
         number, {:.1} lists looked over the numbered copies and brought {:.0} copies up to date ({:.1} MB), left \
         out {:.0} named by none in the last {IDLE_FRAMES} frames ({:.1} MB)",
        per(given_back),
        per(no_number),
        per(w[W_LISTS]),
        per(w[W_REFRESHED]),
        mb(w[W_REFRESHED + 1]),
        per(w[W_IDLE]),
        mb(w[W_IDLE + 1]),
    );
}

/// Whether what a dispatch may name (its root views, its constants that look like addresses, and the 4 MiB after each) gets
/// its copies before it runs. With the title's own structures (`lowered_walks`) no longer (`LARP_RT_NAMES=1`: as before):
/// they have their buffers (`crate::trees`), and what their builder reads by address it is given stand-ins for
/// ([`stand_in`]). The rest was windows of 4 MiB nothing read: up to 158 made and filled in one frame where a scene brings
/// in its models, 629 MB and a quarter of a second. A page a shader does touch is still noted, and has its copy from the
/// next frame on ([`Memory::take_faults`]).
fn names_guessed() -> bool {
    #[cfg(test)]
    if let Some(guessed) = GUESSED_FOR_TEST.get() {
        return guessed;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !larp_shader::emit::lowered_walks() || std::env::var("LARP_RT_NAMES").is_ok_and(|v| v.trim() == "1"))
}

/// Taken by the tests that hand out numbers of the one table, or compare what it gave: one at a time.
#[cfg(test)]
pub(crate) fn alone_for_test() -> std::sync::MutexGuard<'static, ()> {
    static ALONE: Mutex<()> = Mutex::new(());
    ALONE.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
thread_local! {
    /// [`names_guessed`] for this thread's asks.
    pub(crate) static GUESSED_FOR_TEST: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Before a draw whose shader reads title memory by address: what its
/// root arguments name gets its copies (`addresses`: its root views;
/// `constants`: its root constants, see the module), every numbered copy
/// has its view in `heap`'s run and is brought up to date when `list` is
/// submitted (and, with `writes`, copied back after). None if the host
/// cannot hold it; the draw is then dropped.
pub(crate) fn ready(
    list: &HostList,
    heap: &HostHeap,
    addresses: &[u64],
    constants: &[u32],
    writes: bool,
) -> Option<Ready> {
    // Declared before the table's guard: dropped after it.
    let mut let_go = LetGo(Vec::new());
    let mut guard = memory();
    if guard.is_none() {
        *guard = Memory::new();
    }
    let m = guard.as_mut()?;
    let frame = crate::frame::current();
    m.now = frame;
    Reading::note(&mut list.reading.lock().unwrap_or_else(|e| e.into_inner()), &READERS, frame);
    m.trees();
    let parts_shown = crate::trees::part_count();
    let begins = m.frame != frame;
    if begins {
        m.frame = frame;
        if larp_shader::emit::lowered_walks() {
            crate::trees::line();
        }
        m.refused.clear();
        m.take_faults();
        let_go.0.extend(m.left(frame));
        if orphans_let_go() {
            let_go.0.extend(m.orphans());
        }
    }
    let guessed = names_guessed();
    for &address in addresses {
        if guessed || crate::trees::copy_at(address).is_some() {
            m.name(address);
        }
    }
    // A title address in two constants (low dword, then bits 32 to 39), or
    // in one in 256-byte units. A constant that only looks like one names
    // memory nothing reads; one that is not the title's memory is refused.
    for (i, &c) in constants.iter().enumerate().filter(|_| guessed) {
        if let Some(&high) = constants.get(i + 1)
            && (1..=0xFF).contains(&high)
            && c >= 0x1_0000
        {
            m.name(u64::from(c) | u64::from(high) << 32);
        }
        if c >= 0x0100_0000 {
            m.name(u64::from(c) << 8);
        }
    }
    // (Behind the names: what this dispatch asks for is not among them.)
    if begins && windows_let_go() {
        let_go.0.extend(m.windows(&READERS));
    }
    let key = std::ptr::from_ref(heap) as usize;
    if !m.heaps.contains_key(&key) {
        // Held for the heap's life: not given back with a list's slots.
        let views = if larp_shader::emit::node_reads() { PARTS } else { 0 };
        let base = heap.dynamic(COPIES + 1 + views)?;
        heap.null_raw_uav_at(base);
        for part in 0..views {
            heap.null_raw_uav_at(base + MEMORY_PART_VIEWS + part);
        }
        m.heaps.insert(key, HeapRun { base, shown: Vec::new(), handed: 0, parts: 0 });
    }
    let parts = if larp_shader::emit::node_reads() { crate::trees::parts() } else { Vec::new() };
    let (handed, copies) = (m.handed, &m.copies);
    let run = m.heaps.get_mut(&key)?;
    // The parts of title memory the structures lie in, whole: they come once and stay.
    for (n, copy) in parts.iter().enumerate().take(PARTS as usize).skip(run.parts) {
        let (start, len) = copy.span();
        let len = len.min(PART_MOST);
        heap.raw_uav_at(run.base + MEMORY_PART_VIEWS + n as u32, &copy.buffer, copy.base(), len);
        // Where it lies, for every heap the same: written before any list whose heap has its view.
        // SAFETY: the directory is mapped for good and has these entries.
        unsafe {
            let entry = m.directory.1.add(2 * (MEMORY_PARTS as usize + n));
            entry.write_volatile((start / PAGE) as u32);
            entry.add(1).write_volatile(part_pages(copy.span().1));
        }
        run.parts = n + 1;
    }
    if run.handed != handed {
        // Slots of numbers handed out (or given back) since: the copy that
        // has the number now, or the null view.
        run.shown.resize(copies.len(), 0);
        for (n, c) in copies.iter().enumerate() {
            let id = c.as_ref().map_or(0, |c| c.id);
            if run.shown[n] == id {
                continue;
            }
            match c {
                Some(c) => {
                    let (_, len) = c.span();
                    let at = c.shadow.base() + c.section.map_or(0, |s| s.0);
                    heap.raw_uav_at(run.base + 1 + n as u32, &c.shadow.buffer, at, len);
                }
                None => heap.null_raw_uav_at(run.base + 1 + n as u32),
            }
            run.shown[n] = id;
        }
        run.handed = handed;
    }
    let base = run.base;
    const READ: usize = usize::MAX - 0x6d;
    let first_read = list.first_use(READ);
    // Each copy once per list, whichever list numbered it. The title records
    // its lists on several threads, so a copy can be numbered by another list
    // (or by the frame's fault notes) after this list's first dispatch: this
    // list's shaders reach it through the directory all the same, and a copy
    // it has not brought up to date, or not declared written, would be read
    // as it stands and its stores never looked for. Keyed by hand-out (a
    // number given back and handed out again is another copy), and looked
    // over only when numbers were handed out since the list last looked.
    // Keys: bits 63 and 62 set, then the kind in bits 61..59, apart from
    // textures' and the others'.
    //
    // Not every numbered copy: not one nothing named in the last
    // [`IDLE_FRAMES`] frames (by a root view, a constant or a fault). Before,
    // every list with such a shader brought all of them up to date: the 1,023
    // copies of one run, over 4 GB a list, most of the 31 GB a frame asked of
    // the refreshes.
    // shortcut: a shader that reaches a page of an idle copy through a
    // pointer it read (no root view, no constant, no fault: the page has its
    // copy) reads it as it stands; the copy is brought up to date again once
    // something names it.
    let key = |kind: usize, value: u64| 3 << 62 | kind << 59 | (value as usize & ((1 << 59) - 1));
    let looks = [(0, 2, true), (1, 3, writes)];
    let now = m.now;
    for (epoch, each, wanted) in looks {
        if !wanted || !list.first_use(key(epoch, m.handed)) {
            continue;
        }
        let count = |w: usize, bytes: u64| {
            WHOLE[w].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            WHOLE[w + 1].fetch_add(bytes, std::sync::atomic::Ordering::Relaxed);
        };
        if each == 2 {
            WHOLE[W_LISTS].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        for c in m.copies.iter().flatten() {
            if !list.first_use(key(each, c.id)) {
                continue;
            }
            let (start, len) = c.span();
            if c.used.get() + IDLE_FRAMES <= now {
                if each == 2 {
                    count(W_IDLE, len);
                }
                continue;
            }
            if each == 2 {
                count(W_REFRESHED, len);
                c.shadow.refresh(list, start, len, Ask::sizeless(Who::RtWhole));
            } else if c.shadow.uploaded() {
                // A buffer object the title made for the CPU to write and the
                // GPU to read: that a program storing by address could reach
                // its copy through the directory is not a write of it
                // (counted).
                crate::bufobj::directory_declared();
            } else if larp_shader::emit::lowered_walks() && !c.shadow.owned() {
                // The title's builder stores by address in structures, which are the card's; any
                // other memory it writes it is given as a root view, declared there.
            } else {
                c.shadow.gpu_writes(list, start, len);
            }
        }
    }
    if first_read {
        list.keep(&m.directory.0);
        list.keep(&m.faults.0);
    }
    Some(Ready { directory: m.directory.2, faults: m.faults.2, base, by: (frame, m.handed, parts_shown) })
}

/// The directory's entries (copy number, offset) of `n` pages from `start`, brought up to date.
#[cfg(test)]
pub(crate) fn pages_for_test(start: u64, n: u64) -> Vec<(u16, u32)> {
    let mut guard = memory();
    let m = guard.get_or_insert_with(|| Memory::new().expect("the directory"));
    m.trees();
    let first = (start / PAGE) as usize;
    (first..first + n as usize)
        .map(|p| {
            // SAFETY: inside the directory's mapping.
            let offset = unsafe { m.directory.1.add(p * 2 + 1).read_volatile() };
            (m.copy_number(p as u64), offset)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A node of 128 bytes in the last page the directory gives a part lies in the part's view whole.
    #[test]
    fn a_node_at_the_end_of_a_parts_view_is_there_whole() {
        for len in [PAGE, 3840 << 20, PART_MOST, PART_MOST + PAGE, 16 << 30] {
            let (view, last) = (len.min(PART_MOST), u64::from(part_pages(len)) * PAGE - 64);
            assert!(last + 128 <= view || view == len, "{len:#x}");
            assert!(u64::from(part_pages(len)) * PAGE <= view);
        }
        assert_eq!(part_pages(3840 << 20), 61440);
    }

    /// A numbered copy another holder still has (the table that hands it
    /// out, a list that reads it) keeps its number however long ago it was
    /// named: its pages stay as shaders reach them.
    #[test]
    fn a_numbered_copy_another_holder_has_keeps_its_number() {
        for holders in [2, 3, 64] {
            assert!(!orphaned(holders, 0, 0), "{holders} holders, named this frame");
            assert!(!orphaned(holders, 0, IDLE_FRAMES), "{holders} holders, idle");
            assert!(!orphaned(holders, 0, u64::from(u32::MAX)), "{holders} holders, idle for a run");
        }
    }

    /// One only the table holds goes once nothing named it for
    /// [`IDLE_FRAMES`] frames, and not a frame earlier: the lists recorded
    /// while it was named have run by then.
    #[test]
    fn a_numbered_copy_only_the_table_holds_goes_once_idle() {
        let used = 100;
        for now in used..used + IDLE_FRAMES {
            assert!(!orphaned(1, used, now), "named in frame {used}, asked in frame {now}");
        }
        assert!(orphaned(1, used, used + IDLE_FRAMES));
        assert!(orphaned(1, used, used + 10 * IDLE_FRAMES));
        // Named in a frame after the one asked about (another thread moved
        // the frame on): not idle.
        assert!(!orphaned(1, used, used - 1));
    }

    /// Memory only the card has (the title's pool, where its structures' scratch memory lies) has no page in the
    /// directory, whatever a program asks; a stand-in reaches the very copy a root view of it binds.
    #[test]
    fn a_stand_in_reaches_memory_only_the_card_has() {
        let _alone = alone_for_test();
        let Some(host) = crate::host::host() else {
            assert!(std::env::var_os("LARP_WARP").is_none(), "LARP_WARP is set, and no software device was made");
            return;
        };
        const ROOM: usize = 1 << 20;
        let base = (0x9_0000_0000usize..0xF_0000_0000)
            .step_by(1 << 28)
            .find_map(|at| {
                use windows_sys::Win32::System::Memory::{MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
                // SAFETY: address space alone, where it is free, or none.
                let got = unsafe { VirtualAlloc(at as *const _, ROOM, MEM_RESERVE, PAGE_READWRITE) };
                (!got.is_null()).then_some(got as usize)
            })
            .expect("addresses below 64 GiB");
        let (kind, flags, protect) = crate::regions::POOL;
        crate::regions::reserved(base, ROOM, kind, flags, protect, false);
        let (at, len) = (base as u64 + 0x1_0100, 0x4_0000);
        crate::shadow::register(0x1234_5678, at, len);
        let list = host.new_list().unwrap();
        let bound = crate::shadow::find(at + 0x2_0040, 1).expect("what a root view binds");
        assert!(bound.owned());
        {
            let mut guard = memory();
            if guard.is_none() {
                *guard = Memory::new();
            }
            assert_eq!(guard.as_mut().unwrap().map(at + 0x2_0040), Err("memory only the card has"));
        }
        let stand = stand_in_with_views(&list, at, len).expect("a stand-in");
        assert_eq!(original(stand + 0x2_0040), at + 0x2_0040);
        let mut guard = memory();
        let m = guard.as_mut().unwrap();
        let n = m.copy_number((stand + 0x2_0040) / PAGE);
        assert!(n != 0 && Arc::ptr_eq(&m.copies[usize::from(n) - 1].as_ref().unwrap().shadow, &bound));
        drop(guard);
        // Another buffer of the pool over its end: a view there binds that one's copy.
        crate::shadow::register(0x1234_5679, at + len - 0x1000, 0x800);
        crate::shadow::register(0x1234_567A, at + len - 0x800, 0x800);
        assert!(stand_in_with_views(&list, at, len).is_err());
    }

    /// A window nothing names gives its number back, and is held by its own table alone; not one a list has a
    /// stand-in of, nor one a shader came to by a pointer.
    #[test]
    fn a_window_nothing_names_gives_its_number_back() {
        if crate::host::host().is_none() {
            assert!(std::env::var_os("LARP_WARP").is_none(), "LARP_WARP is set, and no software device was made");
            return;
        }
        let at = (0x9_0000_0000usize..0xF_0000_0000)
            .step_by(1 << 28)
            .find_map(|at| {
                use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
                // SAFETY: new memory at an address that is free, or none.
                let got = unsafe { VirtualAlloc(at as *const _, CELL as usize, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
                (!got.is_null()).then_some(got as u64)
            })
            .expect("addresses below 64 GiB");
        // (Of the test's own: other tests' lists are none of its.)
        static LISTS: Readers = Readers(Mutex::new(std::collections::BTreeMap::new()));
        let reads = |now: u64| {
            let mut list = None;
            Reading::note(&mut list, &LISTS, now);
            list
        };
        let mut m = Memory::new().expect("the directory");
        (m.now, m.stood) = (1000, STANDS / 2);
        let named_it = reads(m.now);
        m.map(at).expect("a copy");
        let copy = crate::shadow::find(at, 1).expect("the window");
        assert!(copy.window() && !copy.owned());
        m.now += WINDOW_FRAMES - 1;
        assert!(m.windows(&LISTS).is_empty());
        m.now += 1;
        let held = m.copies[0].as_ref().unwrap().held.clone();
        assert!(m.windows(&LISTS).is_empty() && m.copy_number(at / PAGE) != 0, "a list has a stand-in of it");
        drop(held);
        // A list that named it has not run: its pages stay.
        assert!(m.windows(&LISTS).is_empty() && m.copy_number(at / PAGE) != 0);
        drop(named_it);
        // One that reads by address now may have looked the page up: the number stays with the copy until it has run.
        let looked = reads(m.now);
        assert!(m.windows(&LISTS).is_empty() && m.copy_number(at / PAGE) == 0);
        assert!(m.copies[0].is_some() && m.free.is_empty());
        // Named meanwhile, it is there again, with the same number.
        let id = m.handed;
        m.now += 1;
        m.map(at).expect("the same copy");
        assert!(m.copy_number(at / PAGE) == 1 && m.handed == id + 1 && Arc::ptr_eq(&m.copies[0].as_ref().unwrap().shadow, &copy));
        m.now += WINDOW_FRAMES;
        // (That list may have named it too.)
        assert!(m.windows(&LISTS).is_empty() && m.copy_number(at / PAGE) != 0);
        drop(looked);
        let looked = reads(m.now);
        assert!(m.windows(&LISTS).is_empty() && m.copy_number(at / PAGE) == 0);
        // No number to spare: not that one, on its way out.
        while m.copies.len() < COPIES as usize {
            m.copies.push(None);
        }
        assert!(m.number().is_none() && m.copies[0].is_some());
        m.now += 1;
        let later = reads(m.now);
        assert!(m.windows(&LISTS).is_empty());
        drop(looked);
        let (gone, handed) = (m.windows(&LISTS), m.handed);
        drop(later);
        assert!(gone.len() == 1 && Arc::ptr_eq(&gone[0], &copy) && m.copy_number(at / PAGE) == 0);
        drop(gone);
        // (Its table's, and this one.)
        assert_eq!(Arc::strong_count(&copy), 2);
        // Come to by a pointer: there again, and it stays.
        // SAFETY: inside the faults' mapping.
        unsafe { m.faults.1.add(1).write_volatile((at / PAGE) as u32) };
        m.take_faults();
        assert!(m.copy_number(at / PAGE) != 0 && m.handed == handed + 1);
        m.now += 10 * WINDOW_FRAMES;
        assert!(m.windows(&LISTS).is_empty() && m.copy_number(at / PAGE) != 0);
        // Past the directory's end is no page.
        // SAFETY: as above.
        unsafe { m.faults.1.add(1).write_volatile(u32::MAX) };
        m.take_faults();
        assert_eq!(m.copy_number(u64::from(MEMORY_PAGES) - 1), 0);
    }

    /// Pages are given out in turn, never ones a list has or one let go of just now, and none if there are none.
    #[test]
    fn stand_ins_pages_are_free_ones() {
        use std::sync::atomic::AtomicU64;
        let pages: Vec<AtomicU64> = (0..16).map(|_| AtomicU64::new(0)).collect();
        let set = |r: std::ops::Range<usize>, v: u64| pages[r].iter().for_each(|p| p.store(v, std::sync::atomic::Ordering::Relaxed));
        assert_eq!(free_run(&pages, 0, 4, 100), Some(0));
        assert_eq!(free_run(&pages, 14, 4, 100), Some(0)); // never over the end
        set(0..6, TAKEN);
        assert_eq!(free_run(&pages, 0, 4, 100), Some(6));
        assert_eq!(free_run(&pages, 14, 4, 100), Some(6));
        set(8..9, 101 - IDLE_FRAMES + 1); // let go one frame too late to be free
        assert_eq!(free_run(&pages, 0, 4, 100), Some(9));
        assert_eq!(free_run(&pages, 0, 4, 101), Some(6));
        assert_eq!(free_run(&pages, 0, 8, 100), None);
        set(0..16, TAKEN);
        assert_eq!(free_run(&pages, 3, 1, u64::MAX / 2), None);
        assert_eq!(free_run(&pages, 0, 17, 100), None);
    }

    /// A copy with a stand-in in a list keeps its number, and the pages stay the list's, until the list is cleared.
    #[test]
    fn a_lists_stand_in_holds_its_pages_and_its_copys_number() {
        let _alone = alone_for_test();
        let held = Arc::new(Held::default());
        let (place, pages) = (STANDS - 40, 3);
        let stood = Stood::new(place, pages, &held);
        let page = |k: u64| STAND_PAGES[(place + k) as usize].load(std::sync::atomic::Ordering::Relaxed);
        assert!((0..3).all(|k| page(k) == TAKEN));
        assert_eq!(Arc::strong_count(&held), 2);
        drop(stood);
        let end = held.0.load(std::sync::atomic::Ordering::Relaxed);
        assert!(end > 0 && Arc::strong_count(&held) == 1 && (0..3).all(|k| page(k) == end));
        assert!(!over(end, end - 1) && !over(end, end + IDLE_FRAMES - 2) && over(end, end + IDLE_FRAMES - 1));
    }

    /// A range that begins and ends inside pages, and goes over a page's end, is reached byte for
    /// byte through its stand-in, as is what lies just ahead of it; the title's address is told back.
    #[test]
    fn a_stand_in_reaches_its_range_byte_for_byte() {
        let _alone = alone_for_test();
        let Some(host) = crate::host::host() else {
            assert!(std::env::var_os("LARP_WARP").is_none(), "LARP_WARP is set, and no software device was made");
            return;
        };
        let base = (0x9_0000_0000usize..0xF_0000_0000)
            .step_by(1 << 28)
            .find_map(|at| {
                use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
                // SAFETY: new memory at an address that is free, or none.
                let got = unsafe { VirtualAlloc(at as *const _, CELL as usize, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
                (!got.is_null()).then_some(got as u64)
            })
            .expect("memory below 64 GiB");
        let list = host.new_list().unwrap();
        for (at, len) in [(base + 0x2_FF44, 0x300u64), (base + 0x1_0000, 12), (base + 0x5_0104, 0x2_0000)] {
            let stand = stand_in(&list, at, len).expect("a stand-in");
            assert_ne!(stand, at);
            assert_eq!((stand & 0xFF, original(at)), (at & 0xFF, at));
            let copy = crate::shadow::find(at, len).expect("its copy");
            let mut guard = memory();
            let m = guard.as_mut().unwrap();
            for d in [-128i64, -32, 0, 1, len as i64 / 2, len as i64 - 1] {
                let (a, s) = (at.wrapping_add_signed(d), stand.wrapping_add_signed(d));
                assert_eq!(original(s), a, "{d} bytes on");
                let n = m.copy_number(s / PAGE);
                assert_ne!(n, 0, "{d} bytes on: a page without a copy");
                let c = m.copies[usize::from(n) - 1].as_ref().unwrap();
                // SAFETY: inside the directory's mapping.
                let offset = unsafe { m.directory.1.add((s / PAGE) as usize * 2 + 1).read_volatile() };
                assert!(Arc::ptr_eq(&c.shadow, &copy));
                assert_eq!(c.span().0 + u64::from(offset) + s % PAGE, a, "{d} bytes on");
            }
        }
        assert_eq!(original(base), base);
    }
}
