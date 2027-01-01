//! Fences: the value lives at +0x10, where the
//! title reads it inline and the front end's fence wait waits on it with
//! `WaitOnAddress`. Every store is a `fetch_max` followed by
//! `WakeByAddressAll`, then the events whose value was reached.

use std::ffi::c_void;
use std::mem::offset_of;
use std::ptr::NonNull;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use lgx_gpu_common::object::{
    self, FENCE as KIND, add_ref, answer, guid, hand_out, missing_table, release_boxed,
};
use windows_sys::Win32::System::Threading::{SetEvent, WaitOnAddress, WakeByAddressAll};

use super::{
    E_INVALIDARG, HRESULT, IID_DEVICE_CHILD, IID_OBJECT, IID_PAGEABLE, IID_UNKNOWN, Iid, Object, S_OK,
    Table, This, d3d12_object, is_ours, parent_device,
};

pub const IID: Iid = guid(0x0a753dcf, 0xc4d8, 0x4b91, [0xad, 0xf6, 0xbe, 0x5a, 0x60, 0xd9, 0x5a, 0x76]);
const IIDS: [Iid; 5] = [IID, IID_PAGEABLE, IID_DEVICE_CHILD, IID_OBJECT, IID_UNKNOWN];

/// IUnknown 3, object 4, device child 1, fence 3, console fence 2, room.
pub const SLOTS: usize = 24;

#[repr(C)]
pub struct Fence {
    obj: Object,
    /// Read by the title at the fence's GPU address (= its CPU address).
    value: AtomicU64,
    flags: u32,
    /// Events to set once the value reaches theirs (handles as integers).
    waiters: Mutex<Vec<(u64, usize)>>,
}
const _: () = {
    assert!(offset_of!(Fence, value) == 0x10);
    assert!(offset_of!(Fence, flags) == 0x18);
    assert!(align_of::<Fence>() >= 8);
};

impl Fence {
    /// Raises the value to `value` (never lowers it), wakes address
    /// waiters, then sets the events it reached.
    fn reach(&self, value: u64) {
        self.value.fetch_max(value, Ordering::AcqRel);
        // SAFETY: wakes waiters on our own value's address.
        unsafe { WakeByAddressAll((&raw const self.value).cast()) };
        let now = self.value.load(Ordering::Acquire);
        let mut waiters = self.waiters.lock().unwrap_or_else(|e| e.into_inner());
        waiters.retain(|&(at, event)| {
            if at > now {
                return true;
            }
            // SAFETY: the title's event handle, given to SetEventOnCompletion.
            unsafe { SetEvent(event as _) };
            false
        });
    }
}

/// A counted reference to one of our fences, for the host: dropping it
/// releases the reference.
pub struct FenceRef(NonNull<Fence>);
// SAFETY: a fence's shared state is atomic or locked.
unsafe impl Send for FenceRef {}
// SAFETY: as above.
unsafe impl Sync for FenceRef {}

impl FenceRef {
    /// A new reference to `p`, if it is one of our fences.
    pub fn new(p: This) -> Option<FenceRef> {
        if !is_ours(p, &TABLE) {
            return None;
        }
        add_ref(p);
        NonNull::new(p.cast_mut().cast()).map(FenceRef)
    }

    fn fence(&self) -> &Fence {
        // SAFETY: we hold a reference, so the fence is alive.
        unsafe { self.0.as_ref() }
    }

    /// The fence's value now.
    pub fn value(&self) -> u64 {
        self.fence().value.load(Ordering::Acquire)
    }

    /// The fence reached `value` (host completion or a CPU signal).
    pub fn reach(&self, value: u64) {
        self.fence().reach(value);
    }

    /// The address of the fence word (its GPU address for the title).
    pub fn word(&self) -> u64 {
        (&raw const self.fence().value) as u64
    }

