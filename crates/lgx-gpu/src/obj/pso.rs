//! The title's pipeline object: `{Object, packet
//! [u32;8] @0x10}` and the [`Template`] it was created from. The title
//! copies the 32-byte packet inline into its list state; the draw path
//! reads the pipeline back from that copy.
//!
//! Packet words: 0 kind (1 graphics, 2 compute), 1 serial (never zero: the
//! newer title tests word 1), 2-3 the object's address, the rest zero.

use std::mem::offset_of;
use std::sync::atomic::{AtomicU32, Ordering};

use lgx_gpu_common::object::{
    self, PIPELINE as KIND, answer, guid, hand_out, missing_table, release_boxed,
};
use windows::Win32::Graphics::Direct3D12::{D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_GRAPHICS_PIPELINE_STATE_DESC};

use super::{
    E_FAIL, E_INVALIDARG, HRESULT, IID_DEVICE_CHILD, IID_OBJECT, IID_PAGEABLE, IID_UNKNOWN, Iid, Object, Table, This,
    d3d12_object, is_ours, once, parent_device, put,
};
use crate::pso::table::Answers;
use crate::pso::template::{Parsed, Template, TemplateError, parse_compute, parse_graphics, parse_stream};

/// `ID3D12PipelineState`.
pub const IID: Iid = guid(0x765a30f3, 0xf624, 0x4c6f, [0xa8, 0x28, 0xac, 0xe9, 0x48, 0x62, 0x24, 0x45]);
const IIDS: [Iid; 5] = [IID, IID_PAGEABLE, IID_DEVICE_CHILD, IID_OBJECT, IID_UNKNOWN];

/// IUnknown 3, object 4, device child 1, pipeline state 1, room.
pub const SLOTS: usize = 24;

/// Packet word 0.
pub const KIND_GRAPHICS: u32 = 1;
pub const KIND_COMPUTE: u32 = 2;

/// The packet as the title copies it.
pub type Packet = [u32; 8];

#[repr(C)]
pub struct Pso {
    obj: Object,
    packet: Packet,
    p: PsoPriv,
}

/// Ours, past the console layout.
struct PsoPriv {
    template: Template,
    /// The card pipelines its draws and dispatches got.
    answers: Answers,
}

const _: () = assert!(offset_of!(Pso, packet) == 0x10);

static SERIAL: AtomicU32 = AtomicU32::new(1);

/// The serial and template of the pipeline a packet names, and what its draws
/// were answered so far, if it names one of ours.
///
/// # Safety
/// A non-zero packet is a copy of a live pipeline's packet: the title keeps
/// a pipeline alive while lists that bind it are recorded or executing.
pub unsafe fn template_of<'a>(packet: &Packet) -> Option<(u32, &'a Template, &'a Answers)> {
    let kind = packet[0];
    if !(KIND_GRAPHICS..=KIND_COMPUTE).contains(&kind) || packet[1] == 0 {
        return None;
    }
    let this = ((u64::from(packet[3]) << 32) | u64::from(packet[2])) as usize as This;
    if !is_ours(this, &TABLE) {
        return None;
    }
    // SAFETY: ours by its table, alive per the caller.
    let pso = unsafe { &*this.cast::<Pso>() };
    (pso.packet == *packet).then_some((packet[1], &pso.p.template, &pso.p.answers))
}

/// The template of one of our pipeline objects, if `this` is one.
///
/// # Safety
/// The caller holds a reference to `this` for as long as `'a`.
pub unsafe fn template<'a>(this: This) -> Option<&'a Template> {
    // SAFETY: ours by its table, alive per the caller.
    is_ours(this, &TABLE).then(|| &unsafe { &*this.cast::<Pso>() }.p.template)
}

/// Makes the object for a parsed description and hands it out, after
/// enqueuing the programs.
fn finish(parsed: Result<Parsed<'_>, TemplateError>, iid: *const Iid, out: *mut This) -> HRESULT {
    let parsed = match parsed {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!("lgx: pipeline description refused: {e}");
            return E_INVALIDARG;
        }
    };
    parsed.enqueue();
    let kind = match parsed.template {
        Template::Graphics(_) => KIND_GRAPHICS,
        Template::Compute(_) => KIND_COMPUTE,
    };
    let mut pso = Box::new(Pso { obj: Object::new(&TABLE), packet: [0; 8], p: PsoPriv { template: parsed.template, answers: Answers::default() } });
    let serial = SERIAL.fetch_add(1, Ordering::Relaxed).max(1);
    crate::pso::table::created(&parsed);
    let at = (&raw const *pso) as usize as u64;
    pso.packet = [kind, serial, at as u32, (at >> 32) as u32, 0, 0, 0, 0];
    hand_out(KIND, pso, iid, &IIDS, out)
}

