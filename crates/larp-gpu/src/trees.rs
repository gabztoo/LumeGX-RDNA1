//! The memory of the title's own ray-tracing structures, on the card (`LARP_RT_LOWERED=1`: the
//! title's builder, trace and light programs run, `larp_shader::emit::lowered_walks`).
//!
//! The structures belong to the card, as on the console: its programs build, unpack and walk
//! them, and the title's processor code reads one word of them. So no byte of a structure is
//! brought up to date from title memory, kept before a submission, compared or copied back.
//!
//! **Where they lie.** In two places of title memory, each with one reserved buffer of the same
//! extent here ([`Space`]): streamed memory (`crate::pager`), in which the title ships packed
//! structures and unpacks each in place, and the write-combined heap, from which the title's two
//! functions for structure memory take the arena and each top level. An address keeps its
//! distance from the start in both, so a page that a structure only begins or ends in is there
//! whole for programs that go by address (`crate::memory`). Only what a structure lies in has
//! memory on the card.
//!
//! **What goes up.** A packed structure, once, whole, when the title has it unpacked: its size is
//! in its header. Nothing of the arena or a top level: the card makes those.
//!
//! **What comes back.** The header's first word of a structure unpacked in place. The title looks
//! at its mark for "packed" in its own memory before it asks for an unpacking; left standing, it
//! asks again, and unpacking what is unpacked makes garbage. Until the word has landed an ask for
//! the same structure is left out here.
//!
//! And a new structure's size ([`size_asked`]): the title has the builder store it in a slot,
//! copies the slot to the structure's own read-back buffer, and two frames later takes memory of
//! what it reads there, without a look whether it has come. What it would read too early is
//! another structure's size, and the copy into the memory it took would go over the neighbours.
//! So the most the structure can take is there from the title's copy on, and the card's own
//! number after it.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering, Ordering::Relaxed};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;

use crate::host::{Host, HostList};
use crate::shadow::Shadow;
use crate::sparse::{Class, Span, Sparse};

/// A page of the directory of title memory by address, and a chunk of a [`Space`].
const PAGE: u64 = 1 << 16;
/// The largest packed structure taken for one.
const LARGEST: u64 = 64 << 20;
/// Bytes of a build's description (`D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC`), and
/// where its source is.
const DESC: usize = 48;
const SOURCE: usize = 32;
/// Headers one read-back buffer holds.
const HEADERS: usize = 4096;
/// How often a structure that came back packed, or whose word did not come, is asked for again.
const RETRIES: u32 = 8;

/// A part of title memory structures lie in, and its buffer on the card.
struct Space {
    start: u64,
    end: u64,
    sparse: Arc<Sparse>,
    copy: Arc<Shadow>,
}

/// Memory of structures: a packed one's own, or a block the title took for others.
struct Held {
    end: u64,
    /// Which hold of its address this is.
    id: u64,
    /// The title's memory of its header, while the word is not back.
    header: Option<usize>,
    span: Option<Span>,
    /// The frame the title gave it back to its arena in ([`Room`]).
    freed: Option<u64>,
}

/// The block of the title's structure arena (250 MB). The title's allocator hands out ranges of it, and only those have
/// memory on the card: from the first structure put there ([`taken`]) until [`GRACE`] frames after the title's free.
struct Room {
    start: u64,
    end: u64,
    /// Held as one block: a structure went to a place the allocator does not know.
    whole: bool,
}

static ROOMS: Mutex<Vec<Room>> = Mutex::new(Vec::new());
/// Ranges of an arena the title gave back: the frame, and where.
static FREED: Mutex<VecDeque<(u64, u64)>> = Mutex::new(VecDeque::new());

/// The least size of a block taken for the arena's: the others are one top level each, 2 MB at most.
const ROOM: u64 = 64 << 20;
/// How many frames a range given back stays: lists recorded before the free still read it, the copy into a compacted
/// structure among them.
const GRACE: u64 = 120;

fn rooms() -> std::sync::MutexGuard<'static, Vec<Room>> {
    ROOMS.lock().unwrap_or_else(|e| e.into_inner())
}

/// `LARP_TREE_ARENA` (on; 0: the arena's block has memory on the card whole, as before).
fn by_range() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !std::env::var("LARP_TREE_ARENA").is_ok_and(|v| v.trim() == "0"))
}

struct Table {
    spaces: Vec<Space>,
    /// By start; they do not overlap.
    held: BTreeMap<u64, Held>,
    next: u64,
}

static TABLE: RwLock<Table> = RwLock::new(Table { spaces: Vec::new(), held: BTreeMap::new(), next: 1 });
/// The least start and the greatest end ever held: one look for every other address.
static REACH: [AtomicU64; 2] = [AtomicU64::new(u64::MAX), AtomicU64::new(0)];
/// Pages whose answer changed since the directory last looked, and what is let go once it has.
static CHANGED: Mutex<(BTreeSet<u64>, Vec<Held>)> = Mutex::new((BTreeSet::new(), Vec::new()));

/// How often what is held changed: answers of [`end_at`] and [`copy_at`] stand while it is the same. (Counted with the table
/// locked for the change, so an answer asked for after it was read is no older than it.)
static HELD_CHANGES: AtomicU64 = AtomicU64::new(0);
/// How many [`parts`] there are, and whether [`CHANGED`] holds anything.
static SPACES: AtomicU64 = AtomicU64::new(0);
static WAITING: AtomicBool = AtomicBool::new(false);

pub(crate) fn held_changes() -> u64 {
    HELD_CHANGES.load(Ordering::Acquire)
}

pub(crate) fn part_count() -> u64 {
    SPACES.load(Ordering::Acquire)
}

/// Whether pages changed that the directory does not show yet ([`changed_pages`]).
pub(crate) fn pages_wait() -> bool {
    WAITING.load(Ordering::Acquire)
}

/// The directory shows what [`changed_pages`] gave, and what it handed out for that is told.
pub(crate) fn pages_shown() {
    if pages_wait() {
        let c = changes();
        WAITING.store(!(c.0.is_empty() && c.1.is_empty()), Ordering::Release);
    }
}

fn table() -> std::sync::RwLockReadGuard<'static, Table> {
    TABLE.read().unwrap_or_else(|e| e.into_inner())
}

fn table_mut() -> std::sync::RwLockWriteGuard<'static, Table> {
    TABLE.write().unwrap_or_else(|e| e.into_inner())
}

fn changes() -> std::sync::MutexGuard<'static, (BTreeSet<u64>, Vec<Held>)> {
    CHANGED.lock().unwrap_or_else(|e| e.into_inner())
}

