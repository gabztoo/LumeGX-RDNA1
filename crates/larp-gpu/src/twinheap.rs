//! Small depth twins (`crate::resource::Twin`) cut from shared heaps on a small card
//! (`LARP_TWIN_HEAPS`, on).
//!
//! The title makes some 300 lamp shadow maps, and each has a colour twin for what its shaders write
//! there. A committed texture takes whole steps of 256 KiB of the card (`crate::hostmem`), a placed one
//! 64: what lies between, some 30 MB, held nothing.
//!
//! **No memory is given twice.** A heap's bytes are handed out once, from its start to its end, and
//! a twin that ends leaves its place empty. So no two textures ever share memory, and none needs an
//! aliasing barrier. A new heap is zeroed as a committed texture is (it is not made with
//! `D3D12_HEAP_FLAG_CREATE_NOT_ZEROED`), and no clear or discard is made ahead of a twin's first use.
//! They matter no more than a committed twin's do: one entered from a layout that holds something is
//! given what the depth texture holds first (`crate::barriers` `twin_copied`); entered from none it
//! shows from its second use on what the last one left. (Windows' software device now and then gives a new heap, and a committed
//! texture too, what was in memory let go before.) D3D12 asks for one only of render targets and depth textures,
//! which are never placed here ([`fits`], and the heaps refuse them).
//!
//! **A heap lives as long as a twin in it**: each holds it by its private data, which the host
//! releases when it destroys the texture, and the layer lets a twin go only once the submissions that
//! name it have finished. [`OPEN`] heaps at most are held for twins to come. The other side of that: one
//! twin that stays keeps the whole heap, and what its neighbours leave is not used again. The memory
//! line therefore says what is alive ([`ALIVE`]): heaps far larger than their twins are the sign of it.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

const HEAP: u64 = 8 << 20;
/// The largest placed: past it what a committed one wastes is little beside it.
const MOST: u64 = 2 << 20;
/// What a texture is placed on, and the steps a committed one takes.
const STEP: u64 = 64 << 10;
const COMMITTED: u64 = 256 << 10;
/// Heaps with room that are kept for the next.
const OPEN: usize = 2;

/// A heap (`H`: a stand-in in the tests) and how much of it was handed out.
struct Open<H> {
    heap: H,
    used: u64,
}

struct Heaps<H>(Vec<Open<H>>);

impl<H: Clone> Heaps<H> {
    /// `bytes` of a heap that has them left, or of one `make` makes: the heap and where they begin.
    fn cut(&mut self, bytes: u64, make: impl FnOnce() -> Option<H>) -> Option<(H, u64)> {
        let bytes = bytes.next_multiple_of(STEP);
        let at = match self.0.iter().position(|o| HEAP - o.used >= bytes) {
            Some(at) => at,
            None => {
                self.0.push(Open { heap: make()?, used: 0 });
                self.0.len() - 1
            }
        };
        let open = &mut self.0[at];
        let place = (open.heap.clone(), open.used);
        open.used += bytes;
        self.0.retain(|o| o.used < HEAP);
        if self.0.len() > OPEN {
            // The fullest is held no more.
            let fullest = (0..self.0.len()).max_by_key(|&i| self.0[i].used)?;
            self.0.swap_remove(fullest);
        }
        Some(place)
    }
}

static HEAPS: Mutex<Heaps<ID3D12Heap>> = Mutex::new(Heaps(Vec::new()));
/// Twins placed since the start, their bytes, heaps made, what the twins placed would have taken
/// more as committed ones, twins refused, heaps refused.
static DONE: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
/// Of twins and of heaps, those the host has not destroyed yet and their bytes.
static ALIVE: [[AtomicU64; 2]; 2] = [const { [const { AtomicU64::new(0) }; 2] }; 2];
const TWINS: usize = 0;
const HEAPS_MADE: usize = 1;
/// The key of a [`Holder`] in the private data of a twin or a heap.
const KEY: GUID = GUID::from_u128(0x5b1d_70c9_2f46_4d8b_a5e3_91c7_08d4_6e2a);

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::heaps::small() && crate::perf_flags::speed_on("LARP_TWIN_HEAPS");
        tracing::info!(on, "depth twins: small ones share heaps of {} MB on a small card (LARP_TWIN_HEAPS)", HEAP >> 20);
        on
    })
}

