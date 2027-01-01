//! The model of streamed textures: a record per handle, the changes it goes through, and the one queue of card ops a
//! completed change leaves. Pure Rust, no Vulkan: `T` is a texture the model only holds and hands back, `U` an upload
//! it only passes on (step 5 gives them their card meaning). With a kept store ([`Streamed::keep`]) a whole texture
//! of a named handle is entered in it when shown, and a change may be answered from it: `found`, with no read and no
//! upload.
//!
//! **Lock order**: handle shard, then the kept store or the ops queue; buffer shard, then graves (the shelf,
//! [`super::buffers`]); the shelf's unrun list is a leaf. At most one handle shard is held at a time. What a
//! handle-shard lock lets go (a record, a texture, an upload) is dropped after it, never under it: each call keeps
//! its `gone` list outside the closure that runs under the lock. A request that lands takes no handle lock until its
//! buffer is whole.
//!
//! **One queue, in order**: uploads, card copies and shows are one FIFO ([`Streamed::take`]). A change's uploads are
//! queued as they are staged, before its completion; its completion (the `Copy` of the levels it keeps from the
//! texture shown now, then `Shows`) is queued after the previous change's, because a handle's changes complete
//! strictly in the order they were opened. A completion runs on the thread that landed or issued the last piece. Ops
//! are plain data.

use std::collections::{BTreeSet, VecDeque};
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;

use super::buffers::{Destination, Memory, Shelf, Whole};
use super::handles::{HANDLE, Handles, INDICES, is_handle};
use super::kept::{self, Content, Name, Store};
use super::{Premise, locked};

#[cfg(test)]
mod tests;

/// What a handle stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The whole level set of a texture, brought and dropped as one.
    Whole,
    /// A texture whose levels the title grows and drops in place.
    InPlace,
    /// A resource texture whose bytes the title had in memory: shown at once, never changed.
    Loaded,
}

/// Why a handle shows nothing, for stuck reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnshownWhy {
    NoChange,
    NoTexture,
    Lost,
    NotIssued,
    NotLanded,
    Detiled,
    Landed,
}

impl UnshownWhy {
    pub fn name(self) -> &'static str {
        match self {
            UnshownWhy::NoChange => "no_change",
            UnshownWhy::NoTexture => "no_texture",
            UnshownWhy::Lost => "lost",
            UnshownWhy::NotIssued => "not_issued",
            UnshownWhy::NotLanded => "not_landed",
            UnshownWhy::Detiled => "detiled",
            UnshownWhy::Landed => "landed",
        }
    }
}

/// A handle's range: what the title asked for.
#[derive(Clone, Copy, Debug)]
pub struct Range {
    pub kind: Kind,
    pub texinfo: usize,
    pub class: u64,
    /// The 14 descriptor words that shape the texture.
    pub desc: [u32; 14],
    /// The first (largest) level the range holds.
    pub first: u32,
    pub size: u64,
    pub levels: u32,
    pub slices: u32,
    /// Whole 2D non-array textures whose views the title shifts.
    pub shifted: bool,
}

/// Levels `levels` of `slices` slices, card to card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyRange {
    pub levels: std::ops::Range<u32>,
    pub slices: u32,
}

/// What the model holds now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Census {
    pub handles: u64,
    pub changes: u64,
    pub reads: u64,
    pub ops: u64,
}

/// A card op, in queue order.
pub enum Op<T, U> {
    /// Write `upload` (staged bytes) into `into`.
    Upload { into: Arc<T>, upload: U },
    /// Copy the levels the handle keeps from the texture shown now into the new one.
    Copy { from: Arc<T>, into: Arc<T>, range: CopyRange },
    /// Show `texture` (from level `first`) for `handle`.
    Shows { handle: u64, first: u32, texture: Arc<T> },
}

/// A buffer whose every byte landed, for the caller to stage.
pub struct Landed<T> {
    pub handle: u64,
    pub texture: Arc<T>,
    /// The levels the change brings: `new.0..new.1`.
    pub new: (u32, u32),
    pub offset: u64,
    change: u64,
    /// `None` once the upload took it.
    memory: Option<Memory>,
}

