//! Root signature serialization: the three `d3d12_xs.dll` entries.
//!
//! Serializing goes to the host's `D3D12SerializeRootSignature` (or its versioned form): the description is laid out
//! as on PC, and the blob it returns works as the console's, whose two methods sit in the same slots. The console's
//! own flags (bit 24 and up) are dropped first: the host refuses them. They are kept per blob ([`console_flags`]), so
//! the layer that parses the blob at root signature creation still sees them (`FORCE_MEMORY_BASED_ABI` spills every
//! parameter). The title itself never sets it (title): its only serializer calls are 0x14247FC40 (an empty local root
//! signature, flags 0x80) and 0x1455AC630 (flags read as a 16-bit field of a packed description, reached from
//! 0x140FA09F0), so bit 24 cannot be set there.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::HashMap;
use std::ffi::{CStr, c_void};
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
use std::sync::{Mutex, OnceLock};

use crate::object::{E_INVALIDARG, E_NOTIMPL, HRESULT, Iid};

/// The console's root signature flags: bit 24 and up.
pub const CONSOLE_FLAGS: u32 = 0xff00_0000;
/// Every root parameter is spilled to memory.
pub const FORCE_MEMORY_BASED_ABI: u32 = 0x0100_0000;

/// Console flags of blobs serialized with some, by the blob's bytes.
fn kept() -> &'static Mutex<HashMap<u64, u32>> {
    static KEPT: OnceLock<Mutex<HashMap<u64, u32>>> = OnceLock::new();
    KEPT.get_or_init(Mutex::default)
}

fn blob_key(bytes: &[u8]) -> u64 {
    BuildHasherDefault::<DefaultHasher>::default().hash_one(bytes)
}

/// The console flags the description of `blob` had when it was serialized here (0 for any other blob).
pub fn console_flags(blob: &[u8]) -> u32 {
    kept().lock().unwrap_or_else(|e| e.into_inner()).get(&blob_key(blob)).copied().unwrap_or(0)
}

