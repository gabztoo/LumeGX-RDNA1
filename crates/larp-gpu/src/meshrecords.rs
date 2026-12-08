//! Mesh dispatches on a host without mesh shaders (D3D12 mesh shader tier 0: AMD RDNA 1, such as
//! the RX 5700 XT, and NVIDIA before Turing). The title's mesh program runs as a compute program
//! whose groups each write a record of what they output (`larp_shader::emit::mesh_records`) into
//! one buffer of ours, then a draw of ours reads the records back: one instance a group, three
//! vertices a primitive (`crate::pipeline::host::MeshRecords`, `crate::draw`). The buffer stays
//! an unordered access view for both: a UAV barrier orders the compute pass before the draw.
//! Each part of a dispatch writes at a place of its own in the buffer, taken in turn as a ring
//! through a host list ([`ring_on`], `crate::draw::State::records_place`): the next part's
//! compute pass needs no barrier behind the draw before it, only at the list's first part and
//! when the ring goes round. Before, every part wrote at the start, and a barrier before each
//! compute pass made the card finish the draw before (two drains a mesh dispatch, which were
//! most of the card's time on an RX 5700 XT). A dispatch whose records do not fit runs in parts.

use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

/// The records' buffer.
pub(crate) struct Records {
    pub(crate) buffer: ID3D12Resource,
    pub(crate) gpu: u64,
    pub(crate) bytes: u64,
}

// SAFETY: D3D12 resources are free-threaded.
unsafe impl Send for Records {}
// SAFETY: as above; nothing here changes after it is made.
unsafe impl Sync for Records {}

/// Bytes of the buffer: `LARP_MESH_RECORDS_MB` (16 to 1024), else 64 MiB. A part of a dispatch
/// takes as many groups as fit.
fn bytes() -> u64 {
    let mb = std::env::var("LARP_MESH_RECORDS_MB")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map_or(64, |mb| mb.clamp(16, 1024));
    mb << 20
}

/// The records' buffer, made on first use; none if the host gives no memory for it (said once).
pub(crate) fn records() -> Option<&'static Records> {
    static MADE: OnceLock<Option<Records>> = OnceLock::new();
    MADE.get_or_init(|| {
        let host = crate::host::host()?;
        let size = bytes();
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: size,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a buffer (buffers start common: each list promotes it to
        // unordered access at its first use).
        let r = unsafe {
            host.device.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut made,
            )
        };
        let buffer = match (r, made) {
            (Ok(()), Some(b)) => b,
            (r, _) => {
                tracing::warn!(error = ?r.err(), size, "mesh records: no buffer, mesh dispatches are dropped");
                return None;
            }
        };
        crate::hostmem::committed(crate::hostmem::Pool::Bind, &heap, &buffer);
        crate::host::note_buffer("mesh records", &buffer, size);
        crate::host::name(&buffer, || "mesh records".to_owned());
        // SAFETY: a plain query of a live buffer.
        let gpu = unsafe { buffer.GetGPUVirtualAddress() };
        tracing::info!(mib = size >> 20, "mesh records: buffer made");
        Some(Records { buffer, gpu, bytes: size })
    })
    .as_ref()
}

/// Whether parts of mesh dispatches take places of their own in the records' buffer
/// (`LARP_MESH_RECORDS_RING`, on unless `0` or `off`), so that the draw before a part's compute
/// pass is not waited for. Off: every part at the start, with a barrier before it.
pub(crate) fn ring_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_MESH_RECORDS_RING")
            .map(|v| {
                let v = v.trim();
                v != "0" && !v.eq_ignore_ascii_case("off")
            })
            .unwrap_or(true);
        tracing::info!(on, "mesh records: each part at a place of its own in the buffer, no wait for the draw before (LARP_MESH_RECORDS_RING)");
        on
    })
}

/// Parts placed in the ring and those of them that waited (a list's first, or the ring going
/// round), for the line every few thousand parts.
static PLACED: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// A part took its place in the ring ([`ring_on`]); `waited`: with a barrier before it.
pub(crate) fn placed(waited: bool) {
    use std::sync::atomic::Ordering::Relaxed;
    let n = PLACED[0].fetch_add(1, Relaxed) + 1;
    let w = PLACED[1].fetch_add(u64::from(waited), Relaxed) + u64::from(waited);
    if n == 1_000 || n % 200_000 == 0 {
        tracing::info!(parts = n, waited = w, "mesh records: parts placed in the ring, those after a barrier");
    }
}

/// A UAV barrier on the records' buffer.
pub(crate) fn barrier(list: &ID3D12GraphicsCommandList, r: &Records) {
    let b = D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                // SAFETY: a borrowed pointer the barrier never releases.
                pResource: unsafe { std::mem::transmute_copy(&r.buffer) },
            }),
        },
    };
    // SAFETY: an open list; the buffer lives as long as the process.
    unsafe { list.ResourceBarrier(&[b]) };
}