impl<T> Landed<T> {
    pub fn bytes(&self) -> &[u8] {
        // SAFETY: `memory` is out of its `Arc` (`Buffers::ended`), so no hold names it and no request writes it; it
        // is whole and not failed (`Streamed::whole`), so requests wrote every byte.
        self.memory.as_ref().map_or(&[], |m| unsafe { m.bytes() })
    }

    /// The bytes' address on the card, if the card can read them where they landed.
    pub fn card(&self) -> Option<u64> {
        self.memory.as_ref()?.card()
    }

    /// The memory itself, for an upload the card makes from it.
    pub fn take_memory(&mut self) -> Option<Memory> {
        self.memory.take()
    }
}

/// One step of a handle's levels: the texture that will show, and what its reads still owe.
struct Change<T> {
    id: u64,
    /// The first level the handle shows once it completes.
    first: u32,
    /// The levels it brings: `new.0..new.1`.
    new: (u32, u32),
    texture: Option<Arc<T>>,
    /// Buffers registered and not yet landed, failed or unstaged.
    open: u32,
    /// The title issued all its reads.
    issued: bool,
    /// The texture is being placed on a worker.
    making: bool,
    /// A piece failed to stage or the texture could not be made: it is never shown.
    lost: bool,
    /// Its texture came from the kept store, whole: it brings nothing.
    found: bool,
    /// The (level, slice) pieces staged.
    done: BTreeSet<(u32, u32)>,
}

struct Record<T> {
    range: Range,
    /// The texture shown now, from its first level.
    shown: Option<(u32, Arc<T>)>,
    /// Whether it holds every level the handle keeps.
    shown_whole: bool,
    /// The first level of the newest change.
    target: u32,
    changes: VecDeque<Change<T>>,
    next_change: u64,
    /// What its textures are named by in the kept store.
    content: Option<Content>,
}

impl<T> Record<T> {
    fn name(&self, first: u32) -> Option<Name> {
        self.content.map(|content| Name { content, first })
    }

    /// The oldest change not issued: reads and issues go to it.
    fn open_change(&mut self) -> Option<&mut Change<T>> {
        self.changes.iter_mut().find(|c| !c.issued)
    }
}

/// The ops are taken (and made) in the order pushed.
pub struct Streamed<T, U> {
    handles: Handles<Record<T>>,
    shelf: Arc<Shelf>,
    ops: Mutex<VecDeque<Op<T, U>>>,
    partial_shows: AtomicU64,
    kept: OnceLock<Mutex<Store<T>>>,
}

/// What a handle shows, for stuck reports.
#[derive(Debug)]
pub enum Unshown<T> {
    Dead,
    NoTexture,
    NotIssued,
    Reads,
    NoChange,
    Shown(Arc<T>),
}

impl<T, U> Default for Streamed<T, U> {
    fn default() -> Self {
        Self::with_limit(INDICES)
    }
}

impl<T, U> Streamed<T, U> {
    /// A model of at most `limit` handles.
    pub fn with_limit(limit: usize) -> Self {
        Self { handles: Handles::with_limit(limit), shelf: Arc::new(Shelf::new()), ops: Mutex::new(VecDeque::new()), partial_shows: AtomicU64::new(0), kept: OnceLock::new() }
    }

    /// Keeps textures given back in `store` from now on (once).
    pub fn keep(&self, store: Store<T>) {
        let _ = self.kept.set(Mutex::new(store));
    }

    /// The card's room at `now` (none: not known): see [`Store::look`].
    pub fn kept_look(&self, room: Option<kept::Room>, now: Duration) {
        let mut gone = Vec::new();
        if let Some(kept) = self.kept.get() {
            locked(kept).look(room, now, &mut gone);
        }
        drop(gone);
    }

    pub fn kept_stats(&self) -> Option<kept::Stats> {
        self.kept.get().map(|k| locked(k).stats())
    }

    /// A handle is done with `texture` as its levels from `first`.
    fn give_back(&self, r: &Record<T>, first: u32, texture: &Arc<T>, gone: &mut Vec<Arc<T>>) {
        if let (Some(kept), Some(name)) = (self.kept.get(), r.name(first)) {
            locked(kept).release(name, texture, gone);
        }
    }