/// Whether a texture of `flags` that takes `bytes` placed is worth a place: written by shaders
/// alone, and less than it would take committed.
fn fits(flags: D3D12_RESOURCE_FLAGS, samples: u32, info: &D3D12_RESOURCE_ALLOCATION_INFO) -> bool {
    flags == D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
        && samples == 1
        && info.Alignment <= STEP
        && info.SizeInBytes <= MOST
        && !info.SizeInBytes.next_multiple_of(STEP).is_multiple_of(COMMITTED)
}

/// The twin `desc` describes, in `state`, in a shared heap; none where it is not one for them or the
/// host refuses: the caller makes it committed, as before.
pub(crate) fn texture(device: &ID3D12Device, desc: &D3D12_RESOURCE_DESC, state: D3D12_RESOURCE_STATES) -> Option<ID3D12Resource> {
    if !on() {
        return None;
    }
    placed(device, desc, state)
}

fn placed(device: &ID3D12Device, desc: &D3D12_RESOURCE_DESC, state: D3D12_RESOURCE_STATES) -> Option<ID3D12Resource> {
    // SAFETY: a plain query on a live device.
    let info = unsafe { device.GetResourceAllocationInfo(0, &[*desc]) };
    if !fits(desc.Flags, desc.SampleDesc.Count, &info) {
        return None;
    }
    let bytes = info.SizeInBytes.next_multiple_of(STEP);
    let (heap, at) = HEAPS.lock().unwrap_or_else(|e| e.into_inner()).cut(bytes, || heap(device))?;
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a live heap of ours and bytes of it nothing else was ever given; the description has the
    // layout the host asked the size of.
    let result = unsafe { device.CreatePlacedResource(&heap, at, desc, state, None, &mut made) };
    let held = result.and_then(|()| {
        let texture = made.ok_or_else(windows::core::Error::empty)?;
        // SAFETY: a plain call on a live object; the host takes a reference of its own, and gives it
        // back when it destroys the texture.
        unsafe { texture.SetPrivateDataInterface(&KEY, &Holder::new(TWINS, bytes, Some(heap)))? };
        Ok(texture)
    });
    match held {
        Ok(texture) => {
            DONE[0].fetch_add(1, Relaxed);
            DONE[1].fetch_add(bytes, Relaxed);
            DONE[3].fetch_add(bytes.next_multiple_of(COMMITTED) - bytes, Relaxed);
            Some(texture)
        }
        Err(e) => {
            if DONE[4].fetch_add(1, Relaxed) == 0 {
                tracing::warn!(error = %e, "depth twins: one could not be placed: committed instead (said once; counted)");
            }
            None
        }
    }
}

fn heap(device: &ID3D12Device) -> Option<ID3D12Heap> {
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: HEAP,
        Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
        Alignment: 0,
        // (Zeroed: the module comment.)
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES,
    };
    let mut made: Option<ID3D12Heap> = None;
    // SAFETY: plain creation. (Refused: the twin is asked for committed, by the rule for want of memory.)
    let result = unsafe { device.CreateHeap(&desc, &mut made) };
    let Some(heap) = made.filter(|_| result.is_ok()) else {
        if DONE[5].fetch_add(1, Relaxed) == 0 {
            tracing::warn!(error = ?result.err(), "depth twins: a heap was refused: committed instead (said once; counted)");
        }
        return None;
    };
    // SAFETY: as in [`placed`]. (Refused, the heap is only not counted.)
    let _ = unsafe { heap.SetPrivateDataInterface(&KEY, &Holder::new(HEAPS_MADE, HEAP, None)) };
    crate::made::at("heap of depth twins", HEAP);
    crate::hostmem::heap(crate::hostmem::Pool::Textures, &heap);
    crate::host::name(&heap, || "depth twins".to_owned());
    DONE[2].fetch_add(1, Relaxed);
    Some(heap)
}

/// For the card's memory lines (`crate::hostmem`).
pub(crate) fn line() -> Option<String> {
    let [twins, bytes, heaps, spared, refused, no_heap] = DONE.each_ref().map(|c| c.load(Relaxed));
    let [[twins_now, bytes_now], [heaps_now, held_now]] = ALIVE.each_ref().map(|of| of.each_ref().map(|c| c.load(Relaxed)));
    (twins + refused + no_heap != 0).then(|| {
        format!(
            "depth twins in shared heaps (LARP_TWIN_HEAPS): alive {twins_now} of {} KB in {heaps_now} heaps of {} KB; since the start \
             {twins} of {} KB in {heaps} heaps, {} KB less than as committed ones; refused {refused} twins and {no_heap} heaps",
            bytes_now >> 10,
            held_now >> 10,
            bytes >> 10,
            spared >> 10
        )
    })
}