fn within_reach(from: u64, to: u64) -> bool {
    REACH[0].load(Ordering::Acquire) < to && from < REACH[1].load(Ordering::Acquire)
}

impl Table {
    fn at(&self, address: u64) -> Option<&Held> {
        self.held.range(..=address).next_back().map(|(_, h)| h).filter(|h| address < h.end)
    }

    fn space(&self, address: u64) -> Option<&Space> {
        self.spaces.iter().find(|s| s.start <= address && address < s.end)
    }

    /// The starts of what shares a byte with `[from, to)`.
    fn meeting(&self, from: u64, to: u64) -> Vec<u64> {
        let first = self.held.range(..=from).next_back().filter(|(_, h)| from < h.end).map(|(&s, _)| s);
        first.into_iter().chain(self.held.range(from + 1..to.max(from + 1)).map(|(&s, _)| s)).collect()
    }
}

/// The parts of title memory structures lie in, in the order they came; each stays.
pub(crate) fn parts() -> Vec<Arc<Shadow>> {
    table().spaces.iter().map(|s| s.copy.clone()).collect()
}

/// The copy of the structures' memory that holds `address`; none where no structure lies.
pub(crate) fn copy_at(address: u64) -> Option<Arc<Shadow>> {
    if !within_reach(address, address.saturating_add(1)) {
        return None;
    }
    let t = table();
    t.at(address)?;
    t.space(address).map(|s| s.copy.clone())
}

/// The end of the structure, or of the block, that `address` lies in: a view of it goes no further.
pub(crate) fn end_at(address: u64) -> Option<u64> {
    if !within_reach(address, address.saturating_add(1)) {
        return None;
    }
    table().at(address).map(|h| h.end)
}

/// The copy for the 64 KiB from `page`, if a structure has a byte in them.
pub(crate) fn copy_of_page(page: u64) -> Option<Arc<Shadow>> {
    if !within_reach(page, page + PAGE) {
        return None;
    }
    let t = table();
    let start = *t.held.range(..page + PAGE).next_back().filter(|(_, h)| page < h.end)?.0;
    t.space(start).map(|s| s.copy.clone())
}

/// The pages whose answer changed since the last call, for the directory. What was given back
/// goes with the submissions in flight: call it, and set those pages, under the directory's lock.
pub(crate) fn changed_pages(mut set: impl FnMut(u64)) {
    let (pages, gone) = {
        let mut c = changes();
        if c.0.is_empty() && c.1.is_empty() {
            return;
        }
        (std::mem::take(&mut c.0), std::mem::take(&mut c.1))
    };
    for page in pages {
        set(page * PAGE);
    }
    let spans: Vec<Span> = gone.into_iter().filter_map(|h| h.span).collect();
    if !spans.is_empty() {
        crate::host::retire(spans);
    }
}

/// Called with [`TABLE`] and [`CHANGED`] locked, for what came into the table or left it.
fn note_pages(c: &mut BTreeSet<u64>, start: u64, end: u64) {
    HELD_CHANGES.fetch_add(1, Ordering::AcqRel);
    WAITING.store(true, Ordering::Release);
    c.extend(start / PAGE..=(end - 1) / PAGE);
}

/// The space `[at, at + len)` lies in, made at its first use.
fn space(at: u64, len: u64) -> Option<(u64, Arc<Sparse>)> {
    let end = at.checked_add(len)?;
    let of = |t: &Table| {
        t.spaces.iter().find(|s| s.start <= at && end <= s.end).map(|s| (s.start, s.sparse.clone()))
    };
    if let Some(found) = of(&table()) {
        return Some(found);
    }
    // Made under a lock of its own: one for each part, whoever asks first.
    static MAKING: Mutex<()> = Mutex::new(());
    let _making = MAKING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(found) = of(&table()) {
        return Some(found);
    }
    let (start, stop) = crate::pager::arena_around(at as usize).or_else(|| crate::regions::wc_heap_around(at as usize))?;
    let (start, stop) = (start as u64 & !(PAGE - 1), (stop as u64).next_multiple_of(PAGE));
    if end > stop {
        return None;
    }
    new_space(start, stop)
}

/// The buffer on the card for title memory `[start, stop)`, whole pages.
fn new_space(start: u64, stop: u64) -> Option<(u64, Arc<Sparse>)> {
    // Of the pieces' class: written from the copy queue, whose copies wait for that class's
    // mappings, and nothing without memory is read as anything but zeros.
    let Some(sparse) = Sparse::new(stop - start, PAGE, D3D12_RESOURCE_STATE_COMMON, Class::Geometry) else {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::error!("the title's ray structures: no reserved buffer for their memory; they are not on the card"));
        return None;
    };
    let copy = Arc::new(Shadow::pieces(sparse.resource().clone(), start, stop - start));
    crate::host::name(sparse.resource(), || format!("the title's ray structures, {start:#x}+{:#x}", stop - start));
    tracing::info!(
        start = format_args!("{start:#x}"),
        mb = (stop - start) >> 20,
        "the title's ray structures: a part of title memory they lie in has its buffer on the card"
    );
    table_mut().spaces.push(Space { start, end: stop, sparse: sparse.clone(), copy });
    SPACES.fetch_add(1, Ordering::AcqRel);
    Some((start, sparse))
}

/// Gives `[start, start + len)` memory on the card, as structures' from now on; what was held
/// there before goes. Its id; none where there is no memory for it.
fn hold(start: u64, len: u64, header: Option<usize>) -> Option<u64> {
    let (base, sparse) = space(start, len)?;
    let span = sparse.span(start - base, len)?;
    let end = start + len;
    let mut t = table_mut();
    let over = t.meeting(start, end);
    let gone: Vec<(u64, Held)> = over.into_iter().filter_map(|s| t.held.remove(&s).map(|h| (s, h))).collect();
    let id = t.next;
    t.next += 1;
    t.held.insert(start, Held { end, id, header, span: Some(span), freed: None });
    REACH[0].fetch_min(start, Ordering::AcqRel);
    REACH[1].fetch_max(end, Ordering::AcqRel);
    let mut c = changes();
    for (s, h) in gone {
        note_pages(&mut c.0, s, h.end);
        c.1.push(h);
    }
    note_pages(&mut c.0, start, end);
    drop(c);
    drop(t);
    crate::descriptor::stage::changed(start, end);
    Some(id)
}

/// [`hold`] and [`let_go`] in `[start, stop)`, whose buffer [`new_space`] makes at the first call.
#[cfg(test)]
pub(crate) fn hold_for_test((start, stop): (u64, u64), at: u64, len: Option<u64>) {
    if table().space(start).is_none() {
        new_space(start, stop).expect("a reserved buffer");
    }
    match len {
        Some(len) => assert!(hold(at, len, None).is_some()),
        None => let_go(at, at + 1),
    }
}