    /// Everything a record holds of the kept store goes back.
    fn give_back_all(&self, r: &Record<T>, gone: &mut Vec<Arc<T>>) {
        if let Some((first, texture)) = &r.shown {
            self.give_back(r, *first, texture, gone);
        }
        for c in r.changes.iter().filter(|c| c.found) {
            if let Some(texture) = &c.texture {
                self.give_back(r, c.first, texture, gone);
            }
        }
    }

    pub fn shelf(&self) -> &Arc<Shelf> {
        &self.shelf
    }

    pub(crate) fn premise(&self, kind: Premise, what: impl FnOnce() -> String) {
        self.shelf.premises.count(kind, what);
    }

    /// Premise counts, in [`Premise::ALL`] order.
    pub fn premises(&self) -> [u64; 7] {
        Premise::ALL.map(|k| self.shelf.premises.get(k))
    }

    pub fn buffered(&self) -> u64 {
        self.shelf.buffered()
    }

    pub fn freed_refused(&self) -> u64 {
        self.shelf.freed_refused()
    }

    pub fn past_graves(&self) -> u64 {
        self.shelf.past_graves()
    }

    /// Shows made from a texture that does not hold every level it keeps.
    pub fn partial_shows(&self) -> u64 {
        self.partial_shows.load(Relaxed)
    }

    /// Queues `pending` as one run: nothing comes between its ops.
    fn flush_ops(&self, pending: Vec<Op<T, U>>) {
        if !pending.is_empty() {
            locked(&self.ops).extend(pending);
        }
    }

    /// Changes of buffers that ended unrun are accounted for before any handle is looked at.
    fn drain_unrun(&self) {
        for (handle, id) in self.shelf.take_unrun() {
            let _ = self.with_record(handle, |r, gone| {
                let mut pending = Vec::new();
                if let Some(c) = r.changes.iter_mut().find(|c| c.id == id) {
                    c.open = c.open.saturating_sub(1);
                    self.advance(handle, r, gone, &mut pending);
                }
                self.flush_ops(pending);
            });
        }
    }

    /// Runs `f` on the record under its shard's lock. What `f` puts in `gone` is dropped after the lock.
    fn with_record<X>(&self, handle: u64, f: impl FnOnce(&mut Record<T>, &mut Vec<Arc<T>>) -> X) -> Result<X, Premise> {
        let mut gone = Vec::new();
        let out = self.handles.with(handle, |r| f(r, &mut gone));
        drop(gone);
        out
    }

    /// [`Streamed::with_record`], after the buffers that ended unrun are accounted for.
    fn with_shard<X>(&self, handle: u64, f: impl FnOnce(&mut Record<T>, &mut Vec<Arc<T>>) -> X) -> Result<X, Premise> {
        self.drain_unrun();
        self.with_record(handle, f)
    }

    /// As [`Streamed::with_shard`] for a call that is for a mip range: a loaded handle is `OtherKind`.
    fn with_mip<X>(&self, handle: u64, f: impl FnOnce(&mut Record<T>, &mut Vec<Arc<T>>) -> X) -> Result<X, Premise> {
        self.with_shard(handle, |r, gone| if r.range.kind == Kind::Loaded { Err(Premise::OtherKind) } else { Ok(f(r, gone)) })?
    }

    /// A handle for a mip range, with one open change that will show levels `first..` once it
    /// completes. `texture` is the texture the change shows (none: the change shows nothing and its levels
    /// are read and dropped). A loaded range, or every index in use, answers [`HANDLE`] (no record).
    pub fn hand_out(&self, range: &Range, texture: Option<Arc<T>>) -> u64 {
        if range.kind == Kind::Loaded {
            let texinfo = range.texinfo;
            self.premise(Premise::OtherKind, || format!("texinfo {texinfo:#x}: a loaded range handed out as a mip range"));
            return HANDLE;
        }
        let mut record = Record { range: *range, shown: None, shown_whole: false, target: range.first, changes: VecDeque::new(), next_change: 0, content: None };
        open_change(&mut record, (range.first, range.levels.max(range.first)), texture);
        match self.handles.insert(record) {
            Ok(handle) => handle,
            Err(record) => {
                self.premise(Premise::Unknown, || "every handle index is in use: a handle of no record is handed out".into());
                drop(record);
                HANDLE
            }
        }
    }