/// Private data of a twin, which holds its heap by it, or of a heap: a minimal COM object (its first
/// field the table of `IUnknown`'s three methods), counted in [`ALIVE`] until its last release, as the
/// host destroys what it is on.
#[repr(C)]
struct Holder {
    methods: &'static Methods,
    refs: AtomicU32,
    of: usize,
    bytes: u64,
    _heap: Option<ID3D12Heap>,
}

#[repr(C)]
struct Methods {
    query: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

static METHODS: Methods = Methods { query: Holder::query, add_ref: Holder::add_ref, release: Holder::release };

impl Drop for Holder {
    fn drop(&mut self) {
        ALIVE[self.of][0].fetch_sub(1, Relaxed);
        ALIVE[self.of][1].fetch_sub(self.bytes, Relaxed);
    }
}

impl Holder {
    fn new(of: usize, bytes: u64, heap: Option<ID3D12Heap>) -> IUnknown {
        ALIVE[of][0].fetch_add(1, Relaxed);
        ALIVE[of][1].fetch_add(bytes, Relaxed);
        let holder = Box::into_raw(Box::new(Holder { methods: &METHODS, refs: AtomicU32::new(1), of, bytes, _heap: heap }));
        // SAFETY: a COM object of ours; the `IUnknown` owns the reference it was made with.
        unsafe { IUnknown::from_raw(holder.cast()) }
    }

    unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
        if out.is_null() {
            return windows::Win32::Foundation::E_POINTER;
        }
        // SAFETY: the caller's pointers; `this` is a live `Holder`.
        unsafe {
            if !iid.is_null() && *iid == IUnknown::IID {
                Holder::add_ref(this);
                *out = this;
                return windows::Win32::Foundation::S_OK;
            }
            *out = std::ptr::null_mut();
        }
        windows::Win32::Foundation::E_NOINTERFACE
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        // SAFETY: a live `Holder`.
        unsafe { &*this.cast::<Holder>() }.refs.fetch_add(1, Relaxed) + 1
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        // SAFETY: a live `Holder`.
        let left = unsafe { &*this.cast::<Holder>() }.refs.fetch_sub(1, std::sync::atomic::Ordering::AcqRel) - 1;
        if left == 0 {
            // SAFETY: the last reference: made by `Box::into_raw` in `new`.
            drop(unsafe { Box::from_raw(this.cast::<Holder>()) });
        }
        left
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    #[test]
    fn no_bytes_are_handed_out_twice() {
        let mut heaps = Heaps(Vec::<u32>::new().into_iter().map(|heap| Open { heap, used: 0 }).collect());
        let mut made = 0;
        let mut given: Vec<(u32, u64, u64)> = Vec::new();
        let sizes = [320 << 10, 64 << 10, 700 << 10, 1984 << 10, 65_537, 128 << 10];
        for i in 0..400 {
            let bytes: u64 = sizes[i * 7 % sizes.len()];
            let (heap, at) = heaps
                .cut(bytes, || {
                    made += 1;
                    Some(made)
                })
                .unwrap();
            assert!(at.is_multiple_of(STEP) && at + bytes <= HEAP);
            given.push((heap, at, at + bytes));
            assert!(heaps.0.len() <= OPEN);
        }
        given.sort_unstable();
        assert!(given.windows(2).all(|g| g[0].0 != g[1].0 || g[0].2 <= g[1].1));
        // Little is left over at the heaps' ends.
        let asked: u64 = given.iter().map(|g| (g.2 - g.1).next_multiple_of(STEP)).sum();
        assert!(made as u64 * HEAP < asked * 9 / 8, "{} for {asked}", made as u64 * HEAP);
        // No heap: no place, and the next is asked for again.
        assert!(Heaps::<u32>(Vec::new()).cut(STEP, || None).is_none());
    }

    #[test]
    fn only_small_ones_that_shaders_alone_write() {
        let info = |kb: u64, align| D3D12_RESOURCE_ALLOCATION_INFO { SizeInBytes: kb << 10, Alignment: align };
        let flag = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        assert!(fits(flag, 1, &info(320, STEP)) && fits(flag, 1, &info(64, STEP)));
        // Nothing to win, too large, multisampled, no answer of the device's.
        assert!(!fits(flag, 1, &info(512, STEP)) && !fits(flag, 1, &info(4160, STEP)) && !fits(flag, 4, &info(320, STEP)));
        assert!(!fits(flag, 1, &D3D12_RESOURCE_ALLOCATION_INFO { SizeInBytes: u64::MAX, Alignment: STEP }));
        assert!(!fits(flag, 1, &info(320, 4 << 20)));
        // Never one whose first use wants a clear or a discard.
        for other in [D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_FLAG_NONE] {
            assert!(!fits(other, 1, &info(320, STEP)) && !fits(flag | other, 1, &info(320, STEP)) || other == D3D12_RESOURCE_FLAG_NONE);
        }
        assert!(!fits(D3D12_RESOURCE_FLAG_NONE, 1, &info(320, STEP)));
    }