/// The object of a template with its programs, as creation makes it.
#[cfg(test)]
pub(crate) fn of_template(template: Template, programs: Vec<crate::pso::template::Program<'_>>) -> This {
    let mut out: This = std::ptr::null();
    assert_eq!(finish(Ok(Parsed { template, programs }), &IID_UNKNOWN, &mut out), 0);
    out
}

/// Device `CreateGraphicsPipelineState(desc, iid, out)` (0x50).
pub(crate) extern "system" fn create_graphics(
    _: This,
    desc: *const D3D12_GRAPHICS_PIPELINE_STATE_DESC,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    put(out, std::ptr::null());
    // SAFETY: the title's description, valid for this call; its programs are
    // only read inside it.
    finish(unsafe { parse_graphics(desc) }, iid, out)
}

/// Device `CreateComputePipelineState(desc, iid, out)` (0x58).
pub(crate) extern "system" fn create_compute(
    _: This,
    desc: *const D3D12_COMPUTE_PIPELINE_STATE_DESC,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    put(out, std::ptr::null());
    // SAFETY: as in `create_graphics`.
    finish(unsafe { parse_compute(desc) }, iid, out)
}

/// Device `CreateComputePipelineStateX(desc, a2, a3, iid, out)` (0x1f0): the
/// title's only compute path. The desc is the standard compute
/// description; the two middle arguments are unknown (the title passes 0)
/// and ignored.
pub(crate) extern "system" fn create_compute_x(
    _: This,
    desc: *const D3D12_COMPUTE_PIPELINE_STATE_DESC,
    a2: usize,
    a3: usize,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    if a2 != 0 || a3 != 0 {
        once!(warn, "lgx: CreateComputePipelineStateX: arguments {a2:#x}, {a3:#x} are not zero; ignored");
    }
    put(out, std::ptr::null());
    // SAFETY: as in `create_graphics`.
    finish(unsafe { parse_compute(desc) }, iid, out)
}

/// Device slot 0x1b8, graphics pipeline from the title's cache `(blob, n,
/// patches, iid, out)`: fails, so the title builds the stream and calls 0x2b0.
pub(crate) extern "system" fn cache_graphics(
    _: This,
    _blob: *const std::ffi::c_void,
    _n: usize,
    _patches: *const std::ffi::c_void,
    _iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    once!(info, "lgx: pipeline cache slot 0x1b8 declined; the title falls back to 0x2b0");
    put(out, std::ptr::null());
    E_FAIL
}

/// Device slot 0x218, compute pipeline from the title's cache `(desc, iid,
/// out)`: fails, so the title falls back to 0x1f0.
pub(crate) extern "system" fn cache_compute(
    _: This,
    _desc: *const std::ffi::c_void,
    _iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    once!(info, "lgx: pipeline cache slot 0x218 declined; the title falls back to 0x1f0");
    put(out, std::ptr::null());
    E_FAIL
}

/// The stream description: `{size, address}`.
#[repr(C)]
pub struct StreamDesc {
    pub size: usize,
    pub stream: *const std::ffi::c_void,
}

/// Device `CreatePipelineState(stream desc, iid, out)` (0x2b0).
pub(crate) extern "system" fn create_stream(
    _: This,
    desc: *const StreamDesc,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    put(out, std::ptr::null());
    // SAFETY: a non-null description is the title's, valid for this call.
    let parsed = match unsafe { desc.as_ref() } {
        // SAFETY: the stream is `size` bytes the title wrote for this call.
        Some(d) => unsafe { parse_stream(d.stream, d.size) },
        None => Err(TemplateError::NoDesc),
    };
    finish(parsed, iid, out)
}

extern "system" fn query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    answer(KIND, iid, object::is(iid, &IIDS).then_some(this), out)
}

extern "system" fn release(this: This) -> u32 {
    release_boxed::<Pso>(this)
}

static TABLE: Table<SLOTS> = {
    let mut f = d3d12_object(missing_table::<KIND, SLOTS>());
    f[0] = query as *const ();
    f[2] = release as *const ();
    f[7] = parent_device as *const (); // 0x38
    Table(f)
};

/// The pipeline table, for the own-object test.
pub fn table() -> &'static Table<SLOTS> {
    &TABLE
}