/// Keeps `flags`' console bits for the blob a serializer call just returned. Two descriptions that differ only in
/// console flags make the same blob: the last serialized decides (a blob without them clears the entry).
fn keep(flags: u32, hr: HRESULT, blob: *mut *mut c_void) {
    if hr < 0 || blob.is_null() {
        return;
    }
    if flags & CONSOLE_FLAGS == 0 && kept().lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
        return;
    }
    // SAFETY: on success the out slot holds an `ID3DBlob`: IUnknown, then GetBufferPointer (3) and GetBufferSize (4).
    let bytes = unsafe {
        let b = *blob;
        if b.is_null() {
            return;
        }
        let vtable = *(b as *const *const usize);
        let pointer: extern "system" fn(*mut c_void) -> *const u8 = std::mem::transmute(*vtable.add(3));
        let size: extern "system" fn(*mut c_void) -> usize = std::mem::transmute(*vtable.add(4));
        std::slice::from_raw_parts(pointer(b), size(b))
    };
    let mut kept = kept().lock().unwrap_or_else(|e| e.into_inner());
    if flags & CONSOLE_FLAGS == 0 {
        kept.remove(&blob_key(bytes));
    } else {
        kept.insert(blob_key(bytes), flags & CONSOLE_FLAGS);
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Desc {
    parameter_count: u32,
    parameters: *const c_void,
    sampler_count: u32,
    samplers: *const c_void,
    flags: u32,
}

/// Every version's description starts with the fields of [`Desc`].
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VersionedDesc {
    version: u32,
    desc: Desc,
}

type Serialize =
    unsafe extern "system" fn(*const Desc, u32, *mut *mut c_void, *mut *mut c_void) -> HRESULT;
type SerializeVersioned =
    unsafe extern "system" fn(*const VersionedDesc, *mut *mut c_void, *mut *mut c_void) -> HRESULT;

/// An export of the host's `d3d12.dll` in System32, looked up once.
fn host_export(cache: &OnceLock<Option<usize>>, name: &CStr) -> Option<usize> {
    *cache.get_or_init(|| {
        use windows_sys::Win32::System::LibraryLoader::{
            GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
        };
        let dll: Vec<u16> = "d3d12.dll".encode_utf16().chain([0]).collect();
        // SAFETY: a NUL-terminated name; System32 only.
        let module = unsafe {
            LoadLibraryExW(
                dll.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if module.is_null() {
            return None;
        }
        // SAFETY: a loaded module and a NUL-terminated name.
        unsafe { GetProcAddress(module, name.as_ptr().cast()) }.map(|f| f as usize)
    })
}

fn without_console_flags(desc: Desc) -> Desc {
    if desc.flags & CONSOLE_FLAGS != 0 {
        tracing::debug!(
            flags = format_args!("{:#x}", desc.flags),
            "root signature: the console's flags dropped"
        );
    }
    Desc {
        flags: desc.flags & !CONSOLE_FLAGS,
        ..desc
    }
}

/// `d3d12_xs!D3D12SerializeRootSignature`.
pub extern "system" fn serialize(
    desc: *const Desc,
    version: u32,
    blob: *mut *mut c_void,
    error: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(&desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    static FUNCTION: OnceLock<Option<usize>> = OnceLock::new();
    let Some(address) = host_export(&FUNCTION, c"D3D12SerializeRootSignature") else {
        tracing::warn!("root signatures: no host d3d12.dll to serialize them");
        return E_NOTIMPL;
    };
    // SAFETY: the export has this signature; it takes what the title passed.
    let hr = unsafe {
        std::mem::transmute::<usize, Serialize>(address)(
            &without_console_flags(desc),
            version,
            blob,
            error,
        )
    };
    keep(desc.flags, hr, blob);
    hr
}

/// `d3d12_xs!D3D12SerializeVersionedRootSignature`.
pub extern "system" fn serialize_versioned(
    desc: *const VersionedDesc,
    blob: *mut *mut c_void,
    error: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(&desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    static FUNCTION: OnceLock<Option<usize>> = OnceLock::new();
    let Some(address) = host_export(&FUNCTION, c"D3D12SerializeVersionedRootSignature") else {
        tracing::warn!("root signatures: no host d3d12.dll to serialize them");
        return E_NOTIMPL;
    };
    let flags = desc.desc.flags;
    let desc = VersionedDesc {
        desc: without_console_flags(desc.desc),
        ..desc
    };
    // SAFETY: the export has this signature; it takes what the title passed.
    let hr = unsafe { std::mem::transmute::<usize, SerializeVersioned>(address)(&desc, blob, error) };
    keep(flags, hr, blob);
    hr
}

type Deserialize =
    unsafe extern "system" fn(*const u8, usize, *const Iid, *mut *mut c_void) -> HRESULT;

/// `d3d12_xs!D3D12CreateRootSignatureDeserializer`: our blobs are the
/// host's serialization, so the host's deserializer reads them, and its
/// object (IUnknown, then the description getter) is laid out as the
/// console's. The title's upscaler asks with the PC interface id.
pub extern "system" fn create_deserializer(
    blob: *const u8,
    size: usize,
    iid: *const Iid,
    out: *mut *mut c_void,
) -> HRESULT {
    if blob.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    static FUNCTION: OnceLock<Option<usize>> = OnceLock::new();
    let Some(address) = host_export(&FUNCTION, c"D3D12CreateRootSignatureDeserializer") else {
        tracing::warn!("root signatures: no host d3d12.dll to deserialize them");
        return E_NOTIMPL;
    };
    // SAFETY: the export has this signature; it takes what the title passed.
    unsafe { std::mem::transmute::<usize, Deserialize>(address)(blob, size, iid, out) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serializes an empty 1.1 description with `flags`; the blob's bytes.
    fn blob(flags: u32) -> Option<Vec<u8>> {
        let desc = VersionedDesc {
            version: 2,
            desc: Desc { parameter_count: 0, parameters: std::ptr::null(), sampler_count: 0, samplers: std::ptr::null(), flags },
        };
        let (mut b, mut e) = (std::ptr::null_mut(), std::ptr::null_mut());
        let hr = serialize_versioned(&desc, &mut b, &mut e);
        if hr == E_NOTIMPL {
            return None;
        }
        assert!(hr >= 0, "serialized: {hr:#x}");
        // SAFETY: a blob from the host serializer: pointer (3), size (4), release (2).
        unsafe {
            let vtable = *(b as *const *const usize);
            let pointer: extern "system" fn(*mut c_void) -> *const u8 = std::mem::transmute(*vtable.add(3));
            let size: extern "system" fn(*mut c_void) -> usize = std::mem::transmute(*vtable.add(4));
            let release: extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(*vtable.add(2));
            let out = std::slice::from_raw_parts(pointer(b), size(b)).to_vec();
            release(b);
            Some(out)
        }
    }

    #[test]
    fn console_flags_are_dropped_for_the_host_and_kept_by_blob() {
        // ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT (1) and the spill-all flag.
        let Some(without) = blob(1) else { return };
        let with = blob(1 | FORCE_MEMORY_BASED_ABI).unwrap();
        // The host saw no console flag: the same blob as without it.
        assert_eq!(with, without);
        // So the flag is kept for those bytes; any other blob has none.
        assert_eq!(console_flags(&with), FORCE_MEMORY_BASED_ABI);
        assert_eq!(console_flags(&blob(4).unwrap()), 0);
        assert_eq!(console_flags(b"not a blob"), 0);
        // The same description serialized again without it: the last one decides.
        blob(1).unwrap();
        assert_eq!(console_flags(&with), 0);
    }
}
