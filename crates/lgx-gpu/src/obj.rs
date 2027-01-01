//! The object model and the seam: the title-facing objects at
//! the console layout with our function tables, and device creation.
//!
//! Every object starts with `lgx_gpu_common::object::Object`; tables are
//! `Table<N>` whose unwritten slots log once and return `E_NOTIMPL`. Our
//! own objects are known by their table pointer ([`is_ours`]). The host
//! device is reached through [`Host`]: the run's is the R1 host device
//! ([`crate::sub::HostQueues`]); the harness may install its own.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

pub mod coverage;
pub mod descriptor_heap;
pub mod device;
pub mod fence;
pub mod list;
pub mod list_signature;
pub mod placed_view;
pub mod present;
pub mod pso;
pub mod query;
pub mod queue;
pub mod resource;
pub mod root;

use std::ffi::c_void;
use std::sync::OnceLock;
use std::time::Duration;

pub use lgx_gpu_common::object::{
    E_FAIL, E_INVALIDARG, E_NOTIMPL, E_POINTER, HRESULT, Iid, Object, S_FALSE, S_OK, Table, This,
};
use lgx_gpu_common::object::{answer, get_private_data, guid, set_private_data};

pub use device::create_device;
pub use fence::FenceRef;

/// `IUnknown`: every object answers to it.
pub const IID_UNKNOWN: Iid = guid(0, 0, 0, [0xc0, 0, 0, 0, 0, 0, 0, 0x46]);
/// `ID3D12Pageable`, `ID3D12DeviceChild`, `ID3D12Object`.
pub const IID_PAGEABLE: Iid = guid(0x63ee58fb, 0x1268, 0x4835, [0x86, 0xda, 0xf0, 0x08, 0xce, 0x62, 0xf0, 0xd6]);
pub const IID_DEVICE_CHILD: Iid =
    guid(0x905db94b, 0xa00c, 0x4140, [0x9d, 0xf5, 0x2b, 0x64, 0xca, 0x9e, 0xa3, 0x57]);
pub const IID_OBJECT: Iid = guid(0xc4fec28f, 0x7966, 0x4e95, [0x9f, 0x94, 0xf4, 0x31, 0xcb, 0x56, 0xc3, 0xb8]);

const _: () = assert!(size_of::<Object>() == 0x10);

/// Whether `p` is an object whose table is `table` (the
/// own-object test is the table pointer).
pub fn is_ours<const N: usize>(p: This, table: &'static Table<N>) -> bool {
    // SAFETY: a non-null object pointer starts with its table pointer.
    !p.is_null() && unsafe { (*p).table() } == table.0.as_ptr()
}

/// Fills a D3D12 table's object methods: private data and name (slot 5,
/// setting an interface as private data, stays unwritten).
pub(crate) const fn d3d12_object<const N: usize>(mut f: [*const (); N]) -> [*const (); N] {
    f[3] = get_private_data as *const (); // 0x18
    f[4] = set_private_data as *const (); // 0x20
    f[6] = set_name as *const (); // 0x30
    f
}

/// `SetName`: names reach the trace log and the names hook ([`crate::diag`]).
extern "system" fn set_name(this: This, name: *const u16) -> HRESULT {
    if name.is_null() {
        return S_OK;
    }
    // SAFETY: a non-null name is NUL-terminated UTF-16 (D3D12).
    let len = (0..).take_while(|&i| unsafe { *name.add(i) } != 0).count();
    // SAFETY: `len` units were just read.
    let name = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(name, len) });
    tracing::trace!(object = ?this, %name, "lgx: object named");
    crate::diag::named(this as usize, &name);
    S_OK
}

/// Device-child `GetDevice` (slot 7, 0x38): the device, as any interface
/// it answers to.
extern "system" fn parent_device(_: This, iid: *const Iid, out: *mut This) -> HRESULT {
    use lgx_gpu_common::object::DEVICE;
    answer(DEVICE, iid, device::is_device(iid).then_some(device::device()), out)
}