/// Whether `[at, at + len)` lies in one block the title took for structures: its memory is there.
fn in_a_block(at: u64, len: u64) -> bool {
    table().at(at).is_some_and(|h| h.header.is_none() && at + len <= h.end)
}

/// What shares a byte with `[from, to)` is no structure's memory any more.
fn let_go(from: u64, to: u64) {
    if !within_reach(from, to) {
        return;
    }
    let mut gone = Vec::new();
    {
        let mut t = table_mut();
        for s in t.meeting(from, to) {
            if let Some(h) = t.held.remove(&s) {
                gone.push((s, h.end));
                let mut c = changes();
                note_pages(&mut c.0, s, h.end);
                c.1.push(h);
            }
        }
    }
    add(GONE, gone.len() as u64);
    for (s, e) in gone {
        crate::descriptor::stage::changed(s, e);
    }
}

/// The word of the structure held at `start` as `id` does not come: it is held no more, so that
/// the title's next ask sends it up again ([`RETRIES`] times). A later hold there stays.
fn ask_again(start: u64, id: u64) {
    static TRIES: Mutex<BTreeMap<u64, u32>> = Mutex::new(BTreeMap::new());
    if table().held.get(&start).is_none_or(|h| h.id != id) {
        return;
    }
    let mut tries = TRIES.lock().unwrap_or_else(|e| e.into_inner());
    let n = tries.entry(start).or_default();
    if *n >= RETRIES {
        return;
    }
    *n += 1;
    drop(tries);
    let mut t = table_mut();
    if t.held.get(&start).is_none_or(|h| h.id != id) {
        return;
    }
    let Some(h) = t.held.remove(&start) else { return };
    let end = h.end;
    let mut c = changes();
    note_pages(&mut c.0, start, end);
    c.1.push(h);
    drop(c);
    drop(t);
    add(GONE, 1);
    crate::descriptor::stage::changed(start, end);
}

/// The most each structure can take whose size the title has the builder store ([`size_asked`]),
/// by the title's list and the slot, in the order asked, until the title's copy of the slot in
/// that list. The title numbers the slots from 0 in every call, so other lists' of the same number
/// are other structures'; and a list's calls may run on another thread than the builder's.
static SIZES: Mutex<BTreeMap<(usize, u64), VecDeque<u64>>> = Mutex::new(BTreeMap::new());

/// Sizes one slot of one list waits with at most; a copy that never came leaves no more.
const SIZES_WAITING: usize = 8;

/// The title has the builder store in `list` the size of a structure it builds at `slot`; `most`:
/// what the builder said such a structure can take.
pub(crate) fn size_asked(list: usize, slot: u64, most: u64) {
    add(SIZES_ASKED, 1);
    let mut sizes = SIZES.lock().unwrap_or_else(|e| e.into_inner());
    let waiting = sizes.entry((list, slot)).or_default();
    if waiting.len() == SIZES_WAITING {
        waiting.pop_front();
    }
    waiting.push_back(most);
}

/// The title copies `len` bytes from `from` to `to` in `list`: where that is a structure's size,
/// the most it can be is at `to` until the card's copy, which goes on, has landed.
pub(crate) fn size_copied(list: usize, to: usize, from: usize, len: u64) {
    if len != 8 {
        return;
    }
    let most = {
        let mut sizes = SIZES.lock().unwrap_or_else(|e| e.into_inner());
        let key = (list, from as u64);
        let Some(waiting) = sizes.get_mut(&key) else { return };
        // (The most of those waiting: too much is safe where the order was lost, too little is not.)
        let most = waiting.iter().copied().max();
        waiting.pop_front();
        if waiting.is_empty() {
            sizes.remove(&key);
        }
        most
    };
    let Some(most) = most else { return };
    let bytes = most.to_le_bytes();
    crate::watch::our_write(to, bytes.len(), || crate::host::write_mapped(to as *mut u8, bytes.as_ptr(), bytes.len()));
    add(SIZES_GIVEN, 1);
}

/// Streamed memory `[at, at + len)` goes back to its allocator (`crate::pager`), with the
/// structures shipped in it. Under the allocator's lock.
pub(crate) fn released(at: usize, len: usize) {
    if len != 0 {
        let_go(at as u64, at as u64 + len as u64);
    }
}

/// The title took the block `[at, at + size)` for structures.
pub(crate) fn block(at: u64, size: u64) {
    if at == 0 || size == 0 {
        return;
    }
    if size >= ROOM && by_range() && space(at, size).is_some() {
        rooms().push(Room { start: at, end: at + size, whole: false });
        add(BLOCKS, 1);
        add(BLOCK_BYTES, size);
        tracing::info!(
            at = format_args!("{at:#x}"),
            size,
            "the title's ray structures: their arena; what the title puts there has memory on the card, the rest none (LARP_TREE_ARENA)"
        );
        return;
    }
    if hold(at, size, None).is_some() {
        add(BLOCKS, 1);
        add(BLOCK_BYTES, size);
        tracing::info!(at = format_args!("{at:#x}"), size, "the title's ray structures: a block of their memory is the card's");
    } else {
        add(REFUSED, 1);
        tracing::error!(at = format_args!("{at:#x}"), size, "the title's ray structures: no memory on the card for a block of theirs");
    }
}

/// A structure of the title's goes to `at` (`new`: built or copied there, not updated): where that is in its arena, the
/// range its allocator gave it (`handed`: the size, 0 for none) has memory on the card from now on. Takes a lock of the
/// title's: with none of the layer's held.
pub(crate) fn taken(at: u64, new: bool, handed: impl FnOnce(u64) -> u64) {
    let Some((start, end)) = rooms().iter().find(|r| r.start <= at && at < r.end && !r.whole).map(|r| (r.start, r.end)) else {
        return;
    };
    // (Looked at and taken back from [`sweep`] under one lock.)
    let there = |len: Option<u64>| {
        let mut t = table_mut();
        let Some(h) = t.held.get_mut(&at).filter(|h| len.is_none_or(|len| h.end == at + len)) else { return false };
        h.freed = None;
        true
    };
    if !new && there(None) {
        return;
    }
    let len = handed(at);
    if len == 0 || at + len > end {
        if hold(start, end - start, None).is_some() {
            rooms().iter_mut().filter(|r| r.start == start).for_each(|r| r.whole = true);
        } else {
            add(REFUSED, 1);
        }
        tracing::warn!(
            at = format_args!("{at:#x}"),
            len,
            "the title's ray structures: one goes to a place of the arena its allocator does not know; the arena is held whole"
        );
        return;
    }
    if there(Some(len)) || hold(at, len, None).is_some() {
        return;
    }
    let n = add(REFUSED, 1);
    if n < 8 {
        tracing::error!(at = format_args!("{at:#x}"), len, "the title's ray structures: no memory on the card for a new one");
    }
}

