//! The object methods tied to this layer: the name setter (kept for the
//! host copies' names) and the device-child method (this layer's device).
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use crate::object::{DEVICE, HRESULT, Iid, S_OK, This, answer, get_private_data, set_private_data};

/// Fills a D3D12 table's object methods: private data and name (setting
/// an interface as private data stays unwritten).
pub(crate) const fn d3d12_object<const N: usize>(mut f: [*const (); N]) -> [*const (); N] {
    f[3] = get_private_data as *const (); // 0x18
    f[4] = set_private_data as *const (); // 0x20
    f[6] = set_name as *const (); // 0x30
    f
}

/// The names the title gave its objects, by object, while host objects are
/// named (`crate::host::names_on`): each is taken by the naming of the
/// object's host copy ([`title_name`]).
static NAMED: std::sync::Mutex<Option<std::collections::HashMap<usize, String>>> = std::sync::Mutex::new(None);

/// The name the title gave object `this`, once: for the name of its host
/// copy. (Taken, not read: an object that ends with its name still here
/// would hand it to the next one made at its address.)
pub(crate) fn title_name(this: This) -> Option<String> {
    NAMED.lock().unwrap_or_else(|e| e.into_inner()).as_mut()?.remove(&(this as usize))
}

/// The object methods' name setter: names reach our log, and the host copy
/// made after it where host objects are named.
pub(crate) extern "system" fn set_name(this: This, name: *const u16) -> HRESULT {
    let name = if name.is_null() {
        String::new()
    } else {
        // SAFETY: a non-null name is NUL-terminated UTF-16.
        let len = (0..).take_while(|&i| unsafe { *name.add(i) } != 0).count();
        // SAFETY: `len` units were just read.
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(name, len) })
    };
    tracing::trace!(object = ?this, %name, "object: named");
    crate::resource::named(this, &name);
    if crate::host::names_on() && !name.is_empty() {
        static COUNTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !COUNTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            tracing::debug!(%name, "object names: the title names its objects, the first");
        }
        let mut named = NAMED.lock().unwrap_or_else(|e| e.into_inner());
        named.get_or_insert_default().insert(this as usize, name);
    }
    S_OK
}

/// The device-child method: the device that made the object, as any of
/// the interfaces the device itself answers to.
pub(crate) extern "system" fn parent_device(_: This, iid: *const Iid, out: *mut This) -> HRESULT {
    let device = crate::device::device();
    answer(
        DEVICE,
        iid,
        crate::device::is_device(iid).then_some(device),
        out,
    )
}