    /// The content of `handle`'s textures, for the kept store. Said before its reads are issued.
    pub fn named(&self, handle: u64, content: Content) {
        if let Err(kind) = self.with_mip(handle, |r, _| r.content = Some(content)) {
            self.premise(kind, || format!("named({handle:#x})"));
        }
    }

    /// A handle for `range` answered from the kept store, and the texture: its one change wants no reads and is over
    /// once issued. The texture's writes are on the card, so the caller shows it now, before any view of the handle is
    /// made; no show is queued for it. `None`: not kept (the caller hands out as usual).
    pub fn hand_out_kept(&self, range: &Range, content: Content) -> Option<(u64, Arc<T>)> {
        if range.kind == Kind::Loaded {
            return None;
        }
        let texture = locked(self.kept.get()?).find(Name { content, first: range.first }, &range.desc)?;
        let mut record =
            Record { range: *range, shown: None, shown_whole: false, target: range.first, changes: VecDeque::new(), next_change: 0, content: Some(content) };
        open_found(&mut record, range.first, texture.clone());
        match self.handles.insert(record) {
            Ok(handle) => Some((handle, texture)),
            Err(record) => {
                let mut gone = Vec::new();
                self.give_back_all(&record, &mut gone);
                None
            }
        }
    }

    /// An in-place handle's change to levels `first..` answered from the kept store. False: not kept.
    pub fn set_levels_kept(&self, handle: u64, first: u32) -> bool {
        let Some(kept) = self.kept.get() else { return false };
        self.with_shard(handle, |r, _| {
            if r.range.kind != Kind::InPlace {
                return false;
            }
            let Some(texture) = r.name(first).and_then(|name| locked(kept).find(name, &r.range.desc)) else { return false };
            open_found(r, first, texture);
            true
        })
        .unwrap_or(false)
    }

    /// A handle whose texture shows at once, written by `upload` first. Its record
    /// is born shown, and its ops are queued under the handle's shard, so they keep their order with the handle's
    /// other ops. With every index in use: [`HANDLE`], and the texture and upload are dropped after the lock.
    pub fn hand_out_loaded(&self, range: &Range, texture: Option<Arc<T>>, upload: Option<U>) -> u64 {
        let record = Record {
            range: Range { kind: Kind::Loaded, ..*range },
            shown: texture.clone().map(|t| (range.first, t)),
            shown_whole: false,
            target: range.first,
            changes: VecDeque::new(),
            next_change: 0,
            content: None,
        };
        let (mut texture, mut upload) = (texture, upload);
        let handle = match self.handles.insert_with(record, |handle, _| {
            if let Some(texture) = texture.take() {
                let mut ops = locked(&self.ops);
                if let Some(upload) = upload.take() {
                    ops.push_back(Op::Upload { into: texture.clone(), upload });
                }
                ops.push_back(Op::Shows { handle, first: range.first, texture });
            }
            handle
        }) {
            Ok(handle) => handle,
            Err(record) => {
                self.premise(Premise::Unknown, || "every handle index is in use: a handle of no record is handed out".into());
                drop(record);
                HANDLE
            }
        };
        drop(texture);
        drop(upload);
        handle
    }

    /// An in-place handle's levels change: a new change from `first`, shown with `texture`. Whole and loaded
    /// handles never change their levels (`OtherKind`, the texture dropped).
    /// The first level `handle`'s last change asked (its target), if it is live.
    pub fn target(&self, handle: u64) -> Option<u32> {
        self.handles.with(handle, |r| r.target).ok()
    }

    pub fn set_levels(&self, handle: u64, first: u32, texture: Option<Arc<T>>) {
        let mut texture = texture;
        let res = self.with_shard(handle, |r, gone| match r.range.kind {
            Kind::InPlace => {
                let before = r.target;
                open_change(r, (first, before.max(first)), texture.take());
                Ok(())
            }
            Kind::Whole | Kind::Loaded => {
                gone.extend(texture.take());
                Err(Premise::OtherKind)
            }
        });
        if let Err(kind) | Ok(Err(kind)) = res {
            self.premise(kind, || format!("set_levels({handle:#x}, {first})"));
        }
        drop(texture);
    }

