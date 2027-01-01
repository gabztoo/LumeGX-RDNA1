//! The title's root signatures: parsed once at creation to a [`RootLayout`], the user word each
//! root parameter starts at. Graphics parameters start at word 8 and may run to word 32, compute ones at word 4 to
//! word 16; a table takes 1 word (the low 32 bits of its address), a root view 2, constants their count.
//! A parameter past the limit is spilled: its words are kept after the stage's own and go to the program in a table
//! ([`Spill`]; the SPIR-V route only).

use std::ffi::c_void;
use std::mem::offset_of;

use lgx_gpu_common::root::{FORCE_MEMORY_BASED_ABI, console_flags};
use lgx_gpu_common::object::{self, ROOT_SIGNATURE as KIND, answer, guid, hand_out, missing_table, release_boxed};
use windows::Win32::Graphics::Direct3D12::{
    D3D_ROOT_SIGNATURE_VERSION_1_1, D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS, D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
    D3D12CreateVersionedRootSignatureDeserializer, ID3D12VersionedRootSignatureDeserializer,
};
use windows::core::Interface;

use super::{
    E_INVALIDARG, HRESULT, IID_DEVICE_CHILD, IID_OBJECT, IID_UNKNOWN, Iid, Object, Table, This, d3d12_object, is_ours,
    parent_device, put,
};

/// `ID3D12RootSignature`.
pub const IID: Iid = guid(0xc54a6b66, 0x72df, 0x4ee8, [0x8b, 0xe5, 0xa9, 0x46, 0xa1, 0x42, 0x92, 0x14]);
const IIDS: [Iid; 4] = [IID, IID_DEVICE_CHILD, IID_OBJECT, IID_UNKNOWN];

/// IUnknown 3, object 4, device child 1, room.
pub const SLOTS: usize = 16;

/// The most root parameters a root signature has (the 64-DWORD limit).
pub const MAX_PARAMS: usize = 64;
/// First user word and word limit of graphics and compute parameters.
pub const GFX_BASE: u8 = 8;
pub const GFX_LIMIT: u8 = 32;
pub const CS_BASE: u8 = 4;
pub const CS_LIMIT: u8 = 16;
/// A parameter with no words anywhere.
pub const SPILLED: u8 = u8::MAX;

/// What of a root signature a stage's programs read from memory: the words of the parameters that did not fit, in
/// order, then the bound heaps' addresses where every parameter is in memory and the programs index the heaps. The
/// table's address is in user words 0 and 1.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Spill {
    pub words: u8,
    /// Every parameter is in memory (`FORCE_MEMORY_BASED_ABI`).
    pub all: bool,
    /// The heaps indexed directly, with `all`: bit 0 the views, bit 1 the samplers.
    pub heaps: u8,
}

impl Spill {
    pub fn any(self) -> bool {
        self.words != 0 || self.heaps != 0
    }
}

/// Where each root parameter's words go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RootLayout {
    pub params: u8,
    /// The console's flags the root signature was serialized with (`lgx_gpu_common::root::console_flags`).
    pub console: u32,
    /// First graphics user word per parameter: from [`GFX_LIMIT`] on a spilled one, or [`SPILLED`].
    pub gfx: [u8; MAX_PARAMS],
    /// First compute user word per parameter: from [`CS_LIMIT`] on a spilled one, or [`SPILLED`].
    pub cs: [u8; MAX_PARAMS],
    pub gfx_spill: Spill,
    pub cs_spill: Spill,
}

impl RootLayout {
    /// The layout of parameters taking `words` words each.
    pub fn from_words(words: &[u8]) -> RootLayout {
        Self::with_flags(words, 0, 0)
    }

    /// As [`RootLayout::from_words`], under the console flags `console`: with `FORCE_MEMORY_BASED_ABI` every
    /// parameter spills. `heaps`: those its programs index ([`Spill::heaps`]).
    pub fn with_flags(words: &[u8], console: u32, heaps: u8) -> RootLayout {
        let spill_all = console & FORCE_MEMORY_BASED_ABI != 0;
        let place = |base: u8, limit: u8| {
            let mut out = [SPILLED; MAX_PARAMS];
            let (mut at, mut spilled) = (base, 0u8);
            for (o, &n) in out.iter_mut().zip(words) {
                if !spill_all && at.saturating_add(n) <= limit {
                    *o = at;
                    at += n;
                } else if usize::from(limit) + usize::from(spilled) + usize::from(n) <= crate::rec::state::USER_WORDS {
                    *o = limit + spilled;
                    spilled += n;
                }
            }
            (out, Spill { words: spilled, all: spill_all, heaps: if spill_all { heaps } else { 0 } })
        };
        let ((gfx, gfx_spill), (cs, cs_spill)) = (place(GFX_BASE, GFX_LIMIT), place(CS_BASE, CS_LIMIT));
        RootLayout {
            params: words.len().min(MAX_PARAMS) as u8,
            console,
            gfx,
            cs,
            gfx_spill,
            cs_spill,
        }
    }

