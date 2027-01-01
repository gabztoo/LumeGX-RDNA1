//! Views at a handle: what the title's view of a handle reads, now and after each show (`publish_view`,
//! `make_shows`).
//!
//! A title view whose address is a handle is written as the raw words of a view of the handle's **shown** texture, or,
//! while it shows none (or the card cannot make the view), of a **placeholder**: a small zero image of the view's
//! format and shape. A descriptor that names a texture not yet uploaded is never written: a texture is shown only
//! after the recording that uploaded it is submitted ([`Views::show_batch`], called with the shows of
//! `record::Recorded::submitted`). Each written slot is entered in the [`Holders`] map; a show rewrites the slots
//! that hold the handle, and a release puts the placeholder back in them. The title's other writes and its copies come
//! through [`Views::overwrite`] and [`Views::copy_slots`]: a slot with a handle's view changes only under that handle's lock.
//!
//! **Registry:** 64 shards by Fibonacci hash of the handle, `handle -> Entry{shown, order}`. A handle is
//! [`Views::open`]ed when it is handed out and [`Views::release`]d when it is given back; a view or show for any
//! other handle is stale, refused and counted. `Show::order` is monotonic: a show older than the entry's last is late
//! and dropped.
//!
//! **Lock order**: registry shards, several only in number order ([`Views::hold`]), then the holders'
//! shards (leaves), then the slot memory writes. The card (making a view, a placeholder) is asked before the lock is
//! taken, so that under it the views are found made; where a show came in between it is asked under the lock, and must
//! not call back into the same shard. What a shard lock lets go (old textures) is dropped after it. A show on one handle does
//! not block another shard (test `a_show_on_one_handle_does_not_block_publishing_another_shard`).
//!
//! **Old textures** are not held here: dropping a `CardImage` retires it once the card is past the work submitted so
//! far (`tex/image.rs`). Whether a handle that is already showing must wait to show the new texture until the
//! prologue's point retires is the caller's: [`Views::first_shows`] splits the shows for it (step 7).
//!
//! Placeholder views have no distinct MIN_LOD clamp here, so a slot's placeholder words cannot be traced to its
//! handle by the words alone; the holder map is the only trace (`holders.rs`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

use crate::desc::create::NOTHING;
use super::handles;
use super::holders::{Holder, Holders, MISSES, SHARDS, SLOT, Want, passes};
use super::image::{Shown, StreamImage, Texture};
use super::locked;
use super::record::Show;

pub static PUBLISHED: AtomicU64 = AtomicU64::new(0);
/// Views written as a placeholder (the handle shows nothing yet, or the card could not make the view).
pub static PLACEHOLDED: AtomicU64 = AtomicU64::new(0);
/// Views refused: not a handle's shape, generation 0, a buffer, MSAA, levels out of range.
pub static REFUSED_VIEWS: AtomicU64 = AtomicU64::new(0);
/// Views of a handle that is not open (released, or never handed out).
pub static STALE_VIEWS: AtomicU64 = AtomicU64::new(0);
pub static SHOWS_MADE: AtomicU64 = AtomicU64::new(0);
pub static STALE_SHOWS: AtomicU64 = AtomicU64::new(0);
pub static LATE_SHOWS: AtomicU64 = AtomicU64::new(0);
/// A show of the texture the handle already shows.
pub static SAME_SHOWS: AtomicU64 = AtomicU64::new(0);
/// Slots rewritten by a show or release.
pub static REPOINTED: AtomicU64 = AtomicU64::new(0);

/// Why a view at a handle is not published.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Not a handle's exact shape, or generation 0 (names no record).
    NotHandle,
    /// A buffer resource or buffer view.
    Buffer,
    /// A multisampled view.
    Multisampled,
    /// Levels the title texture does not have.
    Levels,
    /// A handle that is not open.
    Stale,
}

/// The card's part: the words of a view (a title slot's 32 bytes), for a texture or a placeholder.
pub trait Card<T> {
    /// The words of a view of `texture` (levels from title level `first`) as `want` asked, `want` in title levels.
    /// `None`: the card cannot make it.
    fn words(&self, texture: &Arc<T>, first: u32, want: &Want) -> Option<[u8; 32]>;
    /// The words of a placeholder view of the shape and format of `resource` and `want`. `None`: none can be made.
    fn placeholder(&self, resource: &D3D12_RESOURCE_DESC, want: &Want) -> Option<[u8; 32]>;
}

/// Title slot memory (the card reads these words in place).
pub trait SlotMem {
    fn read(&self, at: u64) -> [u8; 32];
    fn write(&self, at: u64, words: &[u8; 32]);
    /// `count` slots from `src` to `dst`, as a memmove.
    fn copy(&self, dst: u64, src: u64, count: u64) {
        let moved: Vec<_> = (0..count).map(|i| self.read(src + i * SLOT)).collect();
        for (i, words) in moved.iter().enumerate() {
            self.write(dst + i as u64 * SLOT, words);
        }
    }
}

/// The texture a handle shows, and its first level.
type Seen<T> = Option<(u32, Arc<T>)>;

struct Entry<T> {
    shown: Seen<T>,
    order: u64,
}

fn same<T>(a: &Seen<T>, b: &Seen<T>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some((first, t)), Some((other, u))) => first == other && Arc::ptr_eq(t, u),
        _ => false,
    }
}

/// The words of a view of what a handle shows, or of a placeholder; whether they are the texture's.
fn words_of_view<T>(shown: &Seen<T>, resource: &D3D12_RESOURCE_DESC, want: &Want, card: &impl Card<T>) -> ([u8; 32], bool) {
    match shown.as_ref().and_then(|(first, tex)| card.words(tex, *first, want)) {
        Some(words) => (words, true),
        None => (card.placeholder(resource, want).unwrap_or(NOTHING), false),
    }
}

/// Registry shards locked together, each at its number.
type Held<'a, T> = [Option<MutexGuard<'a, HashMap<u64, Entry<T>>>>; SHARDS];

pub struct Views<T> {
    shards: Box<[Mutex<HashMap<u64, Entry<T>>>]>,
    holders: Holders,
}

impl<T: Texture> Default for Views<T> {
    fn default() -> Self {
        Self::new()
    }
}

fn shard(handle: u64) -> usize {
    super::holders::fib(handle)
}

/// Decodes a placed SRV of `resource` at `address` (the view's address word) into the handle it names: refuses a
/// shape that is not a handle's, generation 0, buffers, multisampled views and levels out of range.
pub fn decode(resource: &D3D12_RESOURCE_DESC, want: &Want, address: u64) -> Result<u64, Refused> {
    let Some((_, generation)) = handles::parts(address) else { return Err(Refused::NotHandle) };
    if generation == 0 {
        return Err(Refused::NotHandle);
    }
    if resource.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER || want.ViewDimension == D3D12_SRV_DIMENSION_BUFFER {
        return Err(Refused::Buffer);
    }
    if want.ViewDimension == D3D12_SRV_DIMENSION_TEXTURE2DMS || want.ViewDimension == D3D12_SRV_DIMENSION_TEXTURE2DMSARRAY || resource.SampleDesc.Count > 1 {
        return Err(Refused::Multisampled);
    }
    if let Some(l) = want_levels(want) {
        let have = u32::from(resource.MipLevels);
        if have != 0 && l.mip >= have {
            return Err(Refused::Levels);
        }
    }
    Ok(address)
}

