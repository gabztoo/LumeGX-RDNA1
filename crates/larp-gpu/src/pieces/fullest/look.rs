//! `LARP_MESH_FULLEST=check`: behind a batch's compute passes, a pass of ours for each execution looks
//! at every group's record for triangles that would be seen (counted by the program, and not culled)
//! but lie past the vertices the draw launches. There may be none. Slow: for tests alone.
//!
//! What runs after its batch for want of room (`crate::meshrecords::again_now`) is not looked at.

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::s;

use crate::host::HostList;
use crate::indirect::{BATCH_DISPATCH_WORDS_AT, CORNERS, Clamped};

/// The execution's words in the clamp's table: corners launched, bytes a group, corners in full. A record
/// has the triangles' count in its second word, and each one's corners from the fifth on, 0 for a culled one
/// (`larp_shader::emit::mesh_records`).
const SOURCE: &str = "
ByteAddressBuffer item : register(t0); // reach: 32
RWByteAddressBuffer records : register(u0); // reach: by its records
RWByteAddressBuffer place : register(u1); // reach: 4
RWByteAddressBuffer budget : register(u2); // reach: 80
[numthreads(64, 1, 1)]
void main(uint3 group : SV_GroupID, uint t : SV_GroupIndex) {
    uint3 of = item.Load3(CORNERS * 4);
    uint at = place.Load(0) + group.x * of.y;
    uint count = min(records.Load(at + 4), of.z / 3);
    uint lost = 0;
    for (uint p = of.x / 3 + t; p < count; p += 64) {
        if (records.Load(at + 16 + 4 * p) != 0) lost++;
    }
    if (lost != 0) budget.InterlockedAdd(18 * 4, lost);
    if (t == 0) budget.InterlockedAdd(19 * 4, 1);
}
";

struct Look {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Look {}
// SAFETY: as above.
unsafe impl Sync for Look {}

fn make() -> windows::core::Result<Look> {
    let device = &crate::host::host().ok_or_else(windows::core::Error::empty)?.device;
    let source = SOURCE.replace("CORNERS", &CORNERS.to_string());
    let mut code = None;
    // SAFETY: the source lives through the call; the out pointer is ours.
    unsafe { D3DCompile(source.as_ptr().cast(), source.len(), s!("look"), None, None, s!("main"), s!("cs_5_1"), 0, 0, &mut code, None) }?;
    let code = code.ok_or_else(windows::core::Error::empty)?;
    #[cfg(any(test, feature = "diagnostics"))]
    // SAFETY: the blob's own bytes.
    crate::rootbounds::compiled(&source, "main", "cs_5_1", unsafe {
        std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize())
    });
    let root = crate::host::root_signature_from_params(
        device,
        &[
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 1),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 2),
        ],
    )?;
    // SAFETY: the description points at the blob and the root signature, which outlive the call.
    let pso = unsafe {
        device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.GetBufferPointer(), BytecodeLength: code.GetBufferSize() },
            ..Default::default()
        })
    }?;
    Ok(Look { root, pso })
}

/// Looks at the records of a batch whose passes were just recorded: `args` and `tables` as the clamp gave
/// them, the first's place the `places_from`th. Between the passes and the draws, which set all they need.
pub(crate) fn records(list: &HostList, buffer: &crate::meshrecords::Records, args: &[Option<Clamped>], tables: &[u64], places_from: usize) {
    static LOOK: std::sync::OnceLock<Option<Look>> = std::sync::OnceLock::new();
    let look = LOOK.get_or_init(|| {
        make().inspect_err(|e| tracing::error!(%e, "mesh records: no look at the records (LARP_MESH_FULLEST=check)")).ok()
    });
    let (Some(look), Some(signature), Some(budget)) = (look, crate::meshrecords::plain_signature(false), list.budget()) else {
        return;
    };
    crate::meshrecords::before_look(list, buffer);
    let l = &list.list();
    // SAFETY: an open list; our own pipeline and root signature, which live as long as the process; the
    // table and the arguments are the list's scratch, the other buffers live as long as it does.
    unsafe {
        l.SetComputeRootSignature(&look.root);
        l.SetPipelineState(&look.pso);
        l.SetComputeRootUnorderedAccessView(1, buffer.gpu);
        l.SetComputeRootUnorderedAccessView(3, budget);
        for (k, (a, &table)) in args.iter().zip(tables).enumerate() {
            let (Some((res, at, _)), Some(place)) = (a, crate::indirect::mesh_place(Some(places_from + k))) else { continue };
            l.SetComputeRootShaderResourceView(0, table);
            l.SetComputeRootUnorderedAccessView(2, place);
            l.ExecuteIndirect(&signature, 1, &**res, *at + BATCH_DISPATCH_WORDS_AT, None, 0);
        }
    }
}