    /// Twins placed side by side hold zeros first, then each its own bytes, and go with nothing left
    /// behind that names their heap; what is alive is counted. (With `LARP_D3D12_DEBUG=1` the debug
    /// layer finds nothing wrong.)
    #[test]
    fn twins_side_by_side_start_as_zeros_and_keep_their_own_bytes() {
        let Some(host) = crate::host::host() else { return };
        let others = side_by_side(host, 1);
        assert!(others == 0 || software(host), "{others} did not start as zeros");
    }

    /// The same again and again, each time in new heaps while the memory of the last ones, full of
    /// their twins' bytes, has just gone back: what a new heap holds is the driver's word. Beside
    /// them committed textures, made the same way before. (Windows' software device gives both what was there now and
    /// then: counted there, not judged.)
    #[test]
    #[ignore = "a check of the card and its driver: LARP_D3D12_DEBUG=1; run alone"]
    fn new_heaps_hold_zeros_where_old_ones_were_full() {
        let host = crate::host::host().expect("a host device");
        println!("on {}", crate::softdevice::name(&host.device));
        let rounds = 200;
        let committed: usize = (0..rounds).map(|round| one_round(host, round as u8 % 100, false)).sum();
        // (What the layer finds here is not the heaps': the committed ones pass through `crate::smallmem`.)
        crate::softdevice::said(&host.device);
        let placed = side_by_side(host, rounds);
        println!("with other bytes than zeros at first: {committed} of {} committed, {placed} of {} placed", rounds * 60, DONE[0].load(Relaxed));
        assert!(placed == 0 || software(host));
        assert_eq!(crate::softdevice::said(&host.device), [""; 0]);
        println!("{}", line().unwrap());
    }

    fn software(host: &crate::host::Host) -> bool {
        crate::softdevice::name(&host.device).contains("Basic Render")
    }

    fn alive() -> [[u64; 2]; 2] {
        ALIVE.each_ref().map(|of| of.each_ref().map(|c| c.load(Relaxed)))
    }

    /// How many twins of `rounds` rounds had other bytes than zeros at first.
    fn side_by_side(host: &crate::host::Host, rounds: usize) -> usize {
        let mut others = 0;
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock();
        for round in 0..rounds {
            HEAPS.lock().unwrap().0.clear();
            assert_eq!(alive(), [[0; 2]; 2], "all went");
            // (Smaller than a twin's heap, and larger.)
            written_and_let_go(host, [64 << 10, 1 << 20, 12 << 20][round % 3]);
            others += one_round(host, round as u8 % 100, true);
        }
        others
    }