/// `at` lies in an arena that is held by its ranges: the one there, if any, goes [`GRACE`] frames after `frame`.
fn freed_in_room(at: u64, frame: u64) -> bool {
    if !rooms().iter().any(|r| r.start <= at && at < r.end && !r.whole) {
        return false;
    }
    if let Some(h) = table_mut().held.get_mut(&at) {
        h.freed = Some(frame);
        FREED.lock().unwrap_or_else(|e| e.into_inner()).push_back((frame, at));
    }
    true
}

/// Lets go what the title gave back [`GRACE`] frames before `now` and has not taken again.
fn sweep(now: u64) {
    loop {
        let (frame, at) = {
            let mut freed = FREED.lock().unwrap_or_else(|e| e.into_inner());
            if freed.front().is_none_or(|(frame, _)| frame + GRACE > now) {
                return;
            }
            freed.pop_front().expect("looked at")
        };
        // That very one, looked at and taken out under one lock: what lies there by now may be another's.
        let end = {
            let mut t = table_mut();
            let Some(h) = t.held.get(&at).is_some_and(|h| h.freed == Some(frame)).then(|| t.held.remove(&at)).flatten() else {
                continue;
            };
            let end = h.end;
            let mut c = changes();
            note_pages(&mut c.0, at, end);
            c.1.push(h);
            end
        };
        add(GONE, 1);
        crate::descriptor::stage::changed(at, end);
    }
}

/// The title gives structure memory back at `at`: a range its arena handed out stays the arena's where that is held whole.
pub(crate) fn freed(at: u64) {
    if at == 0 {
        return;
    }
    let ranged = crate::bvh::in_arena(at) && crate::bvh::handed_out(at) != 0;
    if ranged {
        freed_in_room(at, crate::frame::current());
        return;
    }
    // (The arena's own block, at the title's end.)
    let room = {
        let mut rooms = rooms();
        rooms.iter().position(|r| r.start == at).map(|i| rooms.swap_remove(i))
    };
    if let Some(room) = room {
        let_go(room.start, room.end);
        return;
    }
    let block = table().held.get(&at).map(|h| h.end);
    if let Some(end) = block {
        let_go(at, end);
    }
}

/// The bytes a packed structure takes unpacked, by its header's first two words: the version (6)
/// with the marks of a bottom level and of a packed one, and the number of its last 64 bytes.
fn packed_len(header: [u32; 2]) -> Option<u64> {
    let len = (u64::from(header[1]) + 1) * 64;
    (header[0] & 0xFFFF == 6 && header[0] >> 16 & 0x8100 == 0x8100 && header[1] != 0 && len <= LARGEST).then_some(len)
}

/// Whether a header's first word is that of an unpacked structure.
fn unpacked(word: u32) -> bool {
    word & 0xFFFF == 6 && word >> 24 & 1 == 0
}

fn read<const N: usize>(at: usize) -> Option<[u8; N]> {
    let mut bytes = [0u8; N];
    (at != 0 && crate::host::read_into(at as *const u8, &mut bytes)).then_some(bytes)
}

fn word(bytes: &[u8], at: usize) -> u64 {
    bytes[at..at + 8].iter().rev().fold(0, |v, &b| v << 8 | u64::from(b))
}

/// The unpackings the card is to make now.
#[derive(Default)]
struct Asked {
    /// Their descriptions, and where their headers are, as the builder's call takes them.
    descs: Vec<[u64; DESC / 8]>,
    headers: Vec<u64>,
    /// Those unpacked in place, by start and id: their headers come back.
    back: Vec<(u64, u64)>,
}

/// Of the `count` unpackings the title asks for (`descs`, and `headers`, where each one's header is
/// in its own memory), those the card is to make now; their bytes go up ahead of the next
/// submission.
fn sent_up(count: u32, descs: *const u8, headers: *const u64) -> Asked {
    let mut asked = Asked::default();
    for i in 0..count.min(4096) as usize {
        let (Some(desc), Some(header)) = (read::<DESC>(descs as usize + i * DESC), read::<8>(headers as usize + i * 8)) else {
            add(UNREADABLE, 1);
            continue;
        };
        let (dest, source, header) = (word(&desc, 0), word(&desc, SOURCE), word(&header, 0) as usize);
        let len = read::<8>(header).map(|h| word(&h, 0)).and_then(|h| packed_len([h as u32, (h >> 32) as u32]));
        let Some(len) = len else {
            add(NOT_PACKED, 1);
            continue;
        };
        let in_place = dest == source;
        // On its way to being unpacked: its bytes are the card's by now.
        if in_place && table().held.get(&source).is_some_and(|h| h.header == Some(header) && h.end == source + len) {
            add(AGAIN, 1);
            continue;
        }
        let up = hold(source, len, in_place.then_some(header)).filter(|_| {
            let place = {
                let t = table();
                t.space(source).map(|s| (s.copy.buffer.clone(), source - s.start))
            };
            place.is_some_and(|(buffer, at)| crate::pieces::raise(&buffer, at, header, len as usize))
        });
        let ready = up.filter(|_| in_place || in_a_block(dest, len) || hold(dest, len, None).is_some());
        let Some(id) = ready else {
            // Not asked of the card: the title's mark stands, and it asks again.
            let_go(source, source + len);
            add(REFUSED, 1);
            continue;
        };
        add(SENT, 1);
        add(SENT_BYTES, len);
        if in_place {
            asked.back.push((source, id));
        }
        asked.descs.push(std::array::from_fn(|k| word(&desc, k * 8)));
        asked.headers.push(header as u64);
    }
    asked
}

/// The title has `count` packed structures unpacked on `list`: `call`, the builder's own, is given
/// those the card is to unpack now ([`sent_up`]).
pub(crate) fn unpack(list: usize, count: u32, descs: *const u8, headers: *const u64, call: impl FnOnce(u32, *const u8, *const u64) -> i32) -> i32 {
    let Asked { descs, headers, back } = sent_up(count, descs, headers);
    if descs.is_empty() {
        return 0;
    }
    let answer = call(descs.len() as u32, descs.as_ptr().cast(), headers.as_ptr());
    if answer < 0 {
        add(CALL_FAILED, 1);
        tracing::error!(answer = format_args!("{answer:#x}"), trees = descs.len(), "the title's ray structures: the builder refused an unpacking");
    }
    let ids = back.clone();
    if crate::list::with_recording(list as crate::object::This, |l, _| l.note_trees(back)).is_none() {
        add(NO_LIST, 1);
        ids.into_iter().for_each(|(start, id)| ask_again(start, id));
    }
    answer
}