/// A view's levels, as a description holds them.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Levels {
    pub mip: u32,
    /// `u32::MAX` (or 0): all from `mip`.
    pub mips: u32,
    pub clamp: f32,
}

/// The levels of a texture view description (`None` for a dimension with none).
pub fn want_levels(want: &Want) -> Option<Levels> {
    // SAFETY: the union member the view dimension names.
    unsafe {
        let a = &want.Anonymous;
        Some(match want.ViewDimension {
            D3D12_SRV_DIMENSION_TEXTURE1D => Levels { mip: a.Texture1D.MostDetailedMip, mips: a.Texture1D.MipLevels, clamp: a.Texture1D.ResourceMinLODClamp },
            D3D12_SRV_DIMENSION_TEXTURE1DARRAY => Levels { mip: a.Texture1DArray.MostDetailedMip, mips: a.Texture1DArray.MipLevels, clamp: a.Texture1DArray.ResourceMinLODClamp },
            D3D12_SRV_DIMENSION_TEXTURE2D => Levels { mip: a.Texture2D.MostDetailedMip, mips: a.Texture2D.MipLevels, clamp: a.Texture2D.ResourceMinLODClamp },
            D3D12_SRV_DIMENSION_TEXTURE2DARRAY => Levels { mip: a.Texture2DArray.MostDetailedMip, mips: a.Texture2DArray.MipLevels, clamp: a.Texture2DArray.ResourceMinLODClamp },
            D3D12_SRV_DIMENSION_TEXTURE3D => Levels { mip: a.Texture3D.MostDetailedMip, mips: a.Texture3D.MipLevels, clamp: a.Texture3D.ResourceMinLODClamp },
            D3D12_SRV_DIMENSION_TEXTURECUBE => Levels { mip: a.TextureCube.MostDetailedMip, mips: a.TextureCube.MipLevels, clamp: a.TextureCube.ResourceMinLODClamp },
            D3D12_SRV_DIMENSION_TEXTURECUBEARRAY => Levels { mip: a.TextureCubeArray.MostDetailedMip, mips: a.TextureCubeArray.MipLevels, clamp: a.TextureCubeArray.ResourceMinLODClamp },
            _ => return None,
        })
    }
}

fn set_levels(want: &mut Want, l: Levels) {
    // Writing a union member is safe: the member the view dimension names.
    {
        let dim = want.ViewDimension;
        let a = &mut want.Anonymous;
        match dim {
            D3D12_SRV_DIMENSION_TEXTURE1D => (a.Texture1D.MostDetailedMip, a.Texture1D.MipLevels, a.Texture1D.ResourceMinLODClamp) = (l.mip, l.mips, l.clamp),
            D3D12_SRV_DIMENSION_TEXTURE1DARRAY => (a.Texture1DArray.MostDetailedMip, a.Texture1DArray.MipLevels, a.Texture1DArray.ResourceMinLODClamp) = (l.mip, l.mips, l.clamp),
            D3D12_SRV_DIMENSION_TEXTURE2D => (a.Texture2D.MostDetailedMip, a.Texture2D.MipLevels, a.Texture2D.ResourceMinLODClamp) = (l.mip, l.mips, l.clamp),
            D3D12_SRV_DIMENSION_TEXTURE2DARRAY => (a.Texture2DArray.MostDetailedMip, a.Texture2DArray.MipLevels, a.Texture2DArray.ResourceMinLODClamp) = (l.mip, l.mips, l.clamp),
            D3D12_SRV_DIMENSION_TEXTURE3D => (a.Texture3D.MostDetailedMip, a.Texture3D.MipLevels, a.Texture3D.ResourceMinLODClamp) = (l.mip, l.mips, l.clamp),
            D3D12_SRV_DIMENSION_TEXTURECUBE => (a.TextureCube.MostDetailedMip, a.TextureCube.MipLevels, a.TextureCube.ResourceMinLODClamp) = (l.mip, l.mips, l.clamp),
            D3D12_SRV_DIMENSION_TEXTURECUBEARRAY => (a.TextureCubeArray.MostDetailedMip, a.TextureCubeArray.MipLevels, a.TextureCubeArray.ResourceMinLODClamp) = (l.mip, l.mips, l.clamp),
            _ => {}
        }
    }
}

/// `want` (in title levels) as the same view of a texture whose level 0 is title level `first`: the first level and
/// the clamp move down by `first`; a first level below `first` (levels the texture does not hold) is the texture's
/// level 0, and the count is what is left of the range.
pub fn host_want(want: &Want, first: u32) -> Want {
    let mut w = *want;
    let Some(l) = want_levels(want) else { return w };
    let start = l.mip.max(first);
    let mips = match l.mips {
        0 | u32::MAX => l.mips,
        n => l.mip.saturating_add(n).saturating_sub(start).max(1),
    };
    set_levels(&mut w, Levels { mip: start - first, mips, clamp: (l.clamp - first as f32).max(0.0) });
    w
}

/// A shape a placeholder image has: the view's dimension, not its levels or slices.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Shape {
    D1,
    D2,
    D3,
    Cube,
}

pub fn shape_of(want: &Want) -> Shape {
    match want.ViewDimension {
        D3D12_SRV_DIMENSION_TEXTURE1D | D3D12_SRV_DIMENSION_TEXTURE1DARRAY => Shape::D1,
        D3D12_SRV_DIMENSION_TEXTURE3D => Shape::D3,
        D3D12_SRV_DIMENSION_TEXTURECUBE | D3D12_SRV_DIMENSION_TEXTURECUBEARRAY => Shape::Cube,
        _ => Shape::D2,
    }
}

/// The description of the placeholder image of `format` and `shape`: 2D 64x64, 1D 4096, 3D 32^3, a cube 64x64 with 6
/// faces; one level.
pub fn placeholder_desc(format: DXGI_FORMAT, shape: Shape) -> D3D12_RESOURCE_DESC {
    let (dimension, width, height, depth) = match shape {
        Shape::D1 => (D3D12_RESOURCE_DIMENSION_TEXTURE1D, 4096, 1, 1),
        Shape::D2 => (D3D12_RESOURCE_DIMENSION_TEXTURE2D, 64, 64, 1),
        Shape::D3 => (D3D12_RESOURCE_DIMENSION_TEXTURE3D, 32, 32, 32),
        Shape::Cube => (D3D12_RESOURCE_DIMENSION_TEXTURE2D, 64, 64, 6),
    };
    D3D12_RESOURCE_DESC {
        Dimension: dimension,
        Width: width,
        Height: height,
        DepthOrArraySize: depth,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    }
}