    /// Every parameter spills: the root signature has `FORCE_MEMORY_BASED_ABI`.
    pub fn spills_all(&self) -> bool {
        self.console & FORCE_MEMORY_BASED_ABI != 0
    }

    pub fn spills(&self) -> (bool, bool) {
        (self.gfx_spill.words != 0, self.cs_spill.words != 0)
    }
}

#[repr(C)]
struct RootSignature {
    obj: Object,
    layout: RootLayout,
    params: Vec<Param>,
}
const _: () = assert!(offset_of!(RootSignature, layout) == 0x10);

/// What a root parameter is (for the frame dump's look at a draw's bindings).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Param {
    Constants(u32),
    /// A descriptor table, how many descriptors its ranges name (an unbounded range counts as `u32::MAX`), and its
    /// first 8 ranges, a byte each: the range type (bits 6-7: SRV, UAV, CBV, sampler) and its count (bits 0-5, at most
    /// 63).
    Table(u32, u64),
    /// A root view: CBV, SRV or UAV (`D3D12_ROOT_PARAMETER_TYPE` 2, 3, 4).
    View(u32),
}

impl Param {
    fn words(self) -> u8 {
        match self {
            Param::Constants(n) => n.min(64) as u8,
            Param::Table(..) => 1,
            Param::View(_) => 2,
        }
    }
}

/// The parameters of a serialized root signature, and the heaps its programs index ([`Spill::heaps`]).
fn parse(blob: &[u8]) -> Result<(Vec<Param>, u8), String> {
    let mut raw = std::ptr::null_mut();
    // SAFETY: the title's blob and its length; the out pointer is a local.
    unsafe {
        D3D12CreateVersionedRootSignatureDeserializer(
            blob.as_ptr().cast(),
            blob.len(),
            &ID3D12VersionedRootSignatureDeserializer::IID,
            &mut raw,
        )
    }
    .map_err(|e| e.to_string())?;
    // SAFETY: the deserializer the call made, owned from here.
    let de = unsafe { ID3D12VersionedRootSignatureDeserializer::from_raw(raw) };
    // SAFETY: the description lives as long as `de`; version 1.1 as asked.
    let desc = unsafe { &(*de.GetRootSignatureDescAtVersion(D3D_ROOT_SIGNATURE_VERSION_1_1).map_err(|e| e.to_string())?).Anonymous.Desc_1_1 };
    if desc.NumParameters as usize > MAX_PARAMS {
        return Err(format!("{} parameters", desc.NumParameters));
    }
    let params = if desc.NumParameters == 0 {
        &[][..]
    } else {
        // SAFETY: the description's parameter array.
        unsafe { std::slice::from_raw_parts(desc.pParameters, desc.NumParameters as usize) }
    };
    // D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED 0x400, SAMPLER_HEAP_DIRECTLY_INDEXED 0x800.
    let heaps = (desc.Flags.0 as u32 >> 10 & 3) as u8;
    let params = params
        .iter()
        .map(|p| match p.ParameterType {
            // SAFETY: the union member the type names.
            D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS => Param::Constants(unsafe { p.Anonymous.Constants.Num32BitValues }),
            D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE => {
                // SAFETY: the union member the type names, and its range array.
                let t = unsafe { p.Anonymous.DescriptorTable };
                let ranges = if t.NumDescriptorRanges == 0 || t.pDescriptorRanges.is_null() {
                    &[][..]
                } else {
                    // SAFETY: as above.
                    unsafe { std::slice::from_raw_parts(t.pDescriptorRanges, t.NumDescriptorRanges as usize) }
                };
                let kinds = ranges.iter().take(8).enumerate().fold(0u64, |k, (i, r)| {
                    k | (u64::from(r.RangeType.0 as u8 & 3) << 6 | u64::from(r.NumDescriptors.min(63) as u8)) << (8 * i)
                });
                Param::Table(ranges.iter().fold(0u32, |n, r| n.saturating_add(r.NumDescriptors)), kinds)
            }
            t => Param::View(t.0 as u32),
        })
        .collect();
    Ok((params, heaps))
}

