//! Small textures' places: heaps of ours that are never released, so that the card's addresses of a small texture
//! stay backed by memory once it is gone.
//!
//! A committed texture of up to 64 KiB is an allocation of its own of 64 KiB, and its addresses are unmapped as it
//! ends. The title makes and lets go some 50 a second in the city, and something on the card (not known what, by
//! the losses of the RX 5700 XT after graphics changes) reads such addresses a few submissions late: nothing
//! happens while another small object lies there, and the card is lost where nothing does. Here the read finds
//! another texture's texels instead.
//!
//! **Which.** Those the title fills and the host neither renders to nor writes, whose host copy is filled whole from
//! title memory as it is made (`crate::texevents::filled_as_made`): what a place held before is written over ahead of
//! the first read, by the same upload that fills a committed one. One made before the title said its memory written
//! holds zeros until then, which only a committed one does. A target's or a shader-written texture's first use
//! would need a clear of the card's own compression data too, which a committed one has from its making: those stay
//! committed, and of all small committed ones the last [`KEPT`] **made** are held ([`hold`]). That is no hold after
//! their end: one that outlives [`KEPT`] later makings gives its memory back at once when it ends.
//! `crate::smallkeep` holds by the end, and takes the place of [`hold`] where it is on.
//!
//! **Memory.** A place is 64 KiB, what a committed one takes. The heaps ([`PLACES`] places each) are as many as the
//! most that were alive at once needed. None free: another heap. Refused by the host: the texture is committed, as
//! it was before.
//!
//! **Again.** A place is free when the host destroys the texture in it (a private-data object of the texture's, as
//! `crate::heaps`), and the layer lets a texture go only once the submissions that name it have finished
//! (`crate::host::retire`).
//!
//! `LARP_SMALL_POOL=0`: off. `LARP_SMALL_APART` (small textures apart, to name the late reader) turns it off too.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::{AcqRel, Relaxed}};
use std::sync::{Mutex, MutexGuard, OnceLock};

use windows::Win32::Foundation::{E_NOINTERFACE, E_POINTER, S_OK};
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

/// What a place takes, and the most a texture of one may.
pub(crate) const PLACE: u64 = 64 << 10;
/// Places a heap: 4 MB.
const PLACES: u32 = 64;
/// Small committed textures held from their making on, the last made: 16 MB, if each takes 64 KiB.
const KEPT: usize = 256;

const TARGETS_AND_WRITTEN: i32 = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET.0
    | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL.0
    | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0;

pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let var = |name| std::env::var(name).ok();
        asked(var("LARP_SMALL_POOL").as_deref(), var("LARP_SMALL_APART").as_deref())
    })
}

fn asked(pool: Option<&str>, apart: Option<&str>) -> bool {
    let off = |text: &str| matches!(text.trim().to_ascii_lowercase().as_str(), "" | "0" | "off" | "false" | "no");
    !pool.is_some_and(|text| !text.trim().is_empty() && off(text)) && apart.is_none_or(off)
}

/// The places of all heaps by number: heap, then place in it.
#[derive(Default)]
struct Places {
    free: Vec<u32>,
    heaps: u32,
}

impl Places {
    fn take(&mut self) -> Option<u32> {
        self.free.pop()
    }

    /// One more heap's places; the heap's number.
    fn grow(&mut self) -> u32 {
        let heap = self.heaps;
        self.heaps += 1;
        self.free.extend((heap * PLACES..(heap + 1) * PLACES).rev());
        heap
    }

    fn at(place: u32) -> (usize, u64) {
        ((place / PLACES) as usize, u64::from(place % PLACES) * PLACE)
    }
}

#[derive(Default)]
struct Pool {
    places: Places,
    heaps: Vec<ID3D12Heap>,
}

static POOL: Mutex<Option<Pool>> = Mutex::new(None);

/// Textures placed, those committed as the host refused a heap or the placing.
static PLACED: AtomicU64 = AtomicU64::new(0);
static ALIVE: AtomicU64 = AtomicU64::new(0);
static MOST: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether a texture of `flags` that takes `bytes` at `alignment` has a place here.
pub(crate) fn fits(flags: D3D12_RESOURCE_FLAGS, samples: u32, info: &D3D12_RESOURCE_ALLOCATION_INFO) -> bool {
    flags.0 & TARGETS_AND_WRITTEN == 0 && samples == 1 && info.SizeInBytes <= PLACE && info.Alignment <= PLACE
}

