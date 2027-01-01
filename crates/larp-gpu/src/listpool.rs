//! The D3D12 command list objects of the host lists, apart from the host lists themselves.
//!
//! D3D12 lets a list be reset as soon as it was sent, onto another allocator: what the card
//! still reads is the allocator's memory, not the object's. So a host list
//! (`crate::host::HostList`) has an object only from its opening to its sending: it takes one
//! here when it is opened (its lists beside it when they are recorded), and the flight gives
//! them back right behind `ExecuteCommandLists` (`crate::host::Host::execute_late`). The host
//! list stays with its flight until the card is done: with it the leases of the allocators
//! (`crate::allocators`), which are not reset before, and all its commands name.
//!
//! A title makes some 600 lists, and two or three frames of them are in flight: each held an
//! object with the driver's own memory for it (some 0.3 MB of commit on an RX 5700 XT), for
//! about 200 recorded a frame.
//!
//! None is let go: how many there are is the most that were recording, or recorded and not sent
//! yet, at once.

use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

/// A list object of the direct type, as [`Faces`], and what stands for it where another thread carries its calls out
/// (`crate::carry`), once it was asked for.
pub(crate) struct Object {
    faces: Faces,
    stand: std::sync::OnceLock<Option<crate::carry::Stand>>,
}

impl std::ops::Deref for Object {
    type Target = Faces;
    #[inline]
    fn deref(&self) -> &Faces {
        &self.faces
    }
}

/// A list, and the same as `ID3D12GraphicsCommandList7` for its
/// `Barrier` (`crate::barriers`) and as `ID3D12GraphicsCommandList9`, where the host has it, for its
/// depth bias (`crate::pipeline::dynbias`): cast once, when it is made.
pub(crate) struct Faces {
    pub(crate) list: ID3D12GraphicsCommandList,
    pub(crate) list7: ID3D12GraphicsCommandList7,
    pub(crate) list9: Option<ID3D12GraphicsCommandList9>,
}

// SAFETY: D3D12 objects are free-threaded; one host list, or the pool, has it at a time.
unsafe impl Send for Object {}

impl Object {
    fn new(list: ID3D12GraphicsCommandList) -> windows::core::Result<Object> {
        let (list7, list9) = (list.cast()?, list.cast().ok());
        ALIVE.fetch_add(1, Relaxed);
        Ok(Object { faces: Faces { list, list7, list9 }, stand: std::sync::OnceLock::new() })
    }

    /// What stands for it. None: there was no memory for that.
    pub(crate) fn stand(&self) -> Option<&crate::carry::Stand> {
        self.stand.get_or_init(|| crate::carry::Stand::of(&self.faces)).as_ref()
    }
}

impl Drop for Object {
    fn drop(&mut self) {
        ALIVE.fetch_sub(1, Relaxed);
    }
}

static ALIVE: AtomicU64 = AtomicU64::new(0);

/// The closed objects no host list has, the last given back on top.
static IDLE: Mutex<Vec<Object>> = Mutex::new(Vec::new());

fn idle() -> MutexGuard<'static, Vec<Object>> {
    IDLE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A closed list object: one given back, or a new one of `device`, the host's.
#[track_caller]
pub(crate) fn take(device: &ID3D12Device) -> windows::core::Result<Object> {
    if let Some(object) = idle().pop() {
        return Ok(object);
    }
    crate::made::at("list", 0);
    let list = crate::allocators::closed_list(crate::allocators::DIRECT, device)?;
    #[cfg(feature = "diagnostics")]
    crate::passes::watch(&list);
    crate::host::LISTS[1].fetch_add(1, Relaxed);
    Object::new(list)
}

/// `object`, closed, for the next host list that is opened. The card may still run what was
/// sent of it.
pub(crate) fn give(object: Object) {
    idle().push(object);
}

/// `LARP_LIST_BACK_EARLY` (on; `0` turns it off): a flight gives its list objects back when it
/// was sent, not when it has landed. Never with device-removed data on (`crate::host::dred_on`):
/// its report tells the lists on the card by their objects.
pub(crate) fn early() -> bool {
    static ON: AtomicU8 = AtomicU8::new(2);
    match ON.load(Relaxed) {
        2 => {
            let on = crate::perf_flags::speed_on("LARP_LIST_BACK_EARLY") && !crate::host::dred_on();
            ON.store(u8::from(on), Relaxed);
            on
        }
        on => on == 1,
    }
}

/// List objects alive, and those no host list has.
pub(crate) fn counts() -> [u64; 2] {
    [ALIVE.load(Relaxed), idle().len() as u64]
}

/// Where the list objects and the host lists are, for the memory lines (`crate::hostmem`).
pub(crate) fn line() -> String {
    let [alive, idle] = counts();
    let recording = crate::allocators::recording();
    let [flights, landed, ahead, copies] = crate::host::lists_out();
    let hosts = crate::host::ALIVE[0].load(Relaxed);
    let kept = crate::list::idle_lists() as u64;
    let when = if early() { "sent" } else { "landed" };
    let [help, free] = crate::host::help_longest();
    format!(
        "command list objects (given back when {when}): {alive} alive, {idle} idle, {recording} recording, {} recorded and \
         to be sent or in flight; the layer's own beside them {ahead} for sends ahead and {copies} of the copy queue. Host \
         lists {hosts}: {kept} idle, {flights} in flight, {landed} landed and not given back yet, {} with the title's lists \
         or the layer's; since the start {} given back by the submitting thread (LARP_LAND_HELP; the longest call {help:.1} ms), \
         {free:.1} ms the longest that lists' scratch memory took to free, on any thread, and {} draws and dispatches \
         left out for want of a descriptor slot",
        alive.saturating_sub(idle + recording),
        hosts.saturating_sub(kept + flights + landed),
        crate::host::helped(),
        crate::slotsout::left(),
    )
}