/// Header words copied behind a submission.
pub(crate) struct Back {
    buffer: ID3D12Resource,
    /// The structures by start and id, in the buffer's order.
    trees: Vec<(u64, u64)>,
    /// Not header words but whole structures ([`snap`]): start, end and place in the buffer.
    whole: Vec<(u64, u64, u64)>,
}

/// `LARP_TREES_SNAP=<folder>` (diagnostics, off): when a file `now` appears in the folder, all
/// memory held for structures is copied behind the next submission and written there as
/// `<submission>-<part>.bin`, with a `.tsv` of what lies where. For checking them outside the game.
fn snap(host: &Host, number: u64) -> Vec<Back> {
    /// Bytes of one read-back buffer, unless one structure alone is larger.
    const PART: u64 = 256 << 20;
    static FOLDER: OnceLock<Option<PathBuf>> = OnceLock::new();
    static LOOKED: Mutex<Option<Instant>> = Mutex::new(None);
    let Some(folder) = FOLDER.get_or_init(|| std::env::var_os("LARP_TREES_SNAP").map(PathBuf::from)) else {
        return Vec::new();
    };
    {
        let Ok(mut looked) = LOOKED.try_lock() else { return Vec::new() };
        if looked.is_some_and(|at| at.elapsed() < Duration::from_millis(250)) {
            return Vec::new();
        }
        *looked = Some(Instant::now());
    }
    if std::fs::remove_file(folder.join("now")).is_err() {
        return Vec::new();
    }
    let mut parts: Vec<(Vec<(u64, u64, u64)>, u64)> = Vec::new();
    for (&start, h) in &table().held {
        let len = h.end - start;
        if parts.last().is_none_or(|(_, used)| used + len > PART) {
            parts.push((Vec::new(), 0));
        }
        let (whole, used) = parts.last_mut().expect("just made");
        whole.push((start, h.end, *used));
        *used += len;
    }
    let mut backs = Vec::new();
    for (whole, used) in parts {
        // (A copy's place in the buffer is on 4 bytes: structures lie on 64, blocks on 256.)
        match host.read_back_buffer(crate::hostmem::Pool::ReadBack, used) {
            Some(buffer) => backs.push(Back { buffer, trees: Vec::new(), whole }),
            None => tracing::error!(bytes = used, "the title's ray structures: no memory for a part of the snapshot"),
        }
    }
    tracing::info!(number, parts = backs.len(), "the title's ray structures: a snapshot is taken behind this submission");
    backs
}

/// Writes one part of a snapshot, on a thread of its own.
fn write_snap(b: Back) {
    static PARTS: AtomicU64 = AtomicU64::new(0);
    let part = PARTS.fetch_add(1, Relaxed);
    let Some(folder) = std::env::var_os("LARP_TREES_SNAP").map(PathBuf::from) else { return };
    let frame = crate::frame::current();
    std::thread::spawn(move || {
        let bytes = b.whole.iter().map(|&(start, end, at)| at + end - start).max().unwrap_or(0) as usize;
        let mut data = std::ptr::null_mut();
        // SAFETY: our read-back buffer of that many bytes, written by the submission that has run.
        if unsafe { b.buffer.Map(0, Some(&D3D12_RANGE { Begin: 0, End: bytes }), Some(&mut data)) }.is_err() || data.is_null() {
            tracing::error!("the title's ray structures: a part of the snapshot cannot be read");
            return;
        }
        // SAFETY: mapped above; nothing writes it any more.
        let all = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), bytes) };
        let index: String = b.whole.iter().map(|(start, end, at)| format!("{start:#x}\t{end:#x}\t{at:#x}\n")).collect();
        let name = format!("f{frame}-p{part}");
        let done = std::fs::write(folder.join(format!("{name}.bin")), all)
            .and_then(|()| std::fs::write(folder.join(format!("{name}.tsv")), index));
        // SAFETY: mapped above; nothing written.
        unsafe { b.buffer.Unmap(0, Some(&D3D12_RANGE::default())) };
        tracing::info!(name, bytes, ok = done.is_ok(), "the title's ray structures: a part of the snapshot is written");
    });
}

/// The headers of the structures the lists of `runs` had unpacked, to be copied behind
/// submission `number`.
pub(crate) fn backs(host: &Host, runs: &[&HostList], number: u64) -> Vec<Back> {
    let mut backs = snap(host, number);
    let mut trees: Vec<(u64, u64)> = runs.iter().flat_map(|run| run.unpacked_trees()).collect();
    if trees.is_empty() {
        return backs;
    }
    {
        let t = table();
        trees.retain(|(start, id)| t.held.get(start).is_some_and(|h| h.id == *id));
    }
    for part in trees.chunks(HEADERS) {
        match read_back(host, number) {
            Some(buffer) => backs.push(Back { buffer, trees: part.to_vec(), whole: Vec::new() }),
            None => {
                add(NOT_MAPPED, part.len() as u64);
                part.iter().for_each(|&(start, id)| ask_again(start, id));
            }
        }
    }
    backs
}

/// A read-back buffer no submission in the air uses, noted as used by `number`.
fn read_back(host: &Host, number: u64) -> Option<ID3D12Resource> {
    static BUFFERS: Mutex<Vec<(ID3D12Resource, u64)>> = Mutex::new(Vec::new());
    let finished = crate::host::finished();
    let mut buffers = BUFFERS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(b) = buffers.iter_mut().find(|(_, used)| *used < number && *used <= finished) {
        b.1 = number;
        return Some(b.0.clone());
    }
    let buffer = host.read_back_buffer(crate::hostmem::Pool::ReadBack, (HEADERS * 4) as u64)?;
    crate::host::name(&buffer, || "the title's ray structures: header words".into());
    buffers.push((buffer.clone(), number));
    Some(buffer)
}

/// Records `backs` on `list`, behind what the submission's programs wrote.
pub(crate) fn record(list: &ID3D12GraphicsCommandList, backs: &[Back]) {
    if backs.is_empty() {
        return;
    }
    let t = table();
    // SAFETY: an open list; the structures' buffers are never released and the read-back buffer
    // is held by `backs`; each word lies in both.
    unsafe {
        list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() }]);
        for b in backs {
            for &(start, end, at) in &b.whole {
                if let Some(s) = t.space(start) {
                    list.CopyBufferRegion(&b.buffer, at, &s.copy.buffer, start - s.start, end - start);
                }
            }
            for (i, &(start, _)) in b.trees.iter().enumerate() {
                if let Some(s) = t.space(start) {
                    list.CopyBufferRegion(&b.buffer, i as u64 * 4, &s.copy.buffer, start - s.start, 4);
                }
            }
        }
    }
}