/// Placeholder images, made once for the run, one per (format, shape); they read zero. New ones are
/// listed for the prologue to give a layout and clear ([`Placeholders::take_fresh`], step 7).
pub struct Placeholders<I> {
    made: Mutex<HashMap<(i32, Shape), Option<Arc<I>>>>,
    fresh: Mutex<Vec<Arc<I>>>,
}

impl<I> Default for Placeholders<I> {
    fn default() -> Self {
        Placeholders { made: Mutex::default(), fresh: Mutex::default() }
    }
}

impl<I> Placeholders<I> {
    /// The image for `format` and `shape`, made with `make` the first time (a refusal is remembered: asked once).
    pub fn get(&self, format: DXGI_FORMAT, shape: Shape, make: impl FnOnce(D3D12_RESOURCE_DESC) -> Option<Arc<I>>) -> Option<Arc<I>> {
        let mut made = locked(&self.made);
        if let Some(i) = made.get(&(format.0, shape)) {
            return i.clone();
        }
        let i = make(placeholder_desc(format, shape));
        if let Some(i) = &i {
            locked(&self.fresh).push(i.clone());
        }
        made.insert((format.0, shape), i.clone());
        i
    }

    /// Placeholders made since the last call: they need a layout and zeros before the card reads them.
    pub fn take_fresh(&self) -> Vec<Arc<I>> {
        std::mem::take(&mut *locked(&self.fresh))
    }
}

impl<T: Texture> Views<T> {
    pub fn new() -> Views<T> {
        Views { shards: (0..SHARDS).map(|_| Mutex::default()).collect(), holders: Holders::new() }
    }

    pub fn holders(&self) -> &Holders {
        &self.holders
    }

    /// A handle was handed out: views and shows for it are accepted.
    pub fn open(&self, handle: u64) {
        locked(&self.shards[shard(handle)]).insert(handle, Entry { shown: None, order: 0 });
    }

    /// Whether `handle` is open.
    pub fn is_open(&self, handle: u64) -> bool {
        locked(&self.shards[shard(handle)]).contains_key(&handle)
    }

    /// The texture `handle` shows, and its first level.
    pub fn shown(&self, handle: u64) -> Option<(u32, Arc<T>)> {
        locked(&self.shards[shard(handle)]).get(&handle).and_then(|e| e.shown.clone())
    }

    /// The first answer of `f` for a texture some handle shows.
    pub fn find<R>(&self, mut f: impl FnMut(&Arc<T>) -> Option<R>) -> Option<R> {
        self.shards.iter().find_map(|s| locked(s).values().filter_map(|e| e.shown.as_ref()).find_map(|(_, t)| f(t)))
    }

    /// The shard of the handle whose view `at` holds, as a bit; 0: it holds none.
    fn holder_bit(&self, at: u64) -> u64 {
        self.holders.shard_of(at).map_or(0, |s| 1 << s)
    }

    /// Locks the shards in `mask` (a bit each) and those `held` answers (of the handles whose views the slots in
    /// question hold), in number order, so that no two threads wait for each other. Until they are let go no show,
    /// release, view or copy changes those slots.
    fn hold(&self, mask: u64, held: impl Fn() -> u64) -> Held<'_, T> {
        let mut mask = mask | held();
        loop {
            let locks: Held<'_, T> = std::array::from_fn(|i| (mask >> i & 1 != 0).then(|| locked(&self.shards[i])));
            // A slot can have gone to another handle before the lock was there: then that one's is taken too. (The
            // mask only grows, so this ends.)
            let now = held();
            if now & !mask == 0 {
                return locks;
            }
            drop(locks);
            mask |= now;
        }
    }

    /// The title writes `words`, a view of something else than a handle, into `at`.
    pub fn overwrite(&self, at: u64, words: &[u8; 32], mem: &impl SlotMem) {
        if self.holder_bit(at) == 0 {
            return mem.write(at, words);
        }
        // A show that has found the slot must be done with it, or it would write its texture over these words.
        let locks = self.hold(0, || self.holder_bit(at));
        self.holders.forget(at);
        mem.write(at, words);
        drop(locks);
    }

    /// The title copies `count` slots from `src` to `dst`: the bytes, and with them which handles' views they are.
    pub fn copy_slots(&self, dst: u64, src: u64, count: u64, mem: &impl SlotMem) {
        if self.holders.is_empty() {
            return mem.copy(dst, src, count);
        }
        for (from, n) in passes(dst, src, count, SLOT) {
            let (dst, src) = (dst + from * SLOT, src + from * SLOT);
            let held = || (0..n).fold(0, |bits, i| bits | self.holder_bit(src + i * SLOT) | self.holder_bit(dst + i * SLOT));
            if held() == 0 {
                mem.copy(dst, src, n);
                continue;
            }
            let locks = self.hold(0, held);
            mem.copy(dst, src, n);
            self.holders.carry(dst, src, n, SLOT);
            drop(locks);
        }
    }

    /// The view the title made of `resource` as `want`, at `address` (a handle), into the slot `at`: written with the
    /// words of the shown texture's view, or the placeholder's, and entered in the holder map. `Err`: refused; a null
    /// slot is written and the slot's old entry dropped.
    pub fn publish(&self, resource: &D3D12_RESOURCE_DESC, want: &Want, address: u64, at: u64, mem: &impl SlotMem, card: &impl Card<T>) -> Result<[u8; 32], Refused> {
        let refuse = |why: Refused| {
            match why {
                Refused::Stale => STALE_VIEWS.fetch_add(1, Relaxed),
                _ => REFUSED_VIEWS.fetch_add(1, Relaxed),
            };
            self.overwrite(at, &NOTHING, mem);
            Err(why)
        };
        let handle = match decode(resource, want, address) {
            Ok(h) => h,
            Err(why) => return refuse(why),
        };
        // The card is asked before the locks are taken; what it says holds if the handle still shows the same under them.
        let seen = locked(&self.shards[shard(handle)]).get(&handle).map(|e| e.shown.clone());
        let Some(seen) = seen else { return refuse(Refused::Stale) };
        let mut made = words_of_view(&seen, resource, want, card);
        // The write and the holder entry under the locks of this handle and of the one the slot held: no show of
        // either falls between them.
        let locks = self.hold(1 << shard(handle), || self.holder_bit(at));
        let Some(e) = locks[shard(handle)].as_ref().and_then(|entries| entries.get(&handle)) else {
            drop(locks);
            return refuse(Refused::Stale);
        };
        if !same(&e.shown, &seen) {
            made = words_of_view(&e.shown, resource, want, card);
        }
        let (words, of_texture) = made;
        let count = if of_texture { &PUBLISHED } else { &PLACEHOLDED };
        count.fetch_add(1, Relaxed);
        mem.write(at, &words);
        self.holders.set(at, Holder { handle, words, want: *want, resource: *resource });
        drop(locks);
        Ok(words)
    }

    /// Splits `shows` into those whose handle shows nothing yet (made right after submit) and the rest (made when
    /// the prologue's point retires), each in their order.
    pub fn first_shows(&self, shows: Vec<Show<T>>) -> (Vec<Show<T>>, Vec<Show<T>>) {
        shows.into_iter().partition(|s| locked(&self.shards[shard(s.handle)]).get(&s.handle).is_none_or(|e| e.shown.is_none()))
    }

    /// Makes `shows` (each in order): the handle shows the texture and every slot that holds it is rewritten.
    /// Stale (handle not open) and late (older than the last) shows are dropped.
    pub fn show_batch(&self, shows: Vec<Show<T>>, mem: &impl SlotMem, card: &impl Card<T>) {
        let mut let_go: Vec<Arc<T>> = Vec::new();
        for show in shows {
            // The views its slots need are made here, before the lock; under it they are only looked up.
            let shown = Some((show.first, show.texture.clone()));
            for (_, h) in self.holders.of(show.handle) {
                words_of_view(&shown, &h.resource, &h.want, card);
            }
            let mut entries = locked(&self.shards[shard(show.handle)]);
            let Some(e) = entries.get_mut(&show.handle) else {
                STALE_SHOWS.fetch_add(1, Relaxed);
                continue;
            };
            if show.order <= e.order {
                LATE_SHOWS.fetch_add(1, Relaxed);
                continue;
            }
            e.order = show.order;
            show.texture.state().move_shown(Shown::Submitted, Shown::Made);
            if e.shown.as_ref().is_some_and(|(first, t)| Arc::ptr_eq(t, &show.texture) && *first == show.first) {
                SAME_SHOWS.fetch_add(1, Relaxed);
                continue;
            }
            SHOWS_MADE.fetch_add(1, Relaxed);
            let old = std::mem::replace(&mut e.shown, shown);
            for (at, h) in self.holders.of(show.handle) {
                if mem.read(at) != h.words {
                    // The title wrote this slot by a path we did not see.
                    MISSES.fetch_add(1, Relaxed);
                    crate::obj::once!(warn, "lgx stream: a slot held by a handle no longer holds the words we wrote (U3: a table write outside the device copies?)");
                    self.holders.drop_slot(at, show.handle);
                    continue;
                }
                let (words, _) = words_of_view(&e.shown, &h.resource, &h.want, card);
                mem.write(at, &words);
                self.holders.rewritten(at, show.handle, words);
                REPOINTED.fetch_add(1, Relaxed);
            }
            drop(entries);
            // Dropped after the lock: its image retires with the work submitted so far.
            let_go.extend(old.map(|(_, t)| t));
        }
    }

    /// The handle is given back: its slots read a placeholder from now on (until the title writes them again), and
    /// its texture goes (retired by its drop, after the lock).
    pub fn release(&self, handle: u64, mem: &impl SlotMem, card: &impl Card<T>) {
        // (Made before the lock, as in a show.)
        for (_, h) in self.holders.of(handle) {
            card.placeholder(&h.resource, &h.want);
        }
        let mut entries = locked(&self.shards[shard(handle)]);
        let Some(e) = entries.remove(&handle) else { return };
        for (at, h) in self.holders.of(handle) {
            if mem.read(at) == h.words {
                mem.write(at, &card.placeholder(&h.resource, &h.want).unwrap_or(NOTHING));
                REPOINTED.fetch_add(1, Relaxed);
            } else {
                MISSES.fetch_add(1, Relaxed);
            }
            self.holders.drop_slot(at, handle);
        }
        drop(entries);
        drop(e);
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The card: real views over `CardImage`, and the title's slot memory.

/// The placeholder images of the run.
fn placeholders() -> &'static Placeholders<StreamImage> {
    static P: OnceLock<Placeholders<StreamImage>> = OnceLock::new();
    P.get_or_init(Placeholders::default)
}