    /// Whether the title should issue the read it is about to: not when the kept store answered the open change.
    pub fn wants_reads(&self, handle: u64) -> bool {
        self.kept.get().is_none() || self.with_shard(handle, |r, _| r.open_change().is_none_or(|c| !c.found)).unwrap_or(true)
    }

    /// A destination for a read of `len` bytes at `offset` of `handle`'s open change: a spare block registered on
    /// the shelf (not zeroed). The change's open count goes up; with no change, or a stale handle, the buffer is
    /// registered with none and its bytes are dropped when they land. `len == 0`: a dangling address, counted.
    pub fn read_into(&self, handle: u64, offset: u64, len: u64) -> *mut u8 {
        if len == 0 {
            self.premise(Premise::Place, || format!("read_into({handle:#x}, {offset:#x}, 0): a read of no bytes"));
            return std::ptr::NonNull::<u8>::dangling().as_ptr();
        }
        let change = match self.with_mip(handle, |r, _| {
            if offset.saturating_add(len) > r.range.size {
                let size = r.range.size;
                self.premise(Premise::Place, || {
                    format!("a read {offset:#x}+{len:#x} of handle {handle:#x} runs past its range of {size:#x} bytes")
                });
            }
            match r.open_change() {
                // Its texture may be shown by other handles: never written, the bytes are dropped as they land.
                Some(c) if c.found => None,
                Some(c) => {
                    c.open += 1;
                    Some(c.id)
                }
                None => {
                    self.premise(Premise::NoChange, || format!("read_into({handle:#x}, {offset:#x}, {len:#x}) with no change open"));
                    None
                }
            }
        }) {
            Ok(change) => change,
            Err(kind) => {
                self.premise(kind, || format!("read_into({handle:#x}, {offset:#x}, {len:#x})"));
                None
            }
        };
        self.shelf.open(handle, change, offset, len as usize)
    }

    /// The title issued all the reads of the oldest change not issued.
    pub fn issued(&self, handle: u64) {
        let _ = self.issued_unless(handle, |_| false);
    }

    /// As [`Streamed::issued`]. If the change has a texture, no read open, and `unmade(texture)` (not placed yet),
    /// the change is marked `making` and `(change, texture)` is returned for a worker to place the image and call
    /// [`Streamed::made`].
    pub fn issued_unless(&self, handle: u64, unmade: impl Fn(&T) -> bool) -> Option<(u64, Arc<T>)> {
        match self.with_mip(handle, |r, gone| {
            let Some(c) = r.open_change() else {
                self.premise(Premise::NoChange, || format!("issued({handle:#x}) with no change open"));
                return None;
            };
            c.issued = true;
            let making = c.texture.as_ref().filter(|t| c.open == 0 && unmade(t)).map(|t| (c.id, t.clone()));
            c.making = making.is_some();
            let mut pending = Vec::new();
            self.advance(handle, r, gone, &mut pending);
            self.flush_ops(pending);
            making
        }) {
            Ok(making) => making,
            Err(kind) => {
                self.premise(kind, || format!("issued({handle:#x})"));
                None
            }
        }
    }

    /// The worker placed (or could not place) the texture of `change`.
    pub fn made(&self, handle: u64, change: u64, ok: bool) {
        let _ = self.with_shard(handle, |r, gone| {
            let Some(c) = r.changes.iter_mut().find(|c| c.id == change) else { return };
            c.making = false;
            c.lost |= !ok;
            let mut pending = Vec::new();
            self.advance(handle, r, gone, &mut pending);
            self.flush_ops(pending);
        });
    }

    /// Whether any change of the handle has a read to land: the title may not release the memory yet.
    pub fn reads_pending(&self, handle: u64) -> bool {
        match self.with_mip(handle, |r, _| r.changes.iter().any(|c| c.open > 0)) {
            Ok(pending) => pending,
            Err(kind) => {
                self.premise(kind, || format!("reads_pending({handle:#x})"));
                false
            }
        }
    }

    pub fn kind(&self, handle: u64) -> Option<Kind> {
        if !is_handle(handle) {
            return None;
        }
        match self.with_shard(handle, |r, _| r.range.kind) {
            Ok(kind) => Some(kind),
            Err(kind) => {
                self.premise(kind, || format!("kind({handle:#x})"));
                None
            }
        }
    }