/// The submission `backs` went behind has run: each word goes into the title's memory, for its
/// next look at the mark.
pub(crate) fn land(backs: Vec<Back>) {
    for b in backs {
        if !b.whole.is_empty() {
            write_snap(b);
            continue;
        }
        let mut data = std::ptr::null_mut();
        let read = D3D12_RANGE { Begin: 0, End: b.trees.len() * 4 };
        // SAFETY: our read-back buffer, written by the submission that has run.
        if unsafe { b.buffer.Map(0, Some(&read), Some(&mut data)) }.is_err() || data.is_null() {
            add(NOT_MAPPED, b.trees.len() as u64);
            b.trees.iter().for_each(|&(start, id)| ask_again(start, id));
            continue;
        }
        for (i, &(start, id)) in b.trees.iter().enumerate() {
            // SAFETY: in the range mapped above.
            let word = unsafe { data.cast::<u32>().add(i).read_volatile() };
            // The table's lock is held over the write: the memory cannot be given back meanwhile.
            let mut t = table_mut();
            let Some(h) = t.held.get_mut(&start).filter(|h| h.id == id) else { continue };
            let Some(header) = h.header else { continue };
            if unpacked(word) {
                h.header = None;
                // (Not told to the guards, whose lock is not to be taken under this one: no copy here is
                // made of structures' title memory.)
                crate::host::write_mapped(header as *mut u8, (&raw const word).cast(), 4);
                add(UNPACKED, 1);
                continue;
            }
            drop(t);
            // The builder's programs did not run on it, or not as they should.
            let n = add(STILL_PACKED, 1);
            if n < 8 {
                tracing::error!(
                    at = format_args!("{start:#x}"),
                    word = format_args!("{word:#010x}"),
                    "the title's ray structures: one is still packed behind its unpacking"
                );
            }
            ask_again(start, id);
        }
        // SAFETY: mapped above; nothing written.
        unsafe { b.buffer.Unmap(0, Some(&D3D12_RANGE::default())) };
    }
}

// ----- Counts, since the start -----

const SENT: usize = 0;
const SENT_BYTES: usize = 1;
const UNPACKED: usize = 2;
const STILL_PACKED: usize = 3;
const AGAIN: usize = 4;
const NOT_PACKED: usize = 5;
const UNREADABLE: usize = 6;
const REFUSED: usize = 7;
const CALL_FAILED: usize = 8;
const NO_LIST: usize = 9;
const NOT_MAPPED: usize = 10;
const GONE: usize = 11;
const BLOCKS: usize = 12;
const BLOCK_BYTES: usize = 13;
const BUILDS: usize = 14;
const COPIES: usize = 15;
const STAGES: usize = 16;
const STAGES_LOST: usize = 17;
const MIRRORED_WRITES: usize = 18;
const MIRRORED_WRITE_BYTES: usize = 19;
const SIZES_ASKED: usize = 20;
const SIZES_GIVEN: usize = 21;
const STOOD: usize = 22;
const NOT_STOOD: usize = 23;
const N: usize = 24;

static EVER: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];

/// Adds `n` to count `i`: what it was before.
fn add(i: usize, n: u64) -> u64 {
    EVER[i].fetch_add(n, Relaxed)
}

/// The title has `count` structures built.
pub(crate) fn builds(count: u32) {
    add(BUILDS, u64::from(count));
}

/// Triangle data of an update or an unpacking has an address of its own (`crate::memory::stand_in`), or not.
pub(crate) fn stood(done: bool) {
    add(if done { STOOD } else { NOT_STOOD }, 1);
}

/// The title has a structure copied.
pub(crate) fn copied() {
    add(COPIES, 1);
}

/// A stage of the title's builder was dispatched; `ran`: on the card. `what`: its program.
pub(crate) fn stage(ran: bool, what: impl FnOnce() -> String) {
    if ran {
        add(STAGES, 1);
    } else if add(STAGES_LOST, 1) < 32 {
        tracing::error!(program = what(), "the title's ray structures: a stage of its builder could not run; what it makes is not whole");
    }
}

/// A root view of `bytes` that programs write is of title memory the processor has too: they
/// are kept before the submission and copied back behind it.
pub(crate) fn mirrored_write(bytes: u64) {
    add(MIRRORED_WRITES, 1);
    add(MIRRORED_WRITE_BYTES, bytes);
}