/// Placeholder images made since the last call, for the prologue to give a layout and zeros (step 7).
pub fn take_fresh_placeholders() -> Vec<Arc<StreamImage>> {
    placeholders().take_fresh()
}

/// Views over the card's images (`desc::create::srv_slot`, the placed-view writer's own).
pub struct VkCard;

impl Card<StreamImage> for VkCard {
    fn words(&self, texture: &Arc<StreamImage>, first: u32, want: &Want) -> Option<[u8; 32]> {
        let img = texture.card()?;
        let w = crate::desc::create::srv_slot(img, Some(&host_want(want, first)));
        (w != NOTHING).then_some(w)
    }

    fn placeholder(&self, resource: &D3D12_RESOURCE_DESC, want: &Want) -> Option<[u8; 32]> {
        let shape = shape_of(want);
        let tex = placeholders().get(resource.Format, shape, |desc| Some(StreamImage::new(desc, 0)))?;
        let img = tex.card()?;
        // One level: the clamp and level range of the title's view are not for it.
        let mut w = *want;
        set_levels(&mut w, Levels { mip: 0, mips: 1, clamp: 0.0 });
        let words = crate::desc::create::srv_slot(img, Some(&w));
        (words != NOTHING).then_some(words)
    }
}

/// The title's slot memory, written where the card reads it.
pub struct TitleSlots;

impl SlotMem for TitleSlots {
    fn read(&self, at: u64) -> [u8; 32] {
        // SAFETY: `at` is a slot we wrote (a holder entry), 32 bytes of a title descriptor heap.
        unsafe { (at as *const [u8; 32]).read_unaligned() }
    }

    fn write(&self, at: u64, words: &[u8; 32]) {
        crate::desc::slots::writing(at, "stream");
        // SAFETY: as above.
        unsafe { (at as *mut [u8; 32]).write_unaligned(*words) };
        crate::mem::written(at, 32);
    }
}

/// The same memory for the title's own writes and copies, whose callers check the pool. What was written is told of
/// here, under the locks of the write: told of after them, the card's copy could get the old words behind the new ones
/// of a show, and go on naming a texture that is gone.
struct Bytes;

impl SlotMem for Bytes {
    fn read(&self, at: u64) -> [u8; 32] {
        TitleSlots.read(at)
    }

    fn write(&self, at: u64, words: &[u8; 32]) {
        // SAFETY: a title view handle is the address of a 32-byte slot of one of its descriptor heaps.
        unsafe { (at as *mut [u8; 32]).write_unaligned(*words) };
        crate::mem::written(at, 32);
    }

    fn copy(&self, dst: u64, src: u64, count: u64) {
        // SAFETY: the title's slots; the ranges may overlap (memmove).
        unsafe { std::ptr::copy(src as *const u8, dst as *mut u8, (count * SLOT) as usize) };
        crate::mem::written(dst, count * SLOT);
    }
}

/// The views of the run (the facade's).
pub fn views() -> &'static Views<StreamImage> {
    super::facade::facade().views()
}

/// Device 0x230 for a view at a handle: the slot `slot` is written (a null slot if the view
/// is refused). True if a view or a placeholder was written.
pub fn publish_view(resource: &D3D12_RESOURCE_DESC, want: &Want, address: u64, slot: u64) -> bool {
    views().publish(resource, want, address, slot, &TitleSlots, &VkCard).is_ok()
}