    /// The first level shown, and the texture.
    pub fn shown(&self, handle: u64) -> Option<(u32, Arc<T>)> {
        match self.with_shard(handle, |r, _| r.shown.clone()) {
            Ok(shown) => shown,
            Err(kind) => {
                self.premise(kind, || format!("shown({handle:#x})"));
                None
            }
        }
    }

    /// What each handle shows or waits on (stuck reports); counts nothing.
    pub fn unshown(&self, handles: &[u64]) -> Vec<Unshown<T>> {
        handles
            .iter()
            .map(|&handle| {
                self.with_shard(handle, |r, _| {
                    if let Some((_, texture)) = &r.shown {
                        return Unshown::Shown(texture.clone());
                    }
                    match r.changes.front() {
                        None => Unshown::NoChange,
                        Some(c) if c.texture.is_none() => Unshown::NoTexture,
                        Some(c) if !c.issued => Unshown::NotIssued,
                        Some(c) if c.open > 0 => Unshown::Reads,
                        Some(_) => Unshown::NoChange,
                    }
                })
                .unwrap_or(Unshown::Dead)
            })
            .collect()
    }

    /// Why the handle shows nothing yet; counts nothing.
    pub fn unshown_why(&self, handle: u64) -> Option<UnshownWhy> {
        self.with_shard(handle, |r, _| match r.changes.front() {
            _ if r.shown.is_some() => UnshownWhy::Landed,
            None => UnshownWhy::NoChange,
            Some(c) if c.texture.is_none() => UnshownWhy::NoTexture,
            Some(c) if c.lost => UnshownWhy::Lost,
            Some(c) if !c.issued => UnshownWhy::NotIssued,
            Some(c) if c.open > 0 => UnshownWhy::NotLanded,
            Some(_) => UnshownWhy::Detiled,
        })
        .ok()
    }

    /// The handle is given back. Reads still to land are counted (`Unlanded`) and their
    /// bytes are dropped when they land, or fail: the buffers stay on the shelf until then. The record and its
    /// textures are dropped after the lock; an index goes to the back of its shard's FIFO.
    pub fn release(&self, handle: u64) {
        self.drain_unrun();
        match self.handles.remove_with(handle, |r| r.changes.iter().any(|c| c.open > 0)) {
            Ok((record, unlanded)) => {
                if unlanded {
                    self.premise(Premise::Unlanded, || format!("handle {handle:#x} released with reads still to land (dropped as they land)"));
                }
                let mut gone = Vec::new();
                self.give_back_all(&record, &mut gone);
                drop(record);
            }
            Err(kind) => self.premise(kind, || format!("release({handle:#x})")),
        }
    }

    /// Where a storage request's bytes go: see [`Shelf::destination`]. The caller is told of the landing by
    /// [`Streamed::landed`] before it writes the request's status.
    pub fn destination(&self, at: usize, len: usize) -> Destination {
        self.shelf.destination(at, len)
    }

    /// A request ended. When it completed its buffer and the change wants the bytes staged: the bytes, for the
    /// caller to cut into pieces, stage and report with [`Streamed::detiled`] or [`Streamed::unstaged`].
    pub fn landed(&self, into: Destination, ok: bool) -> Option<Landed<T>> {
        let whole = self.shelf.landed(into, ok)?;
        self.whole(whole)
    }

    /// A buffer ended: staged by the caller, or (released handle, failed read, no texture) its change moves on.
    fn whole(&self, whole: Whole) -> Option<Landed<T>> {
        let Whole { handle, change, offset, memory, failed, .. } = whole;
        let id = change?;
        // The bytes, when not handed out, are dropped after the handle's lock.
        let mut memory = Some(memory);
        let landed = self
            .with_shard(handle, |r, gone| {
                let c = r.changes.iter_mut().find(|c| c.id == id)?;
                if let (Some(texture), false) = (c.texture.clone(), failed) {
                    return Some(Landed { handle, texture, new: c.new, offset, change: id, memory: Some(memory.take()?) });
                }
                c.open = c.open.saturating_sub(1);
                let mut pending = Vec::new();
                self.advance(handle, r, gone, &mut pending);
                self.flush_ops(pending);
                None
            })
            .ok()
            .flatten();
        drop(memory);
        landed
    }

