//! The facade: the calls the title's mip residency makes, one process-wide instance behind `LGX_STREAM`.
//!
//! It shapes what the title asks for (the console layout of its description, the texture of the levels it keeps),
//! drives the [`Streamed`] model, opens and releases the handle in the views registry, stages landed reads, and hands
//! the prologue its ops. Plain lgx-gpu types only: the title's 14-word description is converted by the caller
//! (larp-hle, step 8) into a `D3D12_RESOURCE_DESC` and a [`Range`].
//!
//! [`Facade`] is generic over a [`Backend`] (what needs the card: images, staging, views, slot memory) so its logic is
//! tested offline; [`VkBackend`] is the card's.
//!
//! **Lock order** (shortened to what lives here): `gate` (held around a loaded handle's insert and its
//! views entry, and by the prologue's take), then the model's handle shard and ops queue, then the views registry
//! shard, then `shaped` (a leaf: it is never held across a call into the model, the views or the backend).
//!
//! **CPU readers** (step 9): [`Facade::level`], [`Facade::level_image`], [`Facade::cpu_image`] and
//! [`Facade::memory_start`] read the shown texture back from the card ([`readback`]). A show not yet on the card
//! sends the queued ops first. Callers hold no prologue, recording or queue lock.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use larp_formats::texture::{Dimension, Layout};
use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DESC;

use super::buffers::Destination;
use super::handles::{self, is_handle};
use super::image::{Shown, StreamImage, Texture, shifted_desc};
use super::kept::{Content, Store};
use super::locked;
use super::model::{Census, Kind, Landed, Range, Streamed};
use super::record::Show;
use super::readback::{self, LevelImage, Plain, PlainLayout, ReadError, READS_FLUSHED, READ_WAITS, CACHE_HITS, join, plain_layout};
use super::stage::{self, StreamUpload};
use super::views::{Card, SlotMem, Views};

/// Ranges with no console layout (the handle is handed out with no texture: its reads are dropped).
pub static NO_SHAPE: AtomicU64 = AtomicU64::new(0);
/// Loaded textures not placed or not staged (the title keeps its memory).
pub static LOADED_REFUSED: AtomicU64 = AtomicU64::new(0);
/// Reads of a handle's memory that cannot be served (not a live loaded handle, or a layout not rebuilt).
pub static NOT_AVAILABLE: AtomicU64 = AtomicU64::new(0);
/// Reads the title saved (`not_read`), and their bytes.
pub static NOT_READ: AtomicU64 = AtomicU64::new(0);
pub static NOT_READ_BYTES: AtomicU64 = AtomicU64::new(0);
/// Resources the title created at a handle address: a mip handle (no object), a loaded one, a dead one.
pub static AT_MIP: AtomicU64 = AtomicU64::new(0);
pub static AT_LOADED: AtomicU64 = AtomicU64::new(0);
pub static AT_DEAD: AtomicU64 = AtomicU64::new(0);
/// Loaded handles released because the title's field no longer names them.
pub static FIELD_RELEASED: AtomicU64 = AtomicU64::new(0);
/// Landed reads of a handle with no shape (its change is lost).
pub static LANDED_UNSHAPED: AtomicU64 = AtomicU64::new(0);
/// Title calls by kind, to tell its level churn apart: hand-outs, releases, and `set_levels` to more levels (a lower
/// first), to fewer, or to the same first.
pub static HANDED: AtomicU64 = AtomicU64::new(0);
pub static RELEASED: AtomicU64 = AtomicU64::new(0);
pub static LEVELS_MORE: AtomicU64 = AtomicU64::new(0);
pub static LEVELS_FEWER: AtomicU64 = AtomicU64::new(0);
pub static LEVELS_SAME: AtomicU64 = AtomicU64::new(0);

/// What the facade needs of the card.
pub trait Backend {
    type Tex: Texture + Send + Sync + 'static;
    type Up: Send + 'static;

    /// An unplaced texture of `desc` (already shifted), whose level 0 is title level `first`.
    fn texture(&self, desc: &D3D12_RESOURCE_DESC, first: u32) -> Arc<Self::Tex>;
    /// Places its image now. False: the card refused.
    fn place(&self, texture: &Arc<Self::Tex>) -> bool;
    fn is_placed(&self, texture: &Self::Tex) -> bool;
    /// Stages a landed read, and tells the model (`detiled` or `unstaged`).
    fn stage(&self, model: &Streamed<Self::Tex, Self::Up>, landed: Landed<Self::Tex>, layout: &Arc<Layout>, shift: u32);
    /// Stages all the pieces of levels `levels` that `bytes` (a title range from byte 0) hold, for a loaded texture.
    /// `None`: nothing to upload, or no staging.
    fn stage_loaded(&self, texture: &Arc<Self::Tex>, layout: &Layout, shift: u32, levels: (u32, u32), bytes: &[u8]) -> Option<Self::Up>;
    /// Reads the one level and slice `plain` names of the shown `texture` back from the card (its show is submitted).
    fn read_level(&self, texture: &Arc<Self::Tex>, plain: &PlainLayout) -> Result<Vec<u8>, ReadError>;
    /// Sends the ops queued now in a prologue of its own (a reader waits for a show). False: nothing was sent.
    fn send_now(&self) -> bool;
    /// A texture's card bytes if the kept store may hold it (whole, in card memory).
    fn keep_bytes(_texture: &Self::Tex) -> Option<u64> {
        None
    }
}

/// What a handle's reads are cut by.
#[derive(Clone)]
struct Shaped {
    /// The title texture's description (a new texture is shifted from it).
    resource: D3D12_RESOURCE_DESC,
    layout: Arc<Layout>,
    /// The title level the layout's level 0 is.
    shift: u32,
    /// A loaded handle's title memory (the object a title creates at the handle is made over it).
    title_at: Option<u64>,
}

/// What a resource the title creates at a handle address is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtHandle {
    /// A mip handle: success with no object.
    Mip,
    /// A loaded handle: an object at the title memory it kept.
    Loaded(u64),
    /// Not a live handle.
    Dead,
}

pub struct Facade<B: Backend> {
    backend: B,
    model: Streamed<B::Tex, B::Up>,
    views: Views<B::Tex>,
    shaped: Mutex<HashMap<u64, Shaped>>,
    /// Held around a loaded handle's insert and views entry, and by the prologue's take: a show is never queued for a
    /// handle the views registry does not know yet.
    gate: Mutex<()>,
    /// Level 0 of the handles the title reads on the CPU, by handle, with the texture it was read from (a new show is
    /// a different texture, which makes the entry stale). A leaf lock.
    level0: Mutex<HashMap<u64, (u64, LevelImage)>>,
}