/// What the objects ask of the host device. The host lane implements it;
/// the defaults finish GPU work at once on the CPU, which is what the
/// harness without an adapter wants.
pub trait Host: Sync {
    /// A name for the log.
    fn name(&self) -> &str;
    /// A title queue of `kind` was made: the host queue that runs it.
    fn open_queue(&self, kind: u32) -> Result<u32, String> {
        let _ = kind;
        Ok(0)
    }
    /// The title submitted `lists` (ours, closed) on host queue `queue`.
    fn execute(&self, queue: u32, lists: &[This]) {
        let _ = (queue, lists);
    }
    /// Queue `Signal`: `fence` reaches `value` once the queue's earlier
    /// work is done. The default reaches it now.
    fn signal(&self, queue: u32, fence: FenceRef, value: u64) {
        let _ = queue;
        fence.reach(value);
    }
    /// Queue `Wait`: the queue's later work waits for `fence` to reach
    /// `value`.
    fn wait(&self, queue: u32, fence: FenceRef, value: u64) {
        let _ = (queue, fence, value);
    }
    /// Queue `PresentX`: `present` runs in the queue's order: now, or once the operations held in
    /// front of it have run, like a submission. The default runs it now.
    fn present(&self, queue: u32, present: Box<dyn FnOnce() + Send>) {
        let _ = queue;
        present();
    }
    /// Ticks per second of the queue's timestamps; `None` if unknown.
    fn timestamp_frequency(&self, queue: u32) -> Option<u64> {
        let _ = queue;
        None
    }
    /// The host device lists record on; `None` records state only.
    fn device(&self) -> Option<&'static crate::host::Host> {
        None
    }
    /// Whether the card passed `point` on host queue `queue`, waiting up
    /// to `timeout`. The default has no card: always.
    fn reached(&self, queue: u32, point: u64, timeout: Duration) -> bool {
        let _ = (queue, point, timeout);
        true
    }
}

/// Makes the host device, once per process.
pub type MakeHost = fn() -> Result<&'static dyn Host, String>;

static MAKE_HOST: OnceLock<MakeHost> = OnceLock::new();
static HOST: OnceLock<Result<&'static dyn Host, String>> = OnceLock::new();

/// Says how the host device is made, in place of the run's
/// ([`crate::sub::run_host`]); the harness uses it. Only the first call
/// counts, and only before the first device creation.
pub fn use_host(make: MakeHost) {
    let _ = MAKE_HOST.set(make);
}

/// The host device, made at the first call (device creation); the reason
/// if there is none.
pub fn host() -> Result<&'static dyn Host, &'static str> {
    HOST.get_or_init(|| match MAKE_HOST.get() {
        Some(make) => make(),
        None => crate::sub::run_host(),
    })
    .as_ref()
    .map(|h| *h)
    .map_err(String::as_str)
}

/// The host device if device creation made it; never makes it.
pub fn made_host() -> Option<&'static dyn Host> {
    HOST.get()?.as_ref().ok().copied()
}

/// The title's general allocator (`XMemAlloc`, `XMemFree`), for committed
/// resource memory.
pub type AllocFn = extern "system" fn(usize, u64) -> *mut c_void;
pub type FreeFn = extern "system" fn(*mut c_void, u64);

static ALLOCATOR: OnceLock<(AllocFn, FreeFn)> = OnceLock::new();

/// Hands the layer the title's general allocator; the system layer calls
/// it when the layer is chosen, before the device is made.
pub fn use_allocator(alloc: AllocFn, free: FreeFn) {
    let _ = ALLOCATOR.set((alloc, free));
}

/// The title's general allocator, once given.
pub fn allocator() -> Option<(AllocFn, FreeFn)> {
    ALLOCATOR.get().copied()
}

/// The two leading arguments of a method that returns a struct through a hidden pointer. The console's out-of-line
/// tables are called as free functions, so the title passes the result storage first and the object second (its
/// device setup at 0x142478731 calls device 0xd0 so); a member-function caller passes the object first. `ours` says
/// which of the two is the object; when neither or both are, the object is taken first.
pub(crate) fn hidden_return<T>(a: *mut c_void, b: *mut c_void, ours: impl Fn(*const c_void) -> bool) -> (This, *mut T) {
    if ours(b) && !ours(a) { (b.cast_const().cast(), a.cast()) } else { (a.cast_const().cast(), b.cast()) }
}

/// Whether `p` points at an object whose function table is one of `tables`.
pub(crate) fn has_table(p: *const c_void, tables: &[*const *const ()]) -> bool {
    // SAFETY: both candidates are pointers the title passed for an object or for result storage, each at least a
    // pointer wide.
    !p.is_null() && tables.contains(&unsafe { p.cast::<*const *const ()>().read_unaligned() })
}

/// Writes `value` to the title's out slot, if it gave one.
pub(crate) fn put<T>(out: *mut T, value: T) {
    if !out.is_null() {
        // SAFETY: a non-null out pointer is the title's slot for a `T`.
        unsafe { out.write(value) };
    }
}

/// Logs `what` once per call site.
macro_rules! once {
    ($level:ident, $($arg:tt)+) => {{
        static SAID: ::std::sync::atomic::AtomicBool = ::std::sync::atomic::AtomicBool::new(false);
        // (Looked at first: on a path many threads take, a write each time is what costs.)
        if !SAID.load(::std::sync::atomic::Ordering::Relaxed) && !SAID.swap(true, ::std::sync::atomic::Ordering::Relaxed) {
            ::tracing::$level!($($arg)+);
        }
    }};
}
pub(crate) use once;