    /// The landed bytes were staged: `upload` writes `done`'s pieces into the change's texture. The bytes are
    /// freed first, before the lock. A released handle, or a change gone: the texture and upload are dropped after.
    pub fn detiled(&self, landed: Landed<T>, done: impl IntoIterator<Item = (u32, u32)>, upload: Option<U>) {
        let Landed { handle, texture, change, memory, .. } = landed;
        drop(memory);
        let mut upload = upload;
        let mut texture = Some(texture);
        let _ = self.with_shard(handle, |r, gone| {
            let Some(c) = r.changes.iter_mut().find(|c| c.id == change) else { return };
            let Some(texture) = texture.take() else { return };
            let mut pending = Vec::new();
            match upload.take() {
                Some(upload) => pending.push(Op::Upload { into: texture, upload }),
                None => gone.push(texture),
            }
            c.done.extend(done);
            c.open = c.open.saturating_sub(1);
            self.advance(handle, r, gone, &mut pending);
            self.flush_ops(pending);
        });
        drop(texture);
        drop(upload);
    }

    /// The landed bytes could not be staged: the change is lost (its texture never shown) and goes on.
    pub fn unstaged(&self, landed: Landed<T>) {
        let Landed { handle, texture, change, memory, .. } = landed;
        drop(memory);
        let mut texture = Some(texture);
        let _ = self.with_shard(handle, |r, gone| {
            gone.extend(texture.take());
            let Some(c) = r.changes.iter_mut().find(|c| c.id == change) else { return };
            c.lost = true;
            c.open = c.open.saturating_sub(1);
            let mut pending = Vec::new();
            self.advance(handle, r, gone, &mut pending);
            self.flush_ops(pending);
        });
        drop(texture);
    }

    /// All queued ops, in order; the queue is empty after.
    pub fn take(&self) -> Vec<Op<T, U>> {
        std::mem::take(&mut *locked(&self.ops)).into()
    }

    /// As [`Streamed::take`], but only the prefix of the queue whose uploads stage at most `budget` bytes in all
    /// (`bytes` is what an upload stages), and always the first upload whole ([`super::recorder`]).
    /// The rest stays at the front of the queue, in order, for the next take; it is counted as deferred.
    pub fn take_within(&self, budget: u64, bytes: impl Fn(&U) -> u64) -> Vec<Op<T, U>> {
        let mut queue = locked(&self.ops);
        let n = super::recorder::admit(queue.iter(), budget, bytes);
        if n < queue.len() {
            let rest = queue.split_off(n);
            super::recorder::count_deferred(rest.len());
            return std::mem::replace(&mut *queue, rest).into();
        }
        std::mem::take(&mut *queue).into()
    }

    /// Handles alive, changes open and reads open (the memory report; takes each shard's lock in turn).
    pub fn census(&self) -> Census {
        let mut c = Census::default();
        self.handles.each(|r| {
            c.handles += 1;
            c.changes += r.changes.len() as u64;
            c.reads += r.changes.iter().map(|ch| u64::from(ch.open)).sum::<u64>();
        });
        c.ops = locked(&self.ops).len() as u64;
        c
    }

    /// Whether ops wait.
    pub fn queued(&self) -> bool {
        !locked(&self.ops).is_empty()
    }

    /// Ops taken and not recorded go back, ahead of what was queued since, in their order. The caller holds what
    /// orders the takes (the prologue lock), so no take came between and the queue's order stands.
    pub fn requeue(&self, ops: Vec<Op<T, U>>) {
        if ops.is_empty() {
            return;
        }
        let mut queue = locked(&self.ops);
        for op in ops.into_iter().rev() {
            queue.push_front(op);
        }
    }

    /// Completes the handle's changes from the oldest, while each is issued, has no read open and is not being made:
    /// strictly in the order opened.
    fn advance(&self, handle: u64, r: &mut Record<T>, gone: &mut Vec<Arc<T>>, pending: &mut Vec<Op<T, U>>) {
        while r.changes.front().is_some_and(|c| c.issued && c.open == 0 && !c.making) {
            let Some(c) = r.changes.pop_front() else { break };
            self.complete(handle, r, c, gone, pending);
        }
    }