/// Once a frame: what was given back goes; and every ten seconds a line of what was done since the last.
pub(crate) fn line() {
    sweep(crate::frame::current());
    static LAST: Mutex<(Option<std::time::Instant>, [u64; N])> = Mutex::new((None, [0; N]));
    let Ok(mut last) = LAST.try_lock() else { return };
    let now = std::time::Instant::now();
    if last.0.is_some_and(|at| now - at < std::time::Duration::from_secs(10)) {
        return;
    }
    let ever: [u64; N] = std::array::from_fn(|i| EVER[i].load(Relaxed));
    let d: [u64; N] = std::array::from_fn(|i| ever[i] - last.1[i]);
    *last = (Some(now), ever);
    let arena = rooms().iter().find(|r| !r.whole).map_or((0, 0), |r| (r.start, r.end));
    let (held, waiting, bytes, (in_arena, arena_bytes)) = {
        let t = table();
        let sum = |(n, bytes), (s, h): (&u64, &Held)| (n + 1, bytes + h.end - s);
        (
            t.held.len(),
            t.held.values().filter(|h| h.header.is_some()).count(),
            t.held.iter().map(|(s, h)| h.end - s).sum::<u64>(),
            t.held.range(arena.0..arena.1).fold((0u64, 0u64), sum),
        )
    };
    tracing::info!(
        "the title's ray structures: {} sent up packed ({} KB), {} unpacked by the card ({} since the start), {} still packed \
         behind it, {} asked for again meanwhile; {} built or updated, {} copied; {} stages of its builder run, {} lost; {} sizes \
         asked, {} given; now {held} held ({} MB; {in_arena} of them, {} MB, in the arena), {waiting} waiting for their header; {} given back; not taken: {} not packed, {} unreadable, {} without memory, {} \
         calls refused, {} without a list, {} headers not read; {} views written of memory the processor has too ({} KB); \
         triangle data read by address: {} ranges with their own copy, {} by page",
        d[SENT],
        d[SENT_BYTES] >> 10,
        d[UNPACKED],
        ever[UNPACKED],
        d[STILL_PACKED],
        d[AGAIN],
        d[BUILDS],
        d[COPIES],
        d[STAGES],
        d[STAGES_LOST],
        d[SIZES_ASKED],
        d[SIZES_GIVEN],
        bytes >> 20,
        arena_bytes >> 20,
        d[GONE],
        d[NOT_PACKED],
        d[UNREADABLE],
        d[REFUSED],
        d[CALL_FAILED],
        d[NO_LIST],
        d[NOT_MAPPED],
        d[MIRRORED_WRITES],
        d[MIRRORED_WRITE_BYTES] >> 10,
        d[STOOD],
        d[NOT_STOOD],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A packed bottom level's header gives the bytes it takes unpacked; an unpacked one, a top
    /// level, another version and nonsense give none.
    #[test]
    fn a_packed_header_says_its_size() {
        assert_eq!(packed_len([0x8100_0006, 99]), Some(6400));
        assert_eq!(packed_len([0x8104_0006, 1]), Some(128));
        assert_eq!(packed_len([0x8002_0006, 99]), None);
        assert_eq!(packed_len([0x0100_0006, 99]), None);
        assert_eq!(packed_len([0x8100_0005, 99]), None);
        assert_eq!(packed_len([0x8100_0006, 0]), None);
        assert_eq!(packed_len([0x8100_0006, u32::MAX]), None);
        assert!(unpacked(0x8002_0006) && !unpacked(0x8100_0006) && !unpacked(0));
    }

    /// The table finds what holds an address and all that meets a range, at both edges.
    #[test]
    fn held_memory_is_found_by_address_and_by_range() {
        let mut t = Table { spaces: Vec::new(), held: BTreeMap::new(), next: 1 };
        assert!(t.at(5).is_none() && t.meeting(0, u64::MAX).is_empty());
        for (start, end) in [(0x1_0100, 0x1_0200), (0x1_0200, 0x3_0000)] {
            t.held.insert(start, Held { end, id: 1, header: None, span: None, freed: None });
        }
        assert_eq!(t.at(0x1_01FF).map(|h| h.end), Some(0x1_0200));
        assert_eq!(t.at(0x1_0200).map(|h| h.end), Some(0x3_0000));
        assert!(t.at(0x1_00FF).is_none() && t.at(0x3_0000).is_none());
        assert_eq!(t.meeting(0x1_0000, 0x2_0000), [0x1_0100, 0x1_0200]);
        assert_eq!(t.meeting(0x2_0000, 0x3_0000), [0x1_0200]);
        assert_eq!(t.meeting(0x1_0000, 0x1_0100), []);
        assert_eq!(t.meeting(0x3_0000, 0x4_0000), []);
    }

    /// A size goes with the copy of its slot on the thread that asked, once; another thread's of
    /// the same slot, another slot's and a copy of another length do not take it.
    #[test]
    fn a_size_is_given_to_its_own_copy_once() {
        let mut out = Box::new(7u64);
        let to = &raw mut *out as usize;
        // SAFETY: `out` lives to the end; written through its address.
        let now = || unsafe { std::ptr::read_volatile(to as *const u64) };
        size_asked(1, 0x1000, 4096);
        size_asked(2, 0x1000, 64);
        size_asked(1, 0x1008, 128);
        size_copied(1, to, 0x1000, 16);
        size_copied(3, to, 0x1000, 8);
        assert_eq!(now(), 7);
        // The copy runs on another thread than the builder's call.
        std::thread::spawn(move || size_copied(1, to, 0x1000, 8)).join().unwrap();
        assert_eq!(now(), 4096);
        size_copied(2, to, 0x1000, 8);
        assert_eq!(now(), 64);
        // SAFETY: as above.
        unsafe { std::ptr::write_volatile(to as *mut u64, 9) };
        size_copied(1, to, 0x1000, 8);
        assert_eq!(now(), 9);
    }

    /// Pages named are all those a range has a byte in.
    #[test]
    fn a_range_names_its_pages() {
        let mut pages = BTreeSet::new();
        note_pages(&mut pages, 0x1_FF00, 0x2_0000);
        assert_eq!(pages.iter().copied().collect::<Vec<_>>(), [1]);
        note_pages(&mut pages, 0x2_0000, 0x3_0001);
        assert_eq!(pages.into_iter().collect::<Vec<_>>(), [1, 2, 3]);
    }

    /// Of the arena only what the title's allocator handed out has memory: from a build on, over a free for as long as lists
    /// may read it, and for good if it is taken again meanwhile. An address the allocator does not know has it all held.
    #[test]
    #[ignore = "requires D3D12, no title (LARP_WARP=1: the software device)"]
    fn an_arena_has_memory_where_a_structure_was_put() {
        if crate::host::host().is_none() {
            assert!(std::env::var_os("LARP_WARP").is_none(), "LARP_WARP is set, and no software device was made");
            return;
        }
        let base = 0xE_0000_0000u64;
        let (_, sparse) = new_space(base, base + ROOM).expect("a reserved buffer");
        block(base, ROOM);
        let has = |at: u64| table().at(base + at).map(|h| h.end - base);
        assert!(has(0).is_none());
        let (a, b) = (0x100u64, 0x5_0000u64);
        taken(base + a, true, |_| 0x2_0000);
        taken(base + b, true, |_| 0x1_0000);
        assert_eq!((has(a), has(a + 0x1_FFFF), has(b)), (Some(a + 0x2_0000), Some(a + 0x2_0000), Some(b + 0x1_0000)));
        assert!(has(0).is_none() && has(a + 0x2_0000).is_none());
        taken(base + b, false, |_| panic!("an update asks nothing"));
        // Given back, both; one is taken again before its time, in the same size.
        assert!(freed_in_room(base + a, 10) && freed_in_room(base + b, 10));
        sweep(10 + GRACE - 1);
        assert!(has(a).is_some() && has(b).is_some());
        taken(base + b, true, |_| 0x1_0000);
        sweep(10 + GRACE);
        assert!(has(a).is_none() && has(b).is_some());
        // The free of one that is not there any more takes nothing of what lies there now.
        taken(base + a, true, |_| 0x2_0000);
        assert!(freed_in_room(base + a, 300));
        taken(base + a + 0x1_0000, true, |_| 0x8000);
        sweep(300 + GRACE);
        assert_eq!((has(a), has(a + 0x1_0000)), (None, Some(a + 0x1_8000)));
        // Taken again over the end of another: the other goes.
        taken(base + b - 0x100, true, |_| 0x8000);
        assert_eq!((has(b - 1), has(b + 0x7F00)), (Some(b + 0x7F00), None));
        taken(base + 0x9_0000, true, |_| 0);
        assert_eq!((has(0), has(ROOM - 1)), (Some(ROOM), Some(ROOM)));
        assert!(!freed_in_room(base + a, 20));
        rooms().clear();
        let_go(base, base + ROOM);
        drop(sparse);
    }

    /// Two packed structures that share a page, from the title's call to its next look at their
    /// marks: their bytes are on the card, at their addresses; the directory shows all their pages
    /// and no other; a second ask is left out while the first is on its way; the word the card made
    /// of the first one's header is in the title's memory, and the second, which nothing unpacked,
    /// is asked for again; and streamed memory given back is theirs no more.
    #[test]
    #[ignore = "requires D3D12, no title (LARP_WARP=1: the software device)"]
    fn packed_structures_go_up_once_and_their_headers_come_back() {
        let Some(host) = crate::host::host() else {
            assert!(std::env::var_os("LARP_WARP").is_none(), "LARP_WARP is set, and no software device was made");
            return;
        };
        const ROOM: usize = 16 * PAGE as usize;
        // Where the title's memory lies: below what the directory reaches.
        let base = (0x9_0000_0000usize..0xF_0000_0000)
            .step_by(1 << 28)
            .find_map(|at| {
                use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
                // SAFETY: new memory at an address that is free, or none.
                let got = unsafe { VirtualAlloc(at as *const _, ROOM, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
                (!got.is_null()).then_some(got as usize)
            })
            .expect("memory below 64 GiB");
        let put = |at: usize, bytes: &[u8]| {
            // SAFETY: inside the memory above.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), at as *mut u8, bytes.len()) }
        };
        let word_at = |at: usize| u32::from_le_bytes(read::<4>(at).expect("our own memory"));
        let (start, _) = new_space(base as u64, (base + ROOM) as u64).expect("a reserved buffer");
        assert_eq!(start, base as u64);
        let trees = [(base + 0x1_0100, 0x1_8000usize), (base + 0x2_8100, 0x4000)];
        for (k, &(at, len)) in trees.iter().enumerate() {
            let bytes: Vec<u8> = (0..len).map(|i| (i * 7 + i / 251 + k) as u8).collect();
            put(at, &bytes);
            put(at, &0x8100_0006u32.to_le_bytes());
            put(at + 4, &(len as u32 / 64 - 1).to_le_bytes());
        }
        let descs: Vec<[u64; DESC / 8]> = trees.iter().map(|&(at, _)| [at as u64, 1, 0, 0, at as u64, 0]).collect();
        let headers: Vec<u64> = trees.iter().map(|&(at, _)| at as u64).collect();
        let ask = || sent_up(2, descs.as_ptr().cast(), headers.as_ptr());

        let first = ask();
        assert_eq!((first.descs.len(), first.back.len()), (2, 2));
        assert_eq!(first.descs, descs);
        assert!(ask().descs.is_empty(), "asked for again before the first is back");
        for &(at, len) in &trees {
            assert_eq!(end_at(at as u64 + 5), Some((at + len) as u64));
        }
        assert!(copy_at(base as u64).is_none() && copy_at(base as u64 + 0x2_C100).is_none());

        let pages = |n: u64| crate::memory::pages_for_test(base as u64, n);
        let shown = pages(16);
        for (page, &(number, offset)) in shown.iter().enumerate() {
            let there = (1..=2).contains(&page);
            assert_eq!(number != 0, there, "page {page}");
            assert!(!there || offset as usize == page * PAGE as usize);
        }

        // SAFETY: plain creation on a live device.
        let queue: ID3D12CommandQueue = unsafe {
            host.device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
        }
        .expect("a queue");
        let run = |list: &HostList| {
            list.close();
            // SAFETY: a closed list; what it names lives through the wait.
            unsafe {
                let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
                queue.ExecuteCommandLists(&[Some(windows::core::Interface::cast(list.object()).unwrap())]);
                queue.Signal(&fence, 1).unwrap();
                let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
                while fence.GetCompletedValue() < 1 {
                    assert!(std::time::Instant::now() < until, "the list has not run");
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                host.device.GetDeviceRemovedReason().unwrap();
            }
        };
        let copy = copy_at(trees[0].0 as u64).expect("their copy");
        assert!(copy.owned());
        host.pieces_send(1);
        // The copy queue's own time: looked at until the bytes are there.
        let whole = 0x3_0000usize;
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let to = host.read_back_buffer(crate::hostmem::Pool::ReadBack, whole as u64).expect("a read-back buffer");
            let list = host.new_list().unwrap();
            // SAFETY: an open list; both live, of that many bytes.
            unsafe { list.list().CopyBufferRegion(&to, 0, &copy.buffer, 0, whole as u64) };
            run(&list);
            let mut data = std::ptr::null_mut();
            // SAFETY: a read-back buffer the card is done with.
            let bytes = unsafe {
                to.Map(0, None, Some(&mut data)).unwrap();
                std::slice::from_raw_parts(data.cast::<u8>(), whole).to_vec()
            };
            let same = trees.iter().all(|&(at, len)| {
                let mut title = vec![0; len];
                assert!(crate::host::read_title(at as *const u8, &mut title));
                bytes[at - base..at - base + len] == title[..]
            });
            if same {
                break;
            }
            assert!(std::time::Instant::now() < until, "the bytes did not reach the card");
        }

        // The card unpacks the first.
        let (made, data) = host.upload_buffer(crate::hostmem::Pool::Upload, 256).expect("an upload buffer");
        // SAFETY: mapped, 256 bytes.
        unsafe { data.cast::<u32>().write_volatile(0x8002_0006) };
        let list = host.new_list().unwrap();
        // SAFETY: an open list; both live, the words inside them.
        unsafe { list.list().CopyBufferRegion(&copy.buffer, (trees[0].0 - base) as u64, &made, 0, 4) };
        list.note_trees(first.back);
        let back = backs(host, &[&list], 2);
        assert_eq!(back.len(), 1);
        record(list.list(), &back);
        run(&list);
        land(back);
        assert_eq!(word_at(trees[0].0), 0x8002_0006);
        assert_eq!(word_at(trees[1].0), 0x8100_0006);
        let again = ask();
        assert_eq!(again.headers, headers[1..], "only the one still packed");

        let_go(trees[0].0 as u64, trees[0].0 as u64 + 1);
        released(trees[1].0 & !0xFFF, 0x5000);
        assert!(copy_at(trees[0].0 as u64).is_none() && copy_at(trees[1].0 as u64).is_none());
        assert!(pages(16).iter().all(|p| p.0 == 0));
    }
}