/// Device `CreateRootSignature(node mask, blob, length, iid, out)` (0x80).
pub(crate) extern "system" fn create(
    _: This,
    _nodes: u32,
    blob: *const c_void,
    len: usize,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    if blob.is_null() || len == 0 {
        put(out, std::ptr::null());
        return E_INVALIDARG;
    }
    // SAFETY: the title's blob of `len` bytes, read during the call.
    let bytes = unsafe { std::slice::from_raw_parts(blob.cast::<u8>(), len) };
    let (layout, params) = match parse(bytes) {
        Ok((params, heaps)) => (RootLayout::with_flags(&params.iter().map(|p| p.words()).collect::<Vec<_>>(), console_flags(bytes), heaps), params),
        Err(why) => {
            tracing::warn!("lgx: root signature refused: {why}");
            put(out, std::ptr::null());
            return E_INVALIDARG;
        }
    };
    let (gs, cs) = layout.spills();
    if layout.spills_all() {
        super::once!(info, "lgx: a root signature with FORCE_MEMORY_BASED_ABI: its words go in tables on the SPIR-V route, nowhere on the other");
    } else if gs || cs {
        super::once!(info, "lgx: a root signature spills (graphics {gs}, compute {cs}): into tables on the SPIR-V route, nowhere on the other");
    }
    hand_out(KIND, Box::new(RootSignature { obj: Object::new(&TABLE), layout, params }), iid, &IIDS, out)
}

extern "system" fn query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    answer(KIND, iid, object::is(iid, &IIDS).then_some(this), out)
}

extern "system" fn release(this: This) -> u32 {
    release_boxed::<RootSignature>(this)
}

static TABLE: Table<SLOTS> = {
    let mut f = d3d12_object(missing_table::<KIND, SLOTS>());
    f[0] = query as *const ();
    f[2] = release as *const ();
    f[7] = parent_device as *const (); // 0x38
    Table(f)
};
pub(crate) fn table() -> &'static Table<SLOTS> { &TABLE } // the slot coverage

/// The layout of `p`, if it is one of our root signatures.
pub fn layout(p: This) -> Option<RootLayout> {
    // SAFETY: ours by its table; the title holds it during the call.
    is_ours(p, &TABLE).then(|| unsafe { (*p.cast::<RootSignature>()).layout })
}

/// The parameters of `p`, if it is one of our root signatures.
///
/// # Safety
/// The title holds `p` while the result is used.
pub unsafe fn params<'a>(p: This) -> Option<&'a [Param]> {
    // SAFETY: ours by its table; alive per the caller.
    is_ours(p, &TABLE).then(|| unsafe { (&*p.cast::<RootSignature>()).params.as_slice() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_placed_from_each_stage_base() {
        let l = RootLayout::from_words(&[4, 2, 1, 16, 1]);
        assert_eq!(&l.gfx[..5], &[8, 12, 14, 15, 31]);
        assert_eq!(&l.cs[..5], &[4, 8, 10, 16, 11]);
        assert_eq!((l.cs_spill, l.gfx_spill.any()), (Spill { words: 16, all: false, heaps: 0 }, false));
        assert_eq!(l.spills(), (false, true));
        assert!(!l.spills_all());
    }

    #[test]
    fn force_memory_based_abi_spills_every_parameter() {
        let l = RootLayout::with_flags(&[1, 2], FORCE_MEMORY_BASED_ABI | 0x1, 3);
        assert!(l.spills_all());
        assert_eq!(&l.gfx[..3], &[32, 33, SPILLED]);
        assert_eq!(&l.cs[..3], &[16, 17, SPILLED]);
        assert_eq!(l.gfx_spill, Spill { words: 3, all: true, heaps: 3 });
        assert_eq!(l.spills(), (true, true));
        // Another console flag spills nothing by itself.
        let other = RootLayout::with_flags(&[1, 2], 0x0200_0000, 3);
        assert_eq!((&other.gfx[..2], other.spills_all()), (&[8, 9][..], false));
    }
}