    /// A change is over: queue the copy of the kept levels and the show; the new texture becomes the shown one.
    fn complete(&self, handle: u64, r: &mut Record<T>, c: Change<T>, gone: &mut Vec<Arc<T>>, pending: &mut Vec<Op<T, U>>) {
        let Some(texture) = c.texture else { return };
        if c.found {
            if r.shown.as_ref().is_some_and(|(first, t)| *first == c.first && Arc::ptr_eq(t, &texture)) {
                self.give_back(r, c.first, &texture, gone);
                gone.push(texture);
                return;
            }
            // A handle's first change was shown by the caller of `hand_out_kept`.
            if c.id != 0 {
                pending.push(Op::Shows { handle, first: c.first, texture: texture.clone() });
            }
            self.show(r, c.first, texture, true, gone);
            return;
        }
        if c.lost {
            gone.push(texture);
            return;
        }
        let (levels, slices) = (r.range.levels, r.range.slices);
        // The pieces of the levels it brings that no read staged.
        let missing = (c.new.0..c.new.1.min(levels)).flat_map(|l| (0..slices).map(move |s| (l, s))).filter(|p| !c.done.contains(p)).count();
        if missing > 0 {
            self.premise(Premise::Place, || {
                format!("handle {handle:#x}: {missing} of the (level, slice) pieces of levels {}..{} it brings were in no read whole: not uploaded", c.new.0, c.new.1)
            });
        }
        // A pure drop to the levels already shown brings and changes nothing.
        if c.new.0 == c.new.1 && r.shown.as_ref().is_some_and(|(first, _)| *first == c.first) {
            gone.push(texture);
            return;
        }
        let mut whole = missing == 0;
        let lowest = c.new.1;
        if lowest < levels && slices != 0 {
            match &r.shown {
                Some((shown_first, old)) => {
                    let shown_first = *shown_first;
                    let start = lowest.max(shown_first);
                    if lowest < shown_first {
                        whole = false;
                        let n = u64::from(start.min(levels) - lowest) * u64::from(slices);
                        self.premise(Premise::Place, || {
                            format!("handle {handle:#x} keeps {n} (level, slice) pieces from level {lowest} that the texture it shows (from {shown_first}) does not hold (a change with no texture came before): not uploaded")
                        });
                    }
                    if start < levels {
                        whole &= r.shown_whole;
                        pending.push(Op::Copy { from: old.clone(), into: texture.clone(), range: CopyRange { levels: start..levels, slices } });
                    }
                }
                None => {
                    whole = false;
                    let first = c.first;
                    self.premise(Premise::Place, || {
                        format!("handle {handle:#x} keeps levels from {first} it never held (its first change brought none): not uploaded")
                    });
                }
            }
        }
        pending.push(Op::Shows { handle, first: c.first, texture: texture.clone() });
        if !whole {
            self.partial_shows.fetch_add(1, Relaxed);
        }
        if let (true, Some(kept), Some(name)) = (whole, self.kept.get(), r.name(c.first)) {
            // Its ops are queued before another handle can find it: that handle's show comes after its writes.
            self.flush_ops(std::mem::take(pending));
            locked(kept).enter(name, r.range.desc, &texture, gone);
        }
        self.show(r, c.first, texture, whole, gone);
    }

    /// `texture` is what the handle shows now; the one before goes back to the kept store, or goes.
    fn show(&self, r: &mut Record<T>, first: u32, texture: Arc<T>, whole: bool, gone: &mut Vec<Arc<T>>) {
        r.shown_whole = whole;
        if let Some((old_first, old)) = r.shown.replace((first, texture)) {
            self.give_back(r, old_first, &old, gone);
            gone.push(old);
        }
    }
}

/// Opens a change answered with a kept `texture`, whole from `first`.
fn open_found<T>(r: &mut Record<T>, first: u32, texture: Arc<T>) {
    open_change(r, (first, first), Some(texture));
    if let Some(c) = r.changes.back_mut() {
        c.found = true;
    }
}

/// Opens a change that shows from level `new.0`.
fn open_change<T>(r: &mut Record<T>, new: (u32, u32), texture: Option<Arc<T>>) {
    let first = new.0;
    let id = r.next_change;
    r.next_change += 1;
    r.target = first;
    r.changes.push_back(Change { id, first, new, texture, open: 0, issued: false, making: false, lost: false, found: false, done: BTreeSet::new() });
}