    /// A new fence at `initial` with no title reference: the returned reference is its only one (benches, tests).
    pub fn make(initial: u64) -> Option<FenceRef> {
        let mut out: This = std::ptr::null();
        if create(std::ptr::null(), initial, 0, &IID, &mut out) != S_OK {
            return None;
        }
        let me = FenceRef::new(out);
        release(out);
        me
    }

    /// The fence object, as the title holds it.
    pub fn object(&self) -> This {
        self.0.as_ptr().cast_const().cast()
    }
}

impl Clone for FenceRef {
    fn clone(&self) -> FenceRef {
        add_ref(self.object());
        FenceRef(self.0)
    }
}

impl Drop for FenceRef {
    fn drop(&mut self) {
        release(self.object());
    }
}

fn fence<'a>(this: This) -> &'a Fence {
    // SAFETY: called through our table, so `this` is one of our fences.
    unsafe { &*this.cast::<Fence>() }
}

/// Device `CreateFence(initial, flags, iid, out)` (0x120).
pub(crate) extern "system" fn create(
    _: This,
    initial: u64,
    flags: u32,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    let fence = Box::new(Fence {
        obj: Object::new(&TABLE),
        value: AtomicU64::new(initial),
        flags,
        waiters: Mutex::new(Vec::new()),
    });
    hand_out(KIND, fence, iid, &IIDS, out)
}

extern "system" fn query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    answer(KIND, iid, object::is(iid, &IIDS).then_some(this), out)
}

extern "system" fn release(this: This) -> u32 {
    release_boxed::<Fence>(this)
}

/// 0x40.
extern "system" fn completed(this: This) -> u64 {
    fence(this).value.load(Ordering::Acquire)
}

/// 0x48 `SetEventOnCompletion(value, event)`. A null event blocks until
/// the value is reached (D3D12).
extern "system" fn set_event_on_completion(this: This, value: u64, event: *mut c_void) -> HRESULT {
    let f = fence(this);
    if event.is_null() {
        loop {
            let seen = f.value.load(Ordering::Acquire);
            if seen >= value {
                return S_OK;
            }
            // SAFETY: waits on our own value's address while it reads `seen`.
            unsafe { WaitOnAddress((&raw const f.value).cast(), (&raw const seen).cast(), 8, 100) };
        }
    }
    let mut waiters = f.waiters.lock().unwrap_or_else(|e| e.into_inner());
    // Checked under the lock: a `reach` after this sees the waiter.
    if f.value.load(Ordering::Acquire) >= value {
        // SAFETY: the title's event handle.
        unsafe { SetEvent(event as _) };
    } else {
        waiters.push((value, event as usize));
    }
    S_OK
}

/// 0x50 CPU `Signal(value)`; then queues held on the fence (a `Wait` or a memory gate on its word) go on.
extern "system" fn signal(this: This, value: u64) -> HRESULT {
    fence(this).reach(value);
    crate::sub::recheck_all();
    S_OK
}

/// 0x58.
extern "system" fn creation_flags(this: This) -> u32 {
    fence(this).flags
}

/// 0x60: the value's address (GPU addresses are CPU addresses); the front
/// end's fence wait reads it here.
extern "system" fn gpu_address(this: This) -> u64 {
    (&raw const fence(this).value) as u64
}

static TABLE: Table<SLOTS> = {
    let mut f = d3d12_object(missing_table::<KIND, SLOTS>());
    f[0] = query as *const ();
    f[2] = release as *const ();
    f[7] = parent_device as *const (); // 0x38
    f[8] = completed as *const (); // 0x40
    f[9] = set_event_on_completion as *const (); // 0x48
    f[10] = signal as *const (); // 0x50
    f[11] = creation_flags as *const (); // 0x58
    f[12] = gpu_address as *const (); // 0x60
    Table(f)
};

/// The fence table, for the own-object test.
pub fn table() -> &'static Table<SLOTS> {
    &TABLE
}

/// The fence `p`, if it is one of ours.
pub(crate) fn checked(p: This) -> Result<FenceRef, HRESULT> {
    FenceRef::new(p).ok_or(E_INVALIDARG)
}