/// The shape of a range: the console layout of its description, from level 0 or, for a whole 2D texture the title
/// views shifted, from the first level held.
fn shape(range: &Range, resource: &D3D12_RESOURCE_DESC) -> Option<Shaped> {
    let (desc, shift) = if range.kind == Kind::Whole && range.shifted && range.first > 0 { (shifted_desc(resource, range.first), range.first) } else { (*resource, 0) };
    let texture = crate::tex::image::console_layout(&desc)?;
    let layout = Arc::new(texture.planes.first()?.layout.clone());
    Some(Shaped { resource: *resource, layout, shift, title_at: None })
}

impl<B: Backend> Facade<B>
where
    B: Card<B::Tex> + SlotMem,
{
    pub fn new(backend: B) -> Self {
        Facade { backend, model: Streamed::default(), views: Views::new(), shaped: Mutex::default(), gate: Mutex::new(()), level0: Mutex::default() }
    }

    /// Keeps up to `cap` bytes of textures given back.
    pub fn keep(&self, cap: u64) {
        self.model.keep(Store::new(cap, B::keep_bytes, |t| matches!(t.state().shown(), Shown::Submitted | Shown::Made)));
    }

    pub fn model(&self) -> &Streamed<B::Tex, B::Up> {
        &self.model
    }

    pub fn views(&self) -> &Views<B::Tex> {
        &self.views
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    /// A handle for a mip range of the title texture `resource`: unplaced texture from the
    /// first level, one open change. A range with no shape is handed out with no texture (its reads are dropped,
    /// counted); a loaded range, or no index left, answers the bare handle bit (no record).
    pub fn hand_out(&self, range: &Range, resource: &D3D12_RESOURCE_DESC) -> u64 {
        self.hand_out_named(range, resource, None)
    }

    /// As [`Facade::hand_out`] for the texture `content` names: from the kept store if it is there.
    pub fn hand_out_named(&self, range: &Range, resource: &D3D12_RESOURCE_DESC, content: Option<Content>) -> u64 {
        HANDED.fetch_add(1, Relaxed);
        let shaped = shape(range, resource);
        if shaped.is_none() {
            NO_SHAPE.fetch_add(1, Relaxed);
        }
        let found = content.filter(|_| shaped.is_some()).and_then(|c| self.model.hand_out_kept(range, c));
        let (handle, kept) = found.map(|(h, t)| (h, Some(t))).unwrap_or_else(|| {
            let texture = shaped.as_ref().map(|_| self.backend.texture(&shifted_desc(resource, range.first), range.first));
            let handle = self.model.hand_out(range, texture);
            if let (Some(c), true) = (content, handles::parts(handle).is_some()) {
                self.model.named(handle, c);
            }
            (handle, None)
        });
        if handles::parts(handle).is_some() {
            self.views.open(handle);
            if let Some(texture) = kept {
                self.views.show_batch(vec![Show::now(handle, range.first, texture)], &self.backend, &self.backend);
            }
            if let Some(s) = shaped {
                locked(&self.shaped).insert(handle, s);
            }
        }
        handle
    }

    /// A handle for a texture whose bytes are in title memory at `title_at` (`bytes`, from byte 0): placed now,
    /// staged whole, born shown. Not placeable or not stageable: the bare handle bit,
    /// and the title keeps its memory.
    pub fn hand_out_loaded(&self, range: &Range, resource: &D3D12_RESOURCE_DESC, title_at: u64, bytes: &[u8]) -> u64 {
        let refused = || {
            LOADED_REFUSED.fetch_add(1, Relaxed);
            handles::HANDLE
        };
        let range = Range { kind: Kind::Loaded, ..*range };
        let Some(mut shaped) = shape(&range, resource) else { return refused() };
        let texture = self.backend.texture(&shifted_desc(resource, range.first), range.first);
        if !self.backend.place(&texture) {
            return refused();
        }
        let levels = (range.first, range.levels.max(range.first));
        let Some(upload) = self.backend.stage_loaded(&texture, &shaped.layout, shaped.shift, levels, bytes) else { return refused() };
        shaped.title_at = Some(title_at);
        let gate = locked(&self.gate);
        let handle = self.model.hand_out_loaded(&range, Some(texture), Some(upload));
        if handles::parts(handle).is_some() {
            self.views.open(handle);
            locked(&self.shaped).insert(handle, shaped);
        }
        drop(gate);
        handle
    }

    /// An in-place handle's levels change: a new texture from `first`.
    pub fn set_levels(&self, handle: u64, first: u32) {
        match self.model.target(handle) {
            Some(t) if first < t => LEVELS_MORE.fetch_add(1, Relaxed),
            Some(t) if first > t => LEVELS_FEWER.fetch_add(1, Relaxed),
            _ => LEVELS_SAME.fetch_add(1, Relaxed),
        };
        if self.model.set_levels_kept(handle, first) {
            return;
        }
        let resource = locked(&self.shaped).get(&handle).map(|s| s.resource);
        let texture = resource.map(|r| self.backend.texture(&shifted_desc(&r, first), first));
        self.model.set_levels(handle, first, texture);
    }

    pub fn wants_reads(&self, handle: u64) -> bool {
        self.model.wants_reads(handle)
    }

    /// The memory a read of `len` bytes at `offset` of `handle` is written into.
    pub fn read_into(&self, handle: u64, offset: u64, len: u64) -> *mut u8 {
        self.model.read_into(handle, offset, len)
    }

    /// The title saved a read it would have made (counted only).
    pub fn not_read(&self, len: u64) {
        NOT_READ.fetch_add(1, Relaxed);
        NOT_READ_BYTES.fetch_add(len, Relaxed);
    }

    /// The title issued all the reads of the oldest change not issued. A change whose texture is not placed yet is
    /// placed here, on the caller's thread.
    pub fn issued(&self, handle: u64) {
        if let Some((change, texture)) = self.model.issued_unless(handle, |t| !self.backend.is_placed(t)) {
            let ok = self.backend.place(&texture);
            self.model.made(handle, change, ok);
        }
    }

    pub fn reads_pending(&self, handle: u64) -> bool {
        self.model.reads_pending(handle)
    }

    /// The handle is given back: its slots read a placeholder, its record and texture go.
    pub fn release(&self, handle: u64) {
        if handles::parts(handle).is_none() {
            return;
        }
        RELEASED.fetch_add(1, Relaxed);
        self.views.release(handle, &self.backend, &self.backend);
        let shaped = locked(&self.shaped).remove(&handle);
        let level0 = locked(&self.level0).remove(&handle);
        self.model.release(handle);
        drop((shaped, level0));
    }

    /// Whether `value` has a handle's bit.
    pub fn is_handle(&self, value: u64) -> bool {
        is_handle(value)
    }

    /// Whether `value` is a loaded handle.
    pub fn is_loaded(&self, value: u64) -> bool {
        handles::parts(value).is_some() && self.model.kind(value) == Some(Kind::Loaded)
    }

    pub fn kind(&self, handle: u64) -> Option<Kind> {
        self.model.kind(handle)
    }

    /// Where a storage request's bytes go.
    pub fn destination(&self, at: usize, len: usize) -> Destination {
        self.model.destination(at, len)
    }

    /// A storage request ended, before its status is written: a read that completed its buffer is staged.
    pub fn landed(&self, into: Destination, ok: bool) {
        let Some(landed) = self.model.landed(into, ok) else { return };
        let shaped = locked(&self.shaped).get(&landed.handle).map(|s| (s.layout.clone(), s.shift));
        match shaped {
            Some((layout, shift)) => self.backend.stage(&self.model, landed, &layout, shift),
            None => {
                LANDED_UNSHAPED.fetch_add(1, Relaxed);
                self.model.unstaged(landed);
            }
        }
    }

    /// What a resource the title creates at the handle address `at` is.
    pub fn at_handle(&self, at: u64) -> AtHandle {
        let answer = match self.model.kind(at) {
            Some(Kind::Loaded) => match locked(&self.shaped).get(&at).and_then(|s| s.title_at) {
                Some(va) => AtHandle::Loaded(va),
                None => AtHandle::Dead,
            },
            Some(_) => AtHandle::Mip,
            None => AtHandle::Dead,
        };
        match answer {
            AtHandle::Mip => &AT_MIP,
            AtHandle::Loaded(_) => &AT_LOADED,
            AtHandle::Dead => &AT_DEAD,
        }
        .fetch_add(1, Relaxed);
        answer
    }

    /// One level and slice of the texture `handle` shows, read back. A show not yet on the card flushes the queued
    /// ops (`send_now`) and reads again. Must be called holding no prologue, recording or queue lock.
    pub fn level(&self, handle: u64, level: u32, slice: u32) -> Result<Plain, ReadError> {
        let read = match self.read_shown(handle, level, slice) {
            Err(ReadError::Unsent) => {
                READS_FLUSHED.fetch_add(1, Relaxed);
                self.backend.send_now();
                self.read_shown(handle, level, slice)
            }
            read => read,
        };
        read.map_err(ReadError::counted)
    }

    /// The shown texture's level, if its show is on the card ([`ReadError::Unsent`] otherwise, which `level` answers
    /// by sending). A show only recorded is waited for (counted [`READ_WAITS`]): its prologue is being submitted on
    /// another thread. The card needs no wait of its own: the read goes on the queue the show was submitted on,
    /// behind it.
    fn read_shown(&self, handle: u64, level: u32, slice: u32) -> Result<Plain, ReadError> {
        if self.model.kind(handle).is_none() {
            return Err(ReadError::NotShown { handle });
        }
        // A handle that shows nothing yet may have its first show still queued: answered as unsent, so that it is
        // sent (once) before the read is refused.
        let Some((_, texture)) = self.model.shown(handle) else { return Err(ReadError::Unsent) };
        let Some((layout, shift)) = locked(&self.shaped).get(&handle).map(|s| (s.layout.clone(), s.shift)) else { return Err(ReadError::NotShown { handle }) };
        let plain = plain_layout(&layout, shift, texture.first(), level, slice)?;
        if texture.state().shown() == Shown::Recorded {
            READ_WAITS.fetch_add(1, Relaxed);
            for _ in 0..2000 {
                if texture.state().shown() != Shown::Recorded {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_micros(250));
            }
        }
        if !matches!(texture.state().shown(), Shown::Submitted | Shown::Made) {
            return Err(ReadError::Unsent);
        }
        let bytes = self.backend.read_level(&texture, &plain)?;
        Ok(Plain { layout: plain, bytes })
    }

    /// Every slice of title level `level` of `handle`, one after the other (what the title's level readers take).
    /// `None`: not readable, counted by reason in [`readback::REFUSED`].
    pub fn level_image(&self, handle: u64, level: u32) -> Option<LevelImage> {
        let first = self.level(handle, level, 0).ok()?;
        let slices = first.layout.slices;
        let mut planes = Vec::with_capacity(slices as usize);
        planes.push(first);
        for slice in 1..slices {
            planes.push(self.level(handle, level, slice).ok()?);
        }
        join(planes)
    }

    /// Level 0 of a handle the title reads on the CPU, kept per handle until it shows another texture or is released.
    pub fn cpu_image(&self, handle: u64) -> Option<LevelImage> {
        let shown = self.model.shown(handle).map(|(_, t)| t.id());
        if let (Some(id), Some((at, image))) = (shown, locked(&self.level0).get(&handle))
            && *at == id
        {
            CACHE_HITS.fetch_add(1, Relaxed);
            return Some(image.clone());
        }
        let image = self.level_image(handle, 0)?;
        // The texture the read came from: asked again after it, so a show between the two keeps nothing stale.
        let id = self.model.shown(handle).map(|(_, t)| t.id())?;
        // Kept only for a handle still live (release drops the entry after the record: the order is checked here).
        if self.model.kind(handle).is_some() {
            locked(&self.level0).insert(handle, (id, image.clone()));
        }
        Some(image)
    }

    /// The first `len` bytes of loaded handle `handle`'s memory as the title placed them, for title code that reads a
    /// texture's memory itself: each level that begins there is read back and put back by the layout it came in (what
    /// the card holds is the texture; what the layout leaves between levels is zero). `Loaded` has no prefix length
    /// here, so the bytes are rebuilt. `None`: not a live loaded handle, or a level not to be had.
    pub fn memory_start(&self, handle: u64, len: u64) -> Option<Vec<u8>> {
        let Some((layout, shift)) = locked(&self.shaped).get(&handle).map(|s| (s.layout.clone(), s.shift)) else {
            NOT_AVAILABLE.fetch_add(1, Relaxed);
            return None;
        };
        if !self.is_loaded(handle) || shift != 0 {
            NOT_AVAILABLE.fetch_add(1, Relaxed);
            return None;
        }
        let len = len.min(layout.size) as usize;
        let volume = layout.desc.dimension == Dimension::Tex3d;
        let slices = if volume { 1 } else { layout.slices };
        let mut tiled = vec![0u8; layout.size as usize];
        for level in 0..layout.desc.mips.min(layout.mips.len() as u32) {
            let mut image = None;
            for slice in 0..slices {
                if super::pieces::place(&layout, level, slice).0 >= len as u64 {
                    continue;
                }
                if image.is_none() {
                    image = Some(self.level_image(handle, level)?);
                }
                let i = image.as_ref()?;
                let slice_bytes = i.row_bytes as usize * i.rows as usize;
                let rows = if volume { i.bytes.get(..) } else { i.bytes.get(slice as usize * slice_bytes..) };
                let put = rows.map(|rows| layout.tile(&mut tiled, level, slice, rows, i.row_bytes as usize, slice_bytes));
                if !matches!(put, Some(Ok(()))) {
                    NOT_AVAILABLE.fetch_add(1, Relaxed);
                    return None;
                }
            }
        }
        tiled.truncate(len);
        Some(tiled)
    }

    /// Whether the title's texture memory field names loaded handle `handle`: a loaded handle nothing names is
    /// released. Objects made at a handle ([`Facade::at_handle`]) hold only title memory, so they do not keep it: the
    /// field alone decides. Other kinds are left alone.
    pub fn field_names(&self, handle: u64, names: bool) {
        if !names && self.is_loaded(handle) {
            FIELD_RELEASED.fetch_add(1, Relaxed);
            self.release(handle);
        }
    }

    /// Whether the model has ops for a prologue to record.
    pub fn queued(&self) -> bool {
        self.model.queued()
    }

    /// The ops the next prologue records: a prefix whose uploads stage at most the budget, taken
    /// under the gate so a loaded handle's ops are not taken before its views entry exists.
    pub fn take(&self, upload_bytes: impl Fn(&B::Up) -> u64) -> Vec<super::model::Op<B::Tex, B::Up>> {
        let _gate = locked(&self.gate);
        self.model.take_within(super::recorder::STAGING_BUDGET, upload_bytes)
    }

    pub fn census(&self) -> Census {
        self.model.census()
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The card's backend.

/// Images, staging and views over the card.
pub struct VkBackend;

impl Backend for VkBackend {
    type Tex = StreamImage;
    type Up = StreamUpload;

    fn texture(&self, desc: &D3D12_RESOURCE_DESC, first: u32) -> Arc<StreamImage> {
        StreamImage::new(*desc, first)
    }

    fn place(&self, texture: &Arc<StreamImage>) -> bool {
        texture.card().is_some()
    }

    fn is_placed(&self, texture: &StreamImage) -> bool {
        texture.is_placed()
    }

    fn stage(&self, model: &Streamed<StreamImage, StreamUpload>, landed: Landed<StreamImage>, layout: &Arc<Layout>, shift: u32) {
        crate::tex::tilings::note(true, &layout.desc, landed.bytes().len() as u64);
        stage::stage(model, landed, layout, shift);
    }

    fn stage_loaded(&self, texture: &Arc<StreamImage>, layout: &Layout, shift: u32, levels: (u32, u32), bytes: &[u8]) -> Option<StreamUpload> {
        let shape = texture.shape()?;
        stage::cut(layout, shift, &shape, texture.first(), levels, 0, bytes).ok()?.upload
    }

    fn read_level(&self, texture: &Arc<StreamImage>, plain: &PlainLayout) -> Result<Vec<u8>, ReadError> {
        readback::copy_level(texture, plain)
    }

    fn send_now(&self) -> bool {
        crate::sub::send_stream_now()
    }

    fn keep_bytes(texture: &StreamImage) -> Option<u64> {
        texture.keep_bytes()
    }
}

impl Card<StreamImage> for VkBackend {
    fn words(&self, texture: &Arc<StreamImage>, first: u32, want: &super::holders::Want) -> Option<[u8; 32]> {
        super::views::VkCard.words(texture, first, want)
    }

    fn placeholder(&self, resource: &D3D12_RESOURCE_DESC, want: &super::holders::Want) -> Option<[u8; 32]> {
        super::views::VkCard.placeholder(resource, want)
    }
}

impl SlotMem for VkBackend {
    fn read(&self, at: u64) -> [u8; 32] {
        super::views::TitleSlots.read(at)
    }

    fn write(&self, at: u64, words: &[u8; 32]) {
        super::views::TitleSlots.write(at, words);
    }
}

/// The process's facade.
pub fn facade() -> &'static Facade<VkBackend> {
    static F: OnceLock<Facade<VkBackend>> = OnceLock::new();
    F.get_or_init(|| {
        let f = Facade::new(VkBackend);
        let cap = super::kept_cap();
        if cap > 0 {
            tracing::info!(cap_mib = cap >> 20, "lgx stream: textures the title gives back are kept on the card");
            f.keep(cap);
        }
        f
    })
}

/// What a prologue recorded for the stream and holds until it is sent.
pub struct Recording {
    pub recorded: Option<super::record::Recorded<'static, StreamImage, StreamUpload>>,
    /// Zeros read by the placeholders' first writes: held until the card is past the prologue.
    pub staging: Vec<crate::tex::staging::Staging>,
}

/// Records the stream's part of a prologue into `cb`: layouts and zeros for the placeholders made since, then the ops
/// `None`: nothing to record, so the prologue need not be sent for the stream.
pub fn record_prologue(d: &ash::Device, cb: ash::vk::CommandBuffer) -> Option<Recording> {
    let f = facade();
    if f.model().kept_stats().is_some() {
        static START: OnceLock<std::time::Instant> = OnceLock::new();
        let room = crate::host::vk_made().and_then(|h| crate::mem::heap::room(&h.dev)).map(|(over, free)| super::kept::Room { over, free });
        // (Gaps are no reason to keep what nobody shows: other images fill them, and a block goes when it is empty.)
        let room = room.map(|r| if crate::mem::heap::gives_back() { super::kept::Room { free: 0, ..r } } else { r });
        let room = room.map(|r| super::kept::commit_left().map_or(r, |left| r.with_commit(left)));
        f.model().kept_look(room, START.get_or_init(std::time::Instant::now).elapsed());
    }
    let mut staging = Vec::new();
    let fresh = super::views::take_fresh_placeholders();
    for p in &fresh {
        if let Some(s) = zero_placeholder(d, cb, p) {
            staging.push(s);
        }
    }
    let ops = if f.queued() { f.take(StreamUpload::staged_bytes) } else { Vec::new() };
    let recorded = (!ops.is_empty()).then(|| super::record::record(f.model(), d, cb, ops));
    (recorded.is_some() || !fresh.is_empty()).then_some(Recording { recorded, staging })
}

/// Gives a new placeholder its layout and zeros (a clear; compressed formats cannot be cleared, so they take a
/// copy from zeroed staging, returned for the caller to hold).
fn zero_placeholder(d: &ash::Device, cb: ash::vk::CommandBuffer, texture: &Arc<StreamImage>) -> Option<crate::tex::staging::Staging> {
    use ash::vk;
    let img = texture.card()?;
    lgx_vk::submit::image_barrier(
        d,
        cb,
        img.image,
        img.aspect(),
        (vk::ImageLayout::UNDEFINED, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::empty()),
        (vk::ImageLayout::GENERAL, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE),
    );
    texture.state().take_init();
    let layout = crate::tex::image::console_layout(&img.desc).and_then(|t| t.planes.first().map(|p| p.layout.clone()));
    let block = layout.as_ref().map_or(1, |l| l.desc.block.max(1));
    let mut held = None;
    // SAFETY: a recording command buffer; the image is live (the placeholders keep it) and in GENERAL.
    unsafe {
        if block > 1 {
            let l = layout?;
            let (w, h) = (img.extent.width, img.extent.height);
            let per_layer = u64::from(w.div_ceil(block)) * u64::from(h.div_ceil(block)) * u64::from(l.desc.element_bytes) * u64::from(img.extent.depth);
            let total = per_layer * u64::from(img.layers);
            let s = crate::tex::staging::Staging::new(total)?;
            std::ptr::write_bytes(s.ptr, 0, total as usize);
            let regions: Vec<vk::BufferImageCopy> = (0..img.layers)
                .map(|layer| vk::BufferImageCopy {
                    buffer_offset: s.offset + u64::from(layer) * per_layer,
                    buffer_row_length: 0,
                    buffer_image_height: 0,
                    image_subresource: vk::ImageSubresourceLayers { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, base_array_layer: layer, layer_count: 1 },
                    image_offset: vk::Offset3D::default(),
                    image_extent: img.extent,
                })
                .collect();
            d.cmd_copy_buffer_to_image(cb, s.buffer, img.image, vk::ImageLayout::GENERAL, &regions);
            held = Some(s);
        } else {
            let range = vk::ImageSubresourceRange { aspect_mask: img.aspect(), base_mip_level: 0, level_count: img.mips, base_array_layer: 0, layer_count: img.layers };
            if img.aspect().contains(vk::ImageAspectFlags::DEPTH) {
                d.cmd_clear_depth_stencil_image(cb, img.image, vk::ImageLayout::GENERAL, &vk::ClearDepthStencilValue { depth: 0.0, stencil: 0 }, &[range]);
            } else {
                d.cmd_clear_color_image(cb, img.image, vk::ImageLayout::GENERAL, &vk::ClearColorValue::default(), &[range]);
            }
        }
    }
    lgx_vk::submit::barrier(d, cb, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_WRITE, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE);
    held
}

/// Whether a prologue must be sent: something recorded in it (split-view copies, legacy uploads, the stream).
pub fn sends(copies: bool, uploads: bool, stream: bool) -> bool {
    copies || uploads || stream
}

/// The stream's counters for the memory report.
pub fn report() {
    use super::{recorder, record, views, holders};
    let f = facade();
    let c = f.census();
    let p = f.model().premises();
    let by_kind: Vec<String> = super::Premise::ALL.iter().zip(p).filter(|&(_, n)| n > 0).map(|(k, n)| format!("{}={n}", k.name())).collect();
    tracing::info!(
        handles_live = c.handles,
        handed = HANDED.load(Relaxed),
        released = RELEASED.load(Relaxed),
        levels_more = LEVELS_MORE.load(Relaxed),
        levels_fewer = LEVELS_FEWER.load(Relaxed),
        levels_same = LEVELS_SAME.load(Relaxed),
        changes_open = c.changes,
        reads_open = c.reads,
        ops_queued = c.ops,
        deferred_takes = recorder::DEFERRED_TAKES.load(Relaxed),
        deferred_ops = recorder::DEFERRED_OPS.load(Relaxed),
        buffered_bytes = f.model().buffered(),
        freed_refused = f.model().freed_refused(),
        past_graves = f.model().past_graves(),
        uploads = record::UPLOADS.load(Relaxed),
        copies = record::COPIES.load(Relaxed),
        not_recorded = record::NOT_RECORDED.load(Relaxed),
        unshown = record::UNSHOWN.load(Relaxed),
        staged_bytes = stage::STAGED_BYTES.load(Relaxed),
        by_card = stage::BY_CARD.load(Relaxed),
        by_card_bytes = stage::BY_CARD_BYTES.load(Relaxed),
        by_card_memory = super::spare::STORE.card_bytes(),
        images = super::image::MADE.load(Relaxed),
        images_refused = super::image::REFUSED.load(Relaxed),
        views_published = views::PUBLISHED.load(Relaxed),
        views_placeholder = views::PLACEHOLDED.load(Relaxed),
        views_refused = views::REFUSED_VIEWS.load(Relaxed),
        views_stale = views::STALE_VIEWS.load(Relaxed),
        shows = views::SHOWS_MADE.load(Relaxed),
        shows_stale = views::STALE_SHOWS.load(Relaxed),
        shows_late = views::LATE_SHOWS.load(Relaxed),
        slots_repointed = views::REPOINTED.load(Relaxed),
        holder_slots = f.views().holders().len(),
        holder_misses = holders::MISSES.load(Relaxed),
        no_shape = NO_SHAPE.load(Relaxed),
        loaded_refused = LOADED_REFUSED.load(Relaxed),
        not_available = NOT_AVAILABLE.load(Relaxed),
        reads = readback::READS.load(Relaxed),
        read_bytes = readback::READ_BYTES.load(Relaxed),
        read_waits = READ_WAITS.load(Relaxed),
        reads_flushed = READS_FLUSHED.load(Relaxed),
        cache_hits = CACHE_HITS.load(Relaxed),
        reads_refused = %readback::REFUSED.iter().map(|n| n.load(Relaxed).to_string()).collect::<Vec<_>>().join("/"),
        at_mip = AT_MIP.load(Relaxed),
        at_loaded = AT_LOADED.load(Relaxed),
        at_dead = AT_DEAD.load(Relaxed),
        premises = %by_kind.join(" "),
        "lgx stream"
    );
    if let Some(k) = f.model().kept_stats() {
        tracing::info!(
            idle = k.idle,
            idle_mib = k.idle_bytes >> 20,
            limit_mib = k.limit >> 20,
            from_idle = k.from_idle,
            from_shown = k.from_shown,
            unknown = k.unknown,
            other_desc = k.other_desc,
            not_ready = k.not_ready,
            dropped = k.dropped,
            dropped_mib = k.dropped_bytes >> 20,
            reads_saved = NOT_READ.load(Relaxed),
            reads_saved_mib = NOT_READ_BYTES.load(Relaxed) >> 20,
            "lgx stream kept"
        );
    }
    super::churn::report();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::buffers::Destination;
    use crate::stream::image::TexState;
    use crate::stream::model::Op;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

    struct Tex {
        id: u64,
        first: u32,
        placed: std::sync::atomic::AtomicBool,
        state: TexState,
    }

    impl Texture for Tex {
        fn state(&self) -> &TexState {
            &self.state
        }
        fn id(&self) -> u64 {
            self.id
        }
        fn first(&self) -> u32 {
            self.first
        }
    }

    /// The bytes an upload carries: how many pieces and which levels.
    #[derive(Debug, PartialEq)]
    struct Up(Vec<(u32, u32)>);

    #[derive(Default)]
    struct Fake {
        next: AtomicU64,
        refuse_place: std::sync::atomic::AtomicBool,
        mem: Mutex<HashMap<u64, [u8; 32]>>,
        /// Reads served and flushes made; a flush submits every show recorded so far.
        reads: Mutex<Vec<(u64, u32, u32)>>,
        flushes: AtomicU64,
        sent: Mutex<Vec<Arc<Tex>>>,
    }

    impl Backend for Fake {
        type Tex = Tex;
        type Up = Up;
        fn texture(&self, _: &D3D12_RESOURCE_DESC, first: u32) -> Arc<Tex> {
            let t = Arc::new(Tex { id: self.next.fetch_add(1, Relaxed) + 1, first, placed: Default::default(), state: TexState::default() });
            locked(&self.sent).push(t.clone());
            t
        }
        fn place(&self, t: &Arc<Tex>) -> bool {
            let ok = !self.refuse_place.load(Relaxed);
            t.placed.store(ok, Relaxed);
            ok
        }
        fn is_placed(&self, t: &Tex) -> bool {
            t.placed.load(Relaxed)
        }
        fn stage(&self, model: &Streamed<Tex, Up>, landed: Landed<Tex>, _: &Arc<Layout>, _: u32) {
            let pieces: Vec<(u32, u32)> = (landed.new.0..landed.new.1).map(|l| (l, 0)).collect();
            model.detiled(landed, pieces.clone(), Some(Up(pieces)));
        }
        fn stage_loaded(&self, _: &Arc<Tex>, _: &Layout, _: u32, levels: (u32, u32), _: &[u8]) -> Option<Up> {
            Some(Up((levels.0..levels.1).map(|l| (l, 0)).collect()))
        }
        fn read_level(&self, t: &Arc<Tex>, p: &PlainLayout) -> Result<Vec<u8>, ReadError> {
            locked(&self.reads).push((t.id, p.mip, p.slice));
            Ok(vec![t.id as u8; p.size as usize])
        }
        fn keep_bytes(_: &Tex) -> Option<u64> {
            Some(1)
        }
        fn send_now(&self) -> bool {
            self.flushes.fetch_add(1, Relaxed);
            for t in locked(&self.sent).drain(..) {
                t.state.move_shown(Shown::No, Shown::Submitted);
                t.state.move_shown(Shown::Recorded, Shown::Submitted);
            }
            true
        }
    }

    impl Card<Tex> for Fake {
        fn words(&self, t: &Arc<Tex>, first: u32, _: &super::super::holders::Want) -> Option<[u8; 32]> {
            Some([t.id as u8, first as u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])
        }
        fn placeholder(&self, _: &D3D12_RESOURCE_DESC, _: &super::super::holders::Want) -> Option<[u8; 32]> {
            Some([0xEE; 32])
        }
    }

    impl SlotMem for Fake {
        fn read(&self, at: u64) -> [u8; 32] {
            locked(&self.mem).get(&at).copied().unwrap_or([0; 32])
        }
        fn write(&self, at: u64, w: &[u8; 32]) {
            locked(&self.mem).insert(at, *w);
        }
    }

    fn bc7_resource(w: u64, mips: u16) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: w,
            Height: w as u32,
            DepthOrArraySize: 1,
            MipLevels: mips,
            Format: DXGI_FORMAT(98),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        }
    }

    fn range(kind: Kind, first: u32, levels: u32, size: u64) -> Range {
        Range { kind, texinfo: 0x1000, class: 0, desc: [0; 14], first, size, levels, slices: 1, shifted: false }
    }

    fn facade_of() -> Facade<Fake> {
        Facade::new(Fake::default())
    }

    fn take(f: &Facade<Fake>) -> Vec<Op<Tex, Up>> {
        f.take(|_| 1)
    }

    fn describe(ops: &[Op<Tex, Up>]) -> Vec<String> {
        ops.iter()
            .map(|o| match o {
                Op::Upload { upload, .. } => format!("U{:?}", upload.0.iter().map(|p| p.0).collect::<Vec<_>>()),
                Op::Copy { .. } => "C".into(),
                Op::Shows { handle, first, .. } => format!("S{}@{first}", handle & 0xFFFF),
            })
            .collect()
    }

    /// A mip handle goes from hand_out through a read, its landing and issued to an upload and a show.
    #[test]
    fn a_mip_handle_is_handed_out_read_landed_shown_and_taken_through_the_facade() {
        let f = facade_of();
        let resource = bc7_resource(256, 9);
        let size = 256 * 256 + 256 * 256 / 3; // enough: the fake does not cut by it
        let h = f.hand_out(&range(Kind::InPlace, 0, 9, size), &resource);
        assert!(handles::parts(h).is_some());
        assert!(f.views().is_open(h), "hand_out opens the handle in the views registry");
        assert_eq!(f.kind(h), Some(Kind::InPlace));
        // A read lands in the memory the facade gave.
        let at = f.read_into(h, 0, 4096);
        assert!(!at.is_null());
        assert!(f.reads_pending(h));
        let dest = f.destination(at as usize, 4096);
        assert!(matches!(dest, Destination::Buffer(_)));
        // SAFETY: the buffer the facade gave is 4096 bytes at least and nothing else writes it.
        unsafe { std::ptr::write_bytes(at, 7, 4096) };
        f.issued(h);
        assert!(take(&f).is_empty(), "nothing is shown while a read is still to land");
        f.landed(dest, true);
        assert!(!f.reads_pending(h));
        let ops = take(&f);
        assert_eq!(describe(&ops).len(), 2, "{:?}", describe(&ops));
        assert!(matches!(ops[0], Op::Upload { .. }) && matches!(ops[1], Op::Shows { handle, .. } if handle == h));
        assert!(f.model().shown(h).is_some());
    }

    /// The title drops a texture and asks for the same levels: with a store it is shown again with no read, no
    /// texture made and no upload; without one it is read again.
    #[test]
    fn a_texture_asked_again_is_shown_from_the_kept_store_with_no_read() {
        for keep in [false, true] {
            let f = facade_of();
            if keep {
                f.keep(1 << 20);
                f.model().kept_look(Some(Default::default()), std::time::Duration::ZERO);
            }
            let (resource, content) = (bc7_resource(256, 9), Some(Content { path: 3, index: 4 }));
            let r = range(Kind::Whole, 0, 9, 1 << 17);
            let h = f.hand_out_named(&r, &resource, content);
            assert!(f.wants_reads(h));
            let at = f.read_into(h, 0, 4096);
            let dest = f.destination(at as usize, 4096);
            f.issued(h);
            f.landed(dest, true);
            assert_eq!(take(&f).len(), 2);
            f.backend().send_now();
            f.release(h);
            let made = f.backend().next.load(Relaxed);
            let again = f.hand_out_named(&r, &resource, content);
            assert!(again != h && f.views().is_open(again));
            assert_eq!(f.wants_reads(again), !keep);
            assert_eq!(f.views().shown(again).is_some(), keep, "a view of it made now is of the texture, not a placeholder");
            f.issued(again);
            if keep {
                assert_eq!(f.backend().next.load(Relaxed), made, "no texture made");
                assert!(take(&f).is_empty(), "nothing to record");
                assert!(f.model().shown(again).is_some());
            }
        }
    }

    #[test]
    fn a_range_with_no_shape_is_handed_out_with_no_texture_and_counted() {
        let f = facade_of();
        let before = NO_SHAPE.load(Relaxed);
        let bad = D3D12_RESOURCE_DESC { Format: DXGI_FORMAT(0), ..bc7_resource(64, 1) };
        let h = f.hand_out(&range(Kind::Whole, 0, 1, 4096), &bad);
        assert!(handles::parts(h).is_some() && NO_SHAPE.load(Relaxed) > before);
        let at = f.read_into(h, 0, 64);
        let dest = f.destination(at as usize, 64);
        f.issued(h);
        f.landed(dest, true);
        assert!(take(&f).is_empty(), "no texture: its bytes are read and dropped, nothing shows");
    }

    #[test]
    fn release_with_reads_pending_gives_the_handle_back_and_the_late_bytes_are_dropped() {
        let f = facade_of();
        let h = f.hand_out(&range(Kind::InPlace, 0, 9, 1 << 20), &bc7_resource(256, 9));
        let at = f.read_into(h, 0, 4096);
        let dest = f.destination(at as usize, 4096);
        let before = f.model().premises();
        f.release(h);
        assert!(!f.views().is_open(h));
        assert_eq!(f.kind(h), None, "the record is gone");
        let after = f.model().premises();
        assert!(after[super::super::Premise::Unlanded as usize] > before[super::super::Premise::Unlanded as usize], "reads still open are counted");
        f.landed(dest, true);
        assert!(take(&f).is_empty());
        assert_eq!(f.census().handles, 0);
    }

    #[test]
    fn a_loaded_handle_is_born_shown_with_its_upload_and_its_object_is_answered_with_its_title_memory() {
        let f = facade_of();
        let resource = bc7_resource(64, 1);
        let h = f.hand_out_loaded(&range(Kind::Loaded, 0, 1, 4096), &resource, 0x1_2345_0000, &[0; 4096]);
        assert!(handles::parts(h).is_some() && f.is_loaded(h));
        assert!(f.views().is_open(h));
        assert_eq!(describe(&take(&f)).len(), 2);
        assert_eq!(f.at_handle(h), AtHandle::Loaded(0x1_2345_0000));
        let m = f.hand_out(&range(Kind::Whole, 0, 1, 4096), &resource);
        assert_eq!(f.at_handle(m), AtHandle::Mip);
        f.release(h);
        assert_eq!(f.at_handle(h), AtHandle::Dead);
        // A loaded texture the card refuses is the bare bit: the title keeps its memory.
        f.backend().refuse_place.store(true, Relaxed);
        let before = LOADED_REFUSED.load(Relaxed);
        assert_eq!(f.hand_out_loaded(&range(Kind::Loaded, 0, 1, 4096), &resource, 0x2000, &[0; 4096]), handles::HANDLE);
        assert!(LOADED_REFUSED.load(Relaxed) > before);
        assert!(!f.is_loaded(handles::HANDLE) && f.at_handle(handles::HANDLE) == AtHandle::Dead);
    }

    #[test]
    fn a_change_whose_texture_is_not_placed_is_placed_when_issued_and_shows_after_its_read_lands() {
        let f = facade_of();
        let h = f.hand_out(&range(Kind::InPlace, 0, 3, 1 << 16), &bc7_resource(64, 3));
        let at = f.read_into(h, 0, 512);
        let dest = f.destination(at as usize, 512);
        f.landed(dest, true);
        // The read landed before the title said issued: the texture is placed at issued, then the change completes.
        let t = f.model().shown(h);
        assert!(t.is_none());
        f.issued(h);
        let ops = take(&f);
        assert!(ops.iter().any(|o| matches!(o, Op::Shows { handle, .. } if *handle == h)));
        // Refused placement: the change is lost and nothing shows.
        let g = f.hand_out(&range(Kind::InPlace, 0, 3, 1 << 16), &bc7_resource(64, 3));
        f.backend().refuse_place.store(true, Relaxed);
        f.issued(g);
        assert!(take(&f).iter().all(|o| !matches!(o, Op::Shows { handle, .. } if *handle == g)));
    }

    /// A handle with a shown texture, the show not yet submitted (queued ops taken, show recorded).
    fn shown_handle(f: &Facade<Fake>, first: u32) -> u64 {
        let h = f.hand_out(&range(Kind::InPlace, first, 9 - first, 1 << 20), &bc7_resource(256, 9));
        let at = f.read_into(h, 0, 4096);
        let dest = f.destination(at as usize, 4096);
        f.issued(h);
        f.landed(dest, true);
        let ops = take(f);
        assert!(ops.iter().any(|o| matches!(o, Op::Shows { handle, .. } if *handle == h)));
        // The recorder moves the show to Recorded; the fake sends it on `send_now`.
        let (_, t) = f.model().shown(h).expect("shown");
        t.state.move_shown(Shown::No, Shown::Recorded);
        h
    }

    /// a show not on the card sends and reads again.
    #[test]
    fn a_read_of_an_unsent_show_flushes_once_and_reads_again() {
        let f = facade_of();
        let h = shown_handle(&f, 0);
        let (flushed, waits) = (READS_FLUSHED.load(Relaxed), READ_WAITS.load(Relaxed));
        // The recorded show is waited for a bounded time, then refused as unsent, flushed, and read.
        let p = f.level(h, 1, 0).expect("read after the flush");
        assert_eq!(f.backend().flushes.load(Relaxed), 1);
        assert!(READS_FLUSHED.load(Relaxed) > flushed);
        assert!(READ_WAITS.load(Relaxed) > waits);
        assert_eq!((p.layout.mip, p.layout.slice, p.bytes.len() as u64), (1, 0, p.layout.size));
        // Submitted already: no flush.
        let again = f.level(h, 2, 0).expect("read");
        assert_eq!(again.layout.mip, 2);
        assert_eq!(f.backend().flushes.load(Relaxed), 1, "no second flush");
    }

    #[test]
    fn a_read_of_a_dead_handle_a_level_not_held_or_a_slice_past_the_last_is_refused_and_counted() {
        let f = facade_of();
        let h = shown_handle(&f, 2);
        let dead = refused_count(0);
        assert_eq!(f.level(0x4000_0000_0000_0001, 0, 0).unwrap_err(), ReadError::NotShown { handle: 0x4000_0000_0000_0001 });
        assert!(refused_count(0) > dead);
        let held = refused_count(2);
        assert!(matches!(f.level(h, 1, 0), Err(ReadError::NotHeld { level: 1, first: 2, .. })), "title level 1 is below the texture's first");
        assert!(matches!(f.level(h, 9, 0), Err(ReadError::NotHeld { .. })));
        assert!(refused_count(2) >= held + 2);
        assert!(matches!(f.level(h, 2, 1), Err(ReadError::NoSlice { slice: 1, slices: 1 })));
        assert!(f.level_image(h, 1).is_none());
    }

    fn refused_count(i: usize) -> u64 {
        readback::REFUSED[i].load(Relaxed)
    }

    /// kept per handle, dropped when another texture is shown or the handle is released.
    #[test]
    fn level_0_is_cached_per_handle_and_dropped_on_a_new_show_and_on_release() {
        let f = facade_of();
        let h = shown_handle(&f, 0);
        let a = f.cpu_image(h).expect("level 0");
        let reads = locked(&f.backend().reads).len();
        let hits = CACHE_HITS.load(Relaxed);
        let b = f.cpu_image(h).expect("cached");
        assert_eq!(locked(&f.backend().reads).len(), reads, "no second read");
        assert_eq!(CACHE_HITS.load(Relaxed), hits + 1);
        assert!(std::sync::Arc::ptr_eq(&a.bytes, &b.bytes));
        // Another texture shown (the entry names the one it was read from): the entry is stale and is read again.
        let old = f.model().shown(h).expect("shown").1.id;
        assert_eq!(a.bytes[0], old as u8, "read from the shown texture");
        locked(&f.level0).get_mut(&h).expect("kept").0 = old + 1000;
        let reads = locked(&f.backend().reads).len();
        let c = f.cpu_image(h).expect("read again");
        assert_eq!(locked(&f.backend().reads).len(), reads + 1, "the stale entry was not served");
        assert_eq!(c.bytes[0], old as u8);
        assert_eq!(locked(&f.level0).get(&h).map(|e| e.0), Some(old), "and replaced");
        f.release(h);
        assert!(locked(&f.level0).is_empty(), "release drops the entry");
        assert!(f.cpu_image(h).is_none());
    }

    #[test]
    fn a_levels_slices_join_and_memory_start_of_a_mip_handle_is_not_available() {
        let f = facade_of();
        let h = shown_handle(&f, 0);
        let before = NOT_AVAILABLE.load(Relaxed);
        assert!(f.memory_start(h, 16).is_none(), "a mip handle has no title memory");
        assert_eq!(NOT_AVAILABLE.load(Relaxed) - before, 1);
        let img = f.level_image(h, 3).expect("level 3");
        assert_eq!((img.depth, img.rows as u64 * img.row_bytes as u64), (1, img.bytes.len() as u64));
        f.not_read(100);
        assert!(NOT_READ.load(Relaxed) >= 1);
    }

    #[test]
    fn a_loaded_handle_the_field_does_not_name_is_released_and_other_kinds_are_left() {
        let f = facade_of();
        let resource = bc7_resource(64, 1);
        let l = f.hand_out_loaded(&range(Kind::Loaded, 0, 1, 4096), &resource, 0x3000, &[0; 4096]);
        let m = f.hand_out(&range(Kind::Whole, 0, 1, 4096), &resource);
        f.field_names(l, true);
        assert!(f.is_loaded(l), "named: it lives");
        f.field_names(m, false);
        assert!(f.kind(m).is_some(), "a mip handle is left alone");
        f.field_names(l, false);
        assert!(!f.is_loaded(l) && f.kind(l).is_none());
        f.field_names(l, false);
    }

    #[test]
    fn a_prologue_is_sent_when_only_the_stream_has_work() {
        assert!(!sends(false, false, false));
        assert!(sends(false, false, true), "the stream alone sends it");
        assert!(sends(true, false, false) && sends(false, true, false));
    }
}