    /// 48 MB of buffers of `bytes` each, full of a pattern, and gone.
    fn written_and_let_go(host: &crate::host::Host, bytes: u64) {
        let (from, data) = host.upload_buffer(crate::hostmem::Pool::Bind, bytes).unwrap();
        // SAFETY: the mapping has that many bytes; a queue, a list and a fence of the test's, waited for before anything goes.
        unsafe {
            std::ptr::write_bytes(data, 0xab, bytes as usize);
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            let desc = crate::poolheap::buffer_desc(bytes);
            let full: Vec<ID3D12Resource> = (0..(48 << 20) / bytes)
                .map(|_| {
                    let mut made: Option<ID3D12Resource> = None;
                    let state = D3D12_RESOURCE_STATE_COMMON;
                    host.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made).unwrap();
                    made.unwrap()
                })
                .collect();
            let queue: ID3D12CommandQueue = host.device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).unwrap();
            let pool: ID3D12CommandAllocator = host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList = host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &pool, None).unwrap();
            full.iter().for_each(|to| list.CopyBufferRegion(to, 0, &from, 0, bytes));
            list.Close().unwrap();
            let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            queue.Signal(&fence, 1).unwrap();
            while fence.GetCompletedValue() < 1 {
                std::thread::yield_now();
            }
            host.device.GetDeviceRemovedReason().unwrap();
        }
    }

    fn one_round(host: &crate::host::Host, round: u8, shared: bool) -> usize {
        let device = &host.device;
        let made = |desc: &D3D12_RESOURCE_DESC| {
            let state = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
            if shared {
                return placed(device, desc, state);
            }
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: plain creation.
            unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, desc, state, None, &mut made) }.unwrap();
            made
        };
        let mut others = 0;
        let of = |side: u32| D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(side),
            Height: side,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R16_TYPELESS,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let twins: Vec<(u32, ID3D12Resource)> = [128, 160, 200, 256, 300, 400]
            .into_iter()
            .cycle()
            .take(60)
            .filter_map(|side| Some((side, made(&of(side))?)))
            .collect();
        assert!(twins.len() >= 20, "{} placed", twins.len());
        if shared {
            let [[count, bytes], [heaps, held]] = alive();
            assert_eq!((count, held), (twins.len() as u64, heaps * HEAP));
            assert!(heaps >= 1 && bytes <= held && held < bytes + 2 * HEAP, "{bytes} in {held}");
        }
        const PITCH: u32 = 1024;
        const SLOT: u64 = PITCH as u64 * 400;
        let bytes = SLOT * twins.len() as u64;
        let (from, data) = host.upload_buffer(crate::hostmem::Pool::Bind, bytes).unwrap();
        let backs = [(); 2].map(|()| host.read_back_buffer(crate::hostmem::Pool::Bind, bytes).unwrap());
        for i in 0..twins.len() {
            // SAFETY: the mapping has a slot for each twin.
            unsafe { std::ptr::write_bytes(data.add(i * SLOT as usize), i as u8 + 1 + round, SLOT as usize) };
        }
        let whole = |texture: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::ManuallyDrop::new(Some(texture.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        let laid = |buffer: &ID3D12Resource, i: usize, side: u32| D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::ManuallyDrop::new(Some(buffer.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: i as u64 * SLOT,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R16_TYPELESS, Width: side, Height: side, Depth: 1, RowPitch: PITCH },
                },
            },
        };
        let copy = |list: &ID3D12GraphicsCommandList, to: D3D12_TEXTURE_COPY_LOCATION, from: D3D12_TEXTURE_COPY_LOCATION| {
            // SAFETY: an open list and live resources.
            unsafe { list.CopyTextureRegion(&to, 0, 0, 0, &from, None) };
            for l in [to, from] {
                drop(std::mem::ManuallyDrop::into_inner(l.pResource));
            }
        };
        // SAFETY: a queue, a list and a fence of the test's, waited for before anything goes.
        unsafe {
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .unwrap();
            let pool: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &pool, None).unwrap();
            let all = |before, after| -> Vec<_> { twins.iter().map(|t| crate::host::transition(&t.1, before, after)).collect() };
            let (uav, src, dst) =
                (D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST);
            // Read as made, with no clear and no discard; then written, each its own, and read again.
            list.ResourceBarrier(&all(uav, src));
            twins.iter().enumerate().for_each(|(i, t)| copy(&list, laid(&backs[0], i, t.0), whole(&t.1)));
            list.ResourceBarrier(&all(src, dst));
            twins.iter().enumerate().for_each(|(i, t)| copy(&list, whole(&t.1), laid(&from, i, t.0)));
            list.ResourceBarrier(&all(dst, src));
            twins.iter().enumerate().for_each(|(i, t)| copy(&list, laid(&backs[1], i, t.0), whole(&t.1)));
            list.Close().unwrap();
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            queue.Signal(&fence, 1).unwrap();
            while fence.GetCompletedValue() < 1 {
                std::thread::yield_now();
            }
            device.GetDeviceRemovedReason().unwrap();
            for (back, own) in backs.iter().zip([false, true]) {
                let mut data = std::ptr::null_mut();
                back.Map(0, None, Some(&mut data)).unwrap();
                for (i, &(side, _)) in twins.iter().enumerate() {
                    let wants = if own { i as u8 + 1 + round } else { 0 };
                    let right = (0..side as usize).all(|y| {
                        let row = std::slice::from_raw_parts(data.cast::<u8>().add(i * SLOT as usize + y * PITCH as usize), side as usize * 2);
                        row.iter().all(|&b| b == wants)
                    });
                    assert!(right || !own, "round {round}, twin {i} of {side}: not its own bytes");
                    others += usize::from(!right);
                }
                back.Unmap(0, None);
            }
        }
        if !shared {
            return others;
        }
        assert!(line().is_some());
        // One twin keeps its whole heap, and the line shows that.
        let last = twins.into_iter().next_back().unwrap();
        HEAPS.lock().unwrap().0.clear();
        assert_eq!((alive()[TWINS][0], alive()[HEAPS_MADE]), (1, [1, HEAP]));
        drop(last);
        others
    }
}