/// A free place and its heap; a heap is made where there is none.
fn place(device: &ID3D12Device) -> windows::core::Result<(u32, ID3D12Heap)> {
    let mut pool = held(&POOL);
    let pool = pool.get_or_insert_default();
    if pool.places.free.is_empty() {
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: u64::from(PLACES) * PLACE,
            Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Alignment: PLACE,
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES,
        };
        let mut made: Option<ID3D12Heap> = None;
        // SAFETY: plain creation of a heap.
        unsafe { device.CreateHeap(&desc, &mut made)? };
        crate::lastchanges::note(crate::lastchanges::Kind::OtherHeapMade, desc.SizeInBytes >> 10);
        let heap = made.ok_or_else(windows::core::Error::empty)?;
        crate::hostmem::heap(crate::hostmem::Pool::Textures, &heap);
        pool.heaps.push(heap);
        pool.places.grow();
        let (heaps, most) = (pool.heaps.len(), MOST.load(Relaxed));
        tracing::debug!(heaps, most, "small textures: one more heap of 4 MB for their places, kept for the run (LARP_SMALL_POOL)");
    }
    let number = pool.places.take().ok_or_else(windows::core::Error::empty)?;
    Ok((number, pool.heaps[Places::at(number).0].clone()))
}

/// The texture `make` makes at an offset of a heap of ours; the place is free again when the host destroys it. None
/// where the host refused: the caller makes it as it did before.
pub(crate) fn texture(
    device: &ID3D12Device,
    make: impl FnOnce(&ID3D12Heap, u64) -> windows::core::Result<Option<ID3D12Resource>>,
) -> Option<ID3D12Resource> {
    let made = place(device).and_then(|(number, heap)| {
        // (The place is given back by its last release, also where the texture is not made.)
        let holder = Holder::new(number);
        let texture = make(&heap, Places::at(number).1)?.ok_or_else(windows::core::Error::empty)?;
        // SAFETY: a plain call on a live object; the host takes a reference of its own.
        unsafe { texture.SetPrivateDataInterface(&KEY, &holder)? };
        Ok(texture)
    });
    match made {
        Ok(texture) => {
            PLACED.fetch_add(1, Relaxed);
            Some(texture)
        }
        Err(e) => {
            if REFUSED.fetch_add(1, Relaxed) == 0 {
                tracing::warn!(error = %e, "small textures: one could not be placed: committed instead (said once; counted)");
            }
            None
        }
    }
}

/// Holds a small committed texture just made, until [`KEPT`] later ones have come: its addresses stay
/// mapped that long after its making, which may be past its end or long before it.
pub(crate) fn hold(texture: &ID3D12Resource) {
    static HELD: Mutex<VecDeque<ID3D12Resource>> = Mutex::new(VecDeque::new());
    let last = {
        let mut kept = held(&HELD);
        kept.push_back(texture.clone());
        (kept.len() > KEPT).then(|| kept.pop_front())
    };
    // (Out of the lock. One the title still has, or a submission, has an owner that lets it go in its own time.)
    if let Some(Some(last)) = last {
        crate::host::retire(last);
    }
}

/// For the memory line: heaps, places in use and the most at once, textures placed and refused since the start.
pub(crate) fn line() -> Option<String> {
    let heaps = held(&POOL).as_ref()?.heaps.len();
    Some(format!(
        "small textures' places: {heaps} heaps of 4 MB, {} in use, at most {}, {} textures placed since the start, {} committed instead",
        ALIVE.load(Relaxed),
        MOST.load(Relaxed),
        PLACED.load(Relaxed),
        REFUSED.load(Relaxed)
    ))
}

const KEY: GUID = GUID::from_u128(0x3f0b6f5e_7a0d_4c0e_9b52_6d2a61c1e8f4);

/// A texture's hold of its place: private data of it, a minimal COM object (its first field the table of `IUnknown`'s
/// three methods) whose last release, as the host destroys the texture, frees the place.
#[repr(C)]
struct Holder {
    methods: &'static Methods,
    refs: AtomicU32,
    place: u32,
}

#[repr(C)]
struct Methods {
    query: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

static METHODS: Methods = Methods { query: Holder::query, add_ref: Holder::add_ref, release: Holder::release };

impl Holder {
    fn new(place: u32) -> IUnknown {
        let alive = ALIVE.fetch_add(1, Relaxed) + 1;
        MOST.fetch_max(alive, Relaxed);
        let holder = Box::into_raw(Box::new(Holder { methods: &METHODS, refs: AtomicU32::new(1), place }));
        // SAFETY: a COM object of ours; the `IUnknown` owns the reference it was made with.
        unsafe { IUnknown::from_raw(holder.cast()) }
    }

    unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
        if out.is_null() {
            return E_POINTER;
        }
        // SAFETY: the caller's pointers; `this` is a live `Holder`.
        unsafe {
            if !iid.is_null() && *iid == IUnknown::IID {
                Holder::add_ref(this);
                *out = this;
                return S_OK;
            }
            *out = std::ptr::null_mut();
        }
        E_NOINTERFACE
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        // SAFETY: a live `Holder`.
        unsafe { &*this.cast::<Holder>() }.refs.fetch_add(1, Relaxed) + 1
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        // SAFETY: a live `Holder`.
        let left = unsafe { &*this.cast::<Holder>() }.refs.fetch_sub(1, AcqRel) - 1;
        if left == 0 {
            // SAFETY: the last reference: made by `Box::into_raw` in `new`.
            let holder = unsafe { Box::from_raw(this.cast::<Holder>()) };
            if let Some(pool) = held(&POOL).as_mut() {
                pool.places.free.push(holder.place);
            }
            ALIVE.fetch_sub(1, Relaxed);
        }
        left
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_itself_or_for_the_small_textures_apart() {
        for (pool, apart, is) in [
            (None, None, true),
            (Some(""), Some("0"), true),
            (Some("1"), None, true),
            (Some("0"), None, false),
            (Some("off"), Some(""), false),
            (None, Some("1"), false),
            (Some("1"), Some("all"), false),
        ] {
            assert_eq!(asked(pool, apart), is, "{pool:?} {apart:?}");
        }
    }

    #[test]
    fn every_place_is_its_own_and_comes_back() {
        let mut p = Places::default();
        assert_eq!(p.take(), None);
        assert_eq!((p.grow(), p.grow()), (0, 1));
        let mut taken: Vec<u32> = std::iter::from_fn(|| p.take()).collect();
        assert_eq!(taken.len(), 2 * PLACES as usize);
        let back = taken[5];
        p.free.push(back);
        assert_eq!(p.take(), Some(back));
        taken.sort_unstable();
        taken.dedup();
        assert_eq!(taken.len(), 2 * PLACES as usize);
        assert_eq!(Places::at(PLACES + 3), (1, 3 * PLACE));
    }

    #[test]
    fn only_what_the_title_fills_and_fits() {
        let info = |bytes, on| D3D12_RESOURCE_ALLOCATION_INFO { SizeInBytes: bytes, Alignment: on };
        let small = info(PLACE, PLACE);
        assert!(fits(D3D12_RESOURCE_FLAG_NONE, 1, &small));
        assert!(!fits(D3D12_RESOURCE_FLAG_NONE, 4, &small));
        assert!(!fits(D3D12_RESOURCE_FLAG_NONE, 1, &info(2 * PLACE, PLACE)));
        // (No answer of the device's.)
        assert!(!fits(D3D12_RESOURCE_FLAG_NONE, 1, &info(u64::MAX, PLACE)));
        for flag in [D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS] {
            assert!(!fits(flag, 1, &small));
        }
    }

    /// On Windows' own software device: textures made and let go take the same places again, and no heap is let go.
    #[test]
    fn textures_come_and_go_in_the_same_heaps() {
        let Some(host) = crate::host::host() else { return };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 256,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32G32B32A32_FLOAT,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        // SAFETY: a plain query.
        assert!(fits(desc.Flags, 1, &unsafe { host.device.GetResourceAllocationInfo(0, &[desc]) }));
        let make = || {
            texture(&host.device, |heap, offset| {
                let mut made = None;
                // SAFETY: a live heap of ours and a place of it.
                unsafe { host.device.CreatePlacedResource(heap, offset, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut made)? };
                Ok(made)
            })
            .expect("a texture")
        };
        let heaps = || held(&POOL).as_ref().map_or(0, |p| p.heaps.len());
        let first: Vec<_> = (0..PLACES + 1).map(|_| make()).collect();
        let had = heaps();
        assert!(had >= 2);
        drop(first);
        for _ in 0..3 {
            let again: Vec<_> = (0..PLACES + 1).map(|_| make()).collect();
            drop(again);
            assert_eq!(heaps(), had);
        }
        assert!(line().is_some());
    }
}