/// Makes the shows a submitted recording returned (`record::Recorded::submitted`): the handles show their textures and
/// every slot that holds them is rewritten. The caller splits them with
/// [`Views::first_shows`] and makes the rest when the prologue's point retires (step 7).
pub fn make_shows(shows: Vec<super::record::Show<StreamImage>>) {
    views().show_batch(shows, &TitleSlots, &VkCard);
}

/// `1`: the slots of the title's big view heap are kept by number ([`Holders::number`]).
const SLOT_TABLE: &str = "LGX_SLOT_TABLE";

/// The title made its view heap of `count` slots at `first`, in memory of its own.
pub fn title_heap(first: u64, count: u32) {
    if super::enabled() && larp_core::switch::on(SLOT_TABLE) {
        views().holders().number(first, count);
    }
}

/// Writes a view of something other than a handle into `slot`.
pub fn write_slot(slot: u64, words: &[u8; 32]) {
    views().overwrite(slot, words, &Bytes);
}

/// Moves `count` view slots from `src` to `dst`, as a memmove.
pub fn copy_slots(dst: u64, src: u64, count: u64) {
    views().copy_slots(dst, src, count, &Bytes);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::image::TexState;

    struct Tex {
        id: u64,
        state: TexState,
    }

    impl Texture for Tex {
        fn state(&self) -> &TexState {
            &self.state
        }
        fn id(&self) -> u64 {
            self.id
        }
    }

    fn tex(id: u64) -> Arc<Tex> {
        Arc::new(Tex { id, state: TexState::default() })
    }

    /// Words of a texture's view: its id, the first level it holds, the view's first level and count.
    fn words_of(t: &Tex, first: u32, want: &Want) -> [u8; 32] {
        let l = want_levels(want).unwrap_or(Levels { mip: 0, mips: 0, clamp: 0.0 });
        let mut w = [0u8; 32];
        w[0] = t.id as u8;
        w[1] = first as u8;
        w[2] = l.mip as u8;
        w[3] = l.mips as u8;
        w
    }

    const PLACEHOLDER: [u8; 32] = [0xEE; 32];

    #[derive(Default)]
    struct FakeCard {
        /// Texture ids the card cannot make a view of.
        cannot: Mutex<Vec<u64>>,
    }

    impl Card<Tex> for FakeCard {
        fn words(&self, t: &Arc<Tex>, first: u32, want: &Want) -> Option<[u8; 32]> {
            (!locked(&self.cannot).contains(&t.id)).then(|| words_of(t, first, &host_want(want, first)))
        }
        fn placeholder(&self, _: &D3D12_RESOURCE_DESC, _: &Want) -> Option<[u8; 32]> {
            Some(PLACEHOLDER)
        }
    }

    #[derive(Default)]
    struct Mem(Mutex<HashMap<u64, [u8; 32]>>);

    impl SlotMem for Mem {
        fn read(&self, at: u64) -> [u8; 32] {
            locked(&self.0).get(&at).copied().unwrap_or([0; 32])
        }
        fn write(&self, at: u64, words: &[u8; 32]) {
            locked(&self.0).insert(at, *words);
        }
    }

    fn want2d(mip: u32, mips: u32) -> Want {
        let mut w = Want { ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D, ..Default::default() };
        set_levels(&mut w, Levels { mip, mips, clamp: 0.0 });
        w
    }

    fn resource(mips: u16) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 256,
            Height: 256,
            DepthOrArraySize: 1,
            MipLevels: mips,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        }
    }

    fn show(order: u64, handle: u64, first: u32, t: &Arc<Tex>) -> Show<Tex> {
        t.state().move_shown(Shown::No, Shown::Submitted);
        Show { order, handle, first, texture: t.clone() }
    }

    fn h(i: u32) -> u64 {
        handles::handle_of(i, 1)
    }

    fn rig() -> (Views<Tex>, Mem, FakeCard) {
        (Views::new(), Mem::default(), FakeCard::default())
    }

    #[test]
    fn a_view_is_of_the_levels_the_texture_holds_in_its_own() {
        // The title asks for levels 3..7 of a texture that holds from level 2: its levels 1..5.
        let w = host_want(&want2d(3, 4), 2);
        assert_eq!(want_levels(&w), Some(Levels { mip: 1, mips: 4, clamp: 0.0 }));
        // A view of levels below what is held: the texture's level 0, the count of what remains of the range.
        let w = host_want(&want2d(0, 5), 2);
        assert_eq!(want_levels(&w), Some(Levels { mip: 0, mips: 3, clamp: 0.0 }));
        let w = host_want(&want2d(1, 1), 3);
        assert_eq!(want_levels(&w), Some(Levels { mip: 0, mips: 1, clamp: 0.0 }), "never an empty range");
        // All levels stay all.
        let w = host_want(&want2d(0, u32::MAX), 2);
        assert_eq!(want_levels(&w), Some(Levels { mip: 0, mips: u32::MAX, clamp: 0.0 }));
        // First 0 changes nothing.
        assert_eq!(want_levels(&host_want(&want2d(2, 3), 0)), Some(Levels { mip: 2, mips: 3, clamp: 0.0 }));
    }

    #[test]
    fn the_clamp_is_shifted_with_the_levels() {
        let mut w = want2d(0, u32::MAX);
        set_levels(&mut w, Levels { mip: 0, mips: u32::MAX, clamp: 4.5 });
        assert_eq!(want_levels(&host_want(&w, 2)).map(|l| l.clamp), Some(2.5));
        assert_eq!(want_levels(&host_want(&w, 6)).map(|l| l.clamp), Some(0.0), "never below 0");
    }

    #[test]
    fn decode_refuses_what_a_view_at_a_handle_may_not_be() {
        let r = resource(8);
        let w = want2d(0, 4);
        assert_eq!(decode(&r, &w, h(5)), Ok(h(5)));
        assert_eq!(decode(&r, &w, 0x1_0000_0000), Err(Refused::NotHandle), "an address");
        assert_eq!(decode(&r, &w, handles::handle_of(5, 0)), Err(Refused::NotHandle), "generation 0 names no record");
        assert_eq!(decode(&r, &w, h(5) | 1 << 61), Err(Refused::NotHandle), "bits that are not a handle's");
        let buffer = D3D12_RESOURCE_DESC { Dimension: D3D12_RESOURCE_DIMENSION_BUFFER, ..r };
        assert_eq!(decode(&buffer, &w, h(5)), Err(Refused::Buffer));
        let view = Want { ViewDimension: D3D12_SRV_DIMENSION_BUFFER, ..w };
        assert_eq!(decode(&r, &view, h(5)), Err(Refused::Buffer));
        let ms = Want { ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2DMS, ..w };
        assert_eq!(decode(&r, &ms, h(5)), Err(Refused::Multisampled));
        assert_eq!(decode(&r, &want2d(8, 1), h(5)), Err(Refused::Levels), "level 8 of 8");
        assert_eq!(decode(&r, &want2d(7, 1), h(5)), Ok(h(5)));
        assert_eq!(decode(&resource(0), &want2d(20, 1), h(5)), Ok(h(5)), "a texture with an unset chain has any");
    }

    #[test]
    fn a_view_before_the_first_texture_is_a_placeholder_until_it() {
        let (v, mem, card) = rig();
        v.open(h(1));
        let w = want2d(0, 4);
        assert_eq!(v.publish(&resource(8), &w, h(1), 0x1000, &mem, &card), Ok(PLACEHOLDER));
        assert_eq!(mem.read(0x1000), PLACEHOLDER);
        assert_eq!(v.holders().of(h(1)).len(), 1);
        // The first show writes the texture's view into the slot, with its levels.
        let t = tex(7);
        v.show_batch(vec![show(1, h(1), 2, &t)], &mem, &card);
        assert_eq!(mem.read(0x1000), words_of(&t, 2, &host_want(&w, 2)));
        assert_eq!(mem.read(0x1000)[..4], [7, 2, 0, 2], "levels 2..4 of the title are the texture's 0..2");
        // A view published after it is of the texture at once.
        assert_eq!(v.publish(&resource(8), &w, h(1), 0x1020, &mem, &card), Ok(words_of(&t, 2, &host_want(&w, 2))));
    }

    #[test]
    fn a_show_repoints_every_slot_that_shows_the_handle() {
        let (v, mem, card) = rig();
        v.open(h(1));
        v.open(h(2));
        let r = resource(8);
        v.publish(&r, &want2d(0, 8), h(1), 0x1000, &mem, &card).unwrap();
        v.publish(&r, &want2d(2, 3), h(1), 0x1020, &mem, &card).unwrap();
        v.publish(&r, &want2d(0, 8), h(2), 0x2000, &mem, &card).unwrap();
        let (a, b) = (tex(1), tex(2));
        v.show_batch(vec![show(1, h(1), 0, &a)], &mem, &card);
        assert_eq!(mem.read(0x1000), words_of(&a, 0, &want2d(0, 8)));
        assert_eq!(mem.read(0x1020), words_of(&a, 0, &want2d(2, 3)), "each slot keeps its own levels");
        assert_eq!(mem.read(0x2000), PLACEHOLDER, "another handle's slot is not touched");
        // A later texture of the handle replaces the first in both.
        v.show_batch(vec![show(2, h(1), 1, &b)], &mem, &card);
        assert_eq!(mem.read(0x1000), words_of(&b, 1, &host_want(&want2d(0, 8), 1)));
        assert_eq!(mem.read(0x1020), words_of(&b, 1, &host_want(&want2d(2, 3), 1)));
        assert_eq!(mem.read(0x2000), PLACEHOLDER);
        assert_eq!(v.shown(h(1)).map(|(f, t)| (f, t.id)), Some((1, 2)));
        assert_eq!(a.state().shown(), Shown::Made);
    }

    #[test]
    fn a_slot_the_title_wrote_since_is_not_rewritten_and_is_counted() {
        let (v, mem, card) = rig();
        v.open(h(1));
        v.publish(&resource(8), &want2d(0, 8), h(1), 0x1000, &mem, &card).unwrap();
        v.publish(&resource(8), &want2d(0, 8), h(1), 0x1020, &mem, &card).unwrap();
        let before = MISSES.load(Relaxed);
        // The title copies other words into the first slot by a path we did not see.
        mem.write(0x1000, &[0x77; 32]);
        v.show_batch(vec![show(1, h(1), 0, &tex(3))], &mem, &card);
        assert_eq!(mem.read(0x1000), [0x77; 32], "not overwritten");
        assert_eq!(mem.read(0x1020)[0], 3);
        assert!(MISSES.load(Relaxed) > before);
        assert_eq!(v.holders().of(h(1)).len(), 1, "the slot is no longer held");
    }

    #[test]
    fn a_non_handle_write_and_a_descriptor_copy_keep_the_slots_the_map_names_true() {
        let (v, mem, card) = rig();
        v.open(h(1));
        v.publish(&resource(8), &want2d(0, 8), h(1), 0x1000, &mem, &card).unwrap();
        // The title copies the slot to 0x3000; then overwrites the original with a buffer view.
        v.copy_slots(0x3000, 0x1000, 1, &mem);
        v.overwrite(0x1000, &[9; 32], &mem);
        let t = tex(4);
        v.show_batch(vec![show(1, h(1), 0, &t)], &mem, &card);
        assert_eq!(mem.read(0x1000), [9; 32], "the overwritten slot is the title's");
        assert_eq!(mem.read(0x3000)[0], 4, "the copy of the view follows the handle");
    }

    #[test]
    fn a_show_of_a_handle_released_is_left_alone() {
        let (v, mem, card) = rig();
        v.open(h(1));
        v.publish(&resource(8), &want2d(0, 8), h(1), 0x1000, &mem, &card).unwrap();
        v.release(h(1), &mem, &card);
        let before = STALE_SHOWS.load(Relaxed);
        v.show_batch(vec![show(1, h(1), 0, &tex(5))], &mem, &card);
        assert!(STALE_SHOWS.load(Relaxed) > before);
        assert_eq!(mem.read(0x1000), PLACEHOLDER, "the released handle's slot reads the placeholder");
        assert!(!v.is_open(h(1)) && v.holders().is_empty());
    }

    #[test]
    fn a_released_handles_slots_go_back_to_the_placeholder() {
        let (v, mem, card) = rig();
        v.open(h(1));
        v.publish(&resource(8), &want2d(0, 8), h(1), 0x1000, &mem, &card).unwrap();
        v.publish(&resource(8), &want2d(0, 8), h(1), 0x1020, &mem, &card).unwrap();
        v.show_batch(vec![show(1, h(1), 0, &tex(6))], &mem, &card);
        assert_eq!(mem.read(0x1000)[0], 6);
        // The title wrote one of the slots itself before the release.
        v.holders().forget(0x1020);
        mem.write(0x1020, &[1; 32]);
        v.release(h(1), &mem, &card);
        assert_eq!(mem.read(0x1000), PLACEHOLDER);
        assert_eq!(mem.read(0x1020), [1; 32], "a slot that is not ours is left");
        assert!(v.shown(h(1)).is_none());
    }

    #[test]
    fn a_stale_handle_at_a_view_is_refused_with_a_null_slot_and_counted() {
        let (v, mem, card) = rig();
        v.open(h(1));
        v.publish(&resource(8), &want2d(0, 8), h(1), 0x1000, &mem, &card).unwrap();
        v.release(h(1), &mem, &card);
        let before = STALE_VIEWS.load(Relaxed);
        mem.write(0x1000, &[4; 32]);
        assert_eq!(v.publish(&resource(8), &want2d(0, 8), h(1), 0x1000, &mem, &card), Err(Refused::Stale));
        assert!(STALE_VIEWS.load(Relaxed) > before);
        assert_eq!(mem.read(0x1000), NOTHING, "a null slot, never a view of a texture that is gone");
        assert!(v.holders().is_empty());
        // Never handed out, and not a handle at all.
        assert_eq!(v.publish(&resource(8), &want2d(0, 8), h(9), 0x1040, &mem, &card), Err(Refused::Stale));
        let before = REFUSED_VIEWS.load(Relaxed);
        assert_eq!(v.publish(&resource(8), &want2d(0, 8), 0x4000, 0x1040, &mem, &card), Err(Refused::NotHandle));
        assert!(REFUSED_VIEWS.load(Relaxed) > before);
    }

    #[test]
    fn a_view_the_card_cannot_make_again_goes_back_to_the_placeholder() {
        let (v, mem, card) = rig();
        v.open(h(1));
        let w = want2d(0, 8);
        v.publish(&resource(8), &w, h(1), 0x1000, &mem, &card).unwrap();
        v.show_batch(vec![show(1, h(1), 0, &tex(1))], &mem, &card);
        assert_eq!(mem.read(0x1000)[0], 1);
        locked(&card.cannot).push(2);
        v.show_batch(vec![show(2, h(1), 0, &tex(2))], &mem, &card);
        assert_eq!(mem.read(0x1000), PLACEHOLDER);
        // A new view of a handle showing a texture the card cannot view is a placeholder too.
        assert_eq!(v.publish(&resource(8), &w, h(1), 0x1020, &mem, &card), Ok(PLACEHOLDER));
    }

    #[test]
    fn a_show_retiring_after_a_later_one_of_its_handle_is_left_alone() {
        let (v, mem, card) = rig();
        v.open(h(1));
        v.publish(&resource(8), &want2d(0, 8), h(1), 0x1000, &mem, &card).unwrap();
        let (a, b) = (tex(1), tex(2));
        // Shows of one handle made out of order: the later one first.
        let late_before = LATE_SHOWS.load(Relaxed);
        v.show_batch(vec![show(5, h(1), 0, &b), show(3, h(1), 0, &a)], &mem, &card);
        assert_eq!(mem.read(0x1000)[0], 2);
        assert!(LATE_SHOWS.load(Relaxed) > late_before);
        assert_eq!(v.shown(h(1)).map(|(_, t)| t.id), Some(2));
    }

    #[test]
    fn the_same_texture_shown_again_changes_nothing() {
        let (v, mem, card) = rig();
        v.open(h(1));
        v.publish(&resource(8), &want2d(0, 8), h(1), 0x1000, &mem, &card).unwrap();
        let a = tex(1);
        v.show_batch(vec![show(1, h(1), 0, &a)], &mem, &card);
        // A slot the title cleared in the meantime stays cleared: an unchanged show rewrites nothing.
        v.holders().forget(0x1000);
        mem.write(0x1000, &[8; 32]);
        let before = SAME_SHOWS.load(Relaxed);
        v.show_batch(vec![show(2, h(1), 0, &a)], &mem, &card);
        assert!(SAME_SHOWS.load(Relaxed) > before);
        assert_eq!(mem.read(0x1000), [8; 32]);
    }

    #[test]
    fn the_first_shows_are_those_of_handles_that_show_nothing_yet() {
        let (v, mem, card) = rig();
        v.open(h(1));
        v.open(h(2));
        v.show_batch(vec![show(1, h(1), 0, &tex(1))], &mem, &card);
        let (first, rest) = v.first_shows(vec![show(2, h(1), 0, &tex(2)), show(3, h(2), 0, &tex(3)), show(4, h(7), 0, &tex(4))]);
        let orders = |s: &[Show<Tex>]| s.iter().map(|s| s.order).collect::<Vec<_>>();
        assert_eq!(orders(&first), vec![3, 4], "a handle not open shows nothing, and its show is dropped when made");
        assert_eq!(orders(&rest), vec![2]);
    }

    #[test]
    fn a_show_on_one_handle_does_not_block_publishing_another_shard() {
        // The card is called under the shard lock of the handle being shown: from it, publish another handle.
        struct Reentrant<'a> {
            v: &'a Views<Tex>,
            mem: &'a Mem,
            other: u64,
            done: Mutex<Option<Result<[u8; 32], Refused>>>,
        }
        impl Card<Tex> for Reentrant<'_> {
            fn words(&self, t: &Arc<Tex>, first: u32, want: &Want) -> Option<[u8; 32]> {
                let inner = FakeCard::default();
                *locked(&self.done) = Some(self.v.publish(&resource(8), &want2d(0, 8), self.other, 0x9000, self.mem, &inner));
                Some(words_of(t, first, want))
            }
            fn placeholder(&self, _: &D3D12_RESOURCE_DESC, _: &Want) -> Option<[u8; 32]> {
                Some(PLACEHOLDER)
            }
        }
        let (v, mem) = (Views::<Tex>::new(), Mem::default());
        let a = h(1);
        let b = (2..).map(h).find(|&x| shard(x) != shard(a)).unwrap();
        v.open(a);
        v.open(b);
        v.publish(&resource(8), &want2d(0, 8), a, 0x1000, &mem, &FakeCard::default()).unwrap();
        let card = Reentrant { v: &v, mem: &mem, other: b, done: Mutex::new(None) };
        v.show_batch(vec![show(1, a, 0, &tex(1))], &mem, &card);
        assert_eq!(*locked(&card.done), Some(Ok(PLACEHOLDER)), "another shard's view was published during the show");
    }

    /// Slot memory whose title writes and copies take a while, and say when they have begun.
    struct Slow<'a>(&'a Mem, std::sync::mpsc::Sender<()>);

    impl SlotMem for Slow<'_> {
        fn read(&self, at: u64) -> [u8; 32] {
            self.0.read(at)
        }
        fn write(&self, at: u64, words: &[u8; 32]) {
            self.1.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(30));
            self.0.write(at, words);
        }
    }

    /// A show that comes while the title copies or writes a slot of the handle, bytes read and not yet written: the copy
    /// ends with the new texture and is still followed, and the written slot stays the title's.
    #[test]
    fn a_show_in_the_middle_of_a_copy_or_a_write_lies_after_it() {
        let (v, mem, card) = rig();
        v.open(h(1));
        let w = want2d(0, 8);
        v.publish(&resource(8), &w, h(1), 0x1000, &mem, &card).unwrap();
        v.show_batch(vec![show(1, h(1), 0, &tex(1))], &mem, &card);
        let during = |order: u64, id: u64, title: &dyn Fn(&Slow)| {
            let (said, begun) = std::sync::mpsc::channel();
            std::thread::scope(|s| {
                let (v, mem, card) = (&v, &mem, &card);
                s.spawn(move || {
                    begun.recv().unwrap();
                    v.show_batch(vec![show(order, h(1), 0, &tex(id))], mem, card);
                });
                title(&Slow(mem, said));
            });
        };
        during(2, 2, &|slow| v.copy_slots(0x3000, 0x1000, 1, slow));
        assert_eq!((mem.read(0x1000)[0], mem.read(0x3000)[0]), (2, 2), "both slots have the texture shown last");
        assert_eq!(v.holders().of(h(1)).len(), 2);
        during(3, 3, &|slow| v.overwrite(0x3000, &[9; 32], slow));
        assert_eq!((mem.read(0x1000)[0], mem.read(0x3000)), (3, [9; 32]), "the title's own words stay");
        assert_eq!(v.holders().of(h(1)).len(), 1);
    }

    /// One thread copies and overwrites slots of a handle, one shows it: at the end every slot has the last texture.
    #[test]
    fn copies_and_shows_of_one_handle_on_two_threads_leave_no_old_texture() {
        const ROUNDS: u64 = 100_000;
        for numbered in [0, 3, 8] {
            let (v, mem, card) = rig();
            if numbered > 0 {
                v.holders().number(0x1000, numbered);
            }
            copies_against_shows(&v, &mem, &card, ROUNDS);
        }
    }

    fn copies_against_shows(v: &Views<Tex>, mem: &Mem, card: &FakeCard, rounds: u64) {
        let slot = |i: u64| 0x1000 + i * SLOT;
        v.open(h(1));
        let w = want2d(0, 8);
        v.publish(&resource(8), &w, h(1), slot(0), mem, card).unwrap();
        let textures = [tex(1), tex(2)];
        std::thread::scope(|s| {
            s.spawn(|| {
                for k in 0..rounds {
                    v.show_batch(vec![show(k + 1, h(1), 0, &textures[(k % 2) as usize])], mem, card);
                }
            });
            s.spawn(|| {
                for k in 0..rounds {
                    v.copy_slots(slot(1 + k % 3), slot(0), 1, mem);
                    v.copy_slots(slot(2), slot(1), 3, mem);
                    v.overwrite(slot(1 + k % 4), &[9; 32], mem);
                }
                (1..5).for_each(|i| v.copy_slots(slot(i), slot(0), 1, mem));
            });
        });
        let last = words_of(&textures[((rounds - 1) % 2) as usize], 0, &w);
        for i in 0..5 {
            assert_eq!(mem.read(slot(i)), last, "slot {i}");
        }
        assert_eq!(v.holders().of(h(1)).len(), 5, "every slot is still followed");
    }

    /// Random calls against a plain model of the slots: the memory and whose view each slot holds agree after every one.
    #[test]
    fn random_writes_copies_shows_and_releases_agree_with_a_plain_model() {
        // In the map; by number; and a heap by number beside one in the map, with copies from one to the other.
        for numbered in [0, 96, 40] {
            let (v, mem, card) = rig();
            if numbered > 0 {
                v.holders().number(0x1000, numbered);
            }
            against_a_model(&v, &mem, &card, 0x9E37_79B9);
        }
    }

    fn against_a_model(v: &Views<Tex>, mem: &Mem, card: &FakeCard, seed: u64) {
        const SLOTS: u64 = 96;
        const HANDLES: u64 = 5;
        let at = |i: u64| 0x1000 + i * SLOT;
        let r = resource(8);
        // A slot: the title's own words, or a handle's view.
        #[derive(Clone, Copy)]
        enum Has {
            Words([u8; 32]),
            View(u64, Want),
        }
        let mut slots = [Has::Words([0; 32]); SLOTS as usize];
        let mut shown: [Seen<Tex>; HANDLES as usize] = Default::default();
        let mut state = seed;
        let mut random = |below: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % below
        };
        (0..HANDLES).for_each(|k| v.open(h(k as u32)));
        for round in 1..=20_000u64 {
            let (i, k) = (random(SLOTS), random(HANDLES));
            match random(8) {
                0 | 1 => {
                    let words = [0x80 | random(100) as u8; 32];
                    v.overwrite(at(i), &words, mem);
                    slots[i as usize] = Has::Words(words);
                }
                2 | 3 => {
                    let w = want2d(random(8) as u32, 1 + random(4) as u32);
                    v.publish(&r, &w, h(k as u32), at(i), mem, card).unwrap();
                    slots[i as usize] = Has::View(k, w);
                }
                4 | 5 => {
                    let n = 1 + random(SLOTS - i);
                    let to = random(SLOTS - n + 1);
                    v.copy_slots(at(to), at(i), n, mem);
                    slots.copy_within(i as usize..(i + n) as usize, to as usize);
                }
                6 => {
                    let t = tex(1 + round % 100);
                    let first = random(3) as u32;
                    v.show_batch(vec![show(round, h(k as u32), first, &t)], mem, card);
                    shown[k as usize] = Some((first, t));
                }
                // Released, its slots are the title's with a placeholder in them; and handed out again.
                _ if random(4) == 0 => {
                    v.release(h(k as u32), mem, card);
                    v.open(h(k as u32));
                    shown[k as usize] = None;
                    for s in &mut slots {
                        if matches!(s, Has::View(of, _) if *of == k) {
                            *s = Has::Words(PLACEHOLDER);
                        }
                    }
                }
                _ => {}
            }
            let mut held = 0;
            for (j, s) in slots.iter().enumerate() {
                let a = at(j as u64);
                let (words, holder) = match s {
                    Has::Words(w) => (*w, None),
                    Has::View(k, w) => (shown[*k as usize].as_ref().map_or(PLACEHOLDER, |(first, t)| words_of(t, *first, &host_want(w, *first))), Some(h(*k as u32))),
                };
                held += usize::from(holder.is_some());
                assert_eq!((mem.read(a), v.holders().get(a).map(|e| e.handle)), (words, holder), "round {round}, slot {j}");
            }
            assert_eq!(v.holders().len(), held, "round {round}");
        }
    }

    #[test]
    fn placeholders_are_made_once_for_a_format_and_shape_and_listed_fresh() {
        let p = Placeholders::<u32>::default();
        let mut made = 0;
        let mut get = |f: i32, s: Shape| {
            p.get(DXGI_FORMAT(f), s, |d| {
                made += 1;
                assert_eq!(d.MipLevels, 1);
                Some(Arc::new(made))
            })
        };
        let a = get(71, Shape::D2).unwrap();
        assert!(Arc::ptr_eq(&a, &get(71, Shape::D2).unwrap()), "the same image the second time");
        get(71, Shape::D3);
        get(98, Shape::D2);
        assert_eq!(made, 3);
        assert_eq!(p.take_fresh().len(), 3);
        assert!(p.take_fresh().is_empty(), "listed once");
        // A refusal is remembered too: asked once.
        assert!(p.get(DXGI_FORMAT(5), Shape::D1, |_| None).is_none());
        assert!(p.get(DXGI_FORMAT(5), Shape::D1, |_| panic!("asked again")).is_none());
        // The shapes of the spec.
        let d2 = placeholder_desc(DXGI_FORMAT(71), Shape::D2);
        assert_eq!((d2.Width, d2.Height), (64, 64));
        assert_eq!(placeholder_desc(DXGI_FORMAT(71), Shape::D1).Width, 4096);
        let d3 = placeholder_desc(DXGI_FORMAT(71), Shape::D3);
        assert_eq!((d3.Width, d3.Height, d3.DepthOrArraySize), (32, 32, 32));
        assert_eq!(placeholder_desc(DXGI_FORMAT(71), Shape::Cube).DepthOrArraySize, 6);
    }
}
