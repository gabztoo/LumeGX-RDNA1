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

use crate::madeonce::{MadeOnce, Not};
use crate::shortmem::Of;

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

pub(crate) const DIRECT_ROWS: u32 = 65_536;

/// Dispatch arguments `[k, 1, 1]` for every k, so a direct dispatch can be run as an indirect one.
pub(crate) struct DirectArgs(pub(crate) ID3D12Resource);
// SAFETY: a buffer nothing writes after it is made; D3D12 resources are free-threaded.
unsafe impl Send for DirectArgs {}
// SAFETY: as above.
unsafe impl Sync for DirectArgs {}

/// The [`DirectArgs`] table. `LARP_MESH_DIRECT_BATCH=0` turns direct dispatch batching off.
pub(crate) fn direct_args() -> Option<&'static DirectArgs> {
    static MADE: MadeOnce<DirectArgs> = MadeOnce::new();
    let size = u64::from(DIRECT_ROWS) * 12;
    MADE.get_or_try("mesh records' direct dispatch arguments", Of::Pc, size, || {
        if std::env::var("LARP_MESH_DIRECT_BATCH").is_ok_and(|v| v.trim() == "0") {
            return Err(Not::Off);
        }
        let host = crate::host::host().ok_or(Not::Off)?;
        let (buffer, data) = host
            .upload_buffer(crate::hostmem::Pool::Upload, size)
            .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_OUTOFMEMORY))?;
        crate::host::name(&buffer, || "mesh records: direct dispatch arguments".to_owned());
        // SAFETY: `data` maps the whole new buffer, DIRECT_ROWS rows of three u32.
        let rows = unsafe { std::slice::from_raw_parts_mut(data.cast::<u32>(), DIRECT_ROWS as usize * 3) };
        for (k, row) in rows.chunks_exact_mut(3).enumerate() {
            row.copy_from_slice(&[k as u32, 1, 1]);
        }
        Ok(DirectArgs(buffer))
    })
}

/// Bytes of the whole buffer (both halves with [`halves_on`]).
fn bytes() -> u64 {
    if halves_on() { 2 * half_bytes() } else { half_bytes() }
}

/// Twice the records buffer, which batches share in pairs, so the second of a pair doesn't have to
/// wait for the previous batch's draws. `LARP_MESH_HALVES=0` turns it off.
pub(crate) fn halves_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !std::env::var("LARP_MESH_HALVES").is_ok_and(|v| v.trim() == "0"))
}

/// Bytes of one half (or the whole buffer) without `LARP_MESH_RECORDS_MB`: 128 MiB (64 before:
/// on an RX 5700 XT a quarter of the street's parts were records' extra parts, run whether their
/// groups were there or not, which 128 MiB left out, play32: its compute passes 11.5 to 5.2 ms a
/// frame, the whole card's 70 to 59). A part of a dispatch
/// takes as many groups as fit.
const HALF: u64 = 128 << 20;
/// The same on cards of 6 GB and less, which are at their budget: 128 MB back. The extra parts above
/// do not come back with it: a dispatch in parts has both halves ([`Records::bytes`]), as much as the
/// 128 MiB that left them out. Batches are of 32 records here, not 128 ([`batch_for`]): on an
/// RX 5700 XT one asked for 33 MB at the most on the boat, where a full one asks for up to 111, and
/// 44 in the city, and none was left out; in halves of 32 MiB 35 were. What it costs is a barrier more
/// often, up to about a millisecond a frame in the city (not separated from the drift of the runs).
const HALF_6GB: u64 = 64 << 20;
/// The same on an 8 GB card, which has more room than that: 64 MB back, for batches of 64. Of 128
/// they asked for 37 MB in the middle of 279 runs, 97 in one of a hundred, 111 at the most.
const HALF_8GB: u64 = 96 << 20;

/// Bytes of one half (or the whole buffer): `LARP_MESH_RECORDS_MB` (16 to 1024), else by the
/// card's size ([`half_for`]).
fn half_bytes() -> u64 {
    static BYTES: OnceLock<u64> = OnceLock::new();
    *BYTES.get_or_init(|| {
        let set = std::env::var("LARP_MESH_RECORDS_MB").ok().and_then(|v| v.trim().parse::<u64>().ok());
        half_for(set, crate::cardmem::card_size())
    })
}

/// [`half_bytes`] for `set` MB asked for and the card's `size`.
fn half_for(set: Option<u64>, size: crate::cardmem::CardSize) -> u64 {
    use crate::cardmem::CardSize;
    match (set, size) {
        (Some(mb), _) => mb.clamp(16, 1024) << 20,
        (None, CardSize::Gb4 | CardSize::Gb6) => HALF_6GB,
        (None, CardSize::Gb8) => HALF_8GB,
        (None, CardSize::Larger) => HALF,
    }
}

/// The records' buffer, made on first use; none if the host gives no memory for it (said once).
pub(crate) fn records() -> Option<&'static Records> {
    static MADE: MadeOnce<Records> = MadeOnce::new();
    let size = bytes();
    MADE.get_or_try("mesh records' buffer", Of::Card, size, || {
        let host = crate::host::host().ok_or(Not::Off)?;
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
        r?;
        let buffer = made.ok_or(Not::Off)?;
        crate::hostmem::committed(crate::hostmem::Pool::Bind, &heap, &buffer);
        crate::host::note_buffer("mesh records", &buffer, size);
        crate::host::name(&buffer, || "mesh records".to_owned());
        // SAFETY: a plain query of a live buffer.
        let gpu = unsafe { buffer.GetGPUVirtualAddress() };
        tracing::info!(mib = size >> 20, "mesh records: buffer made");
        part_room();
        Ok(Records { buffer, gpu, bytes: size })
    })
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

/// Whether a mesh pipeline whose compute pass writes an index list draws its records indexed
/// (`LARP_MESH_RECORDS_INDEXED=1`; off by default: play29 on an RX 5700 XT drew the street's
/// records slower so, 27 ms a frame against 22, the transitions of the list a part adding to
/// what costs there, some 3,750 parts a frame of 12 us each whatever they draw): the card
/// shades each vertex of a
/// group once and reuses it for every primitive that names it
/// (`larp_shader::emit::mesh_records_vs_indexed`), where the plain draw shades three corners of
/// every primitive the program may declare (on an RX 5700 XT the records' draws were the
/// largest part of the card's time, and fewer pixels left them as they were). Off: the plain
/// draw, and the compute pass writes no list (`larp_shader` reads the same switch).
pub(crate) fn indexed_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_MESH_RECORDS_INDEXED").is_ok_and(|v| {
            let v = v.trim();
            v == "1" || v.eq_ignore_ascii_case("on")
        });
        tracing::info!(on, "mesh records: drawn indexed, each vertex shaded once (LARP_MESH_RECORDS_INDEXED)");
        on
    })
}

/// Bytes of the index list's buffer: `LARP_MESH_INDICES_MB` (4 to 256), else 16 MiB. A part of
/// a dispatch takes as many groups as both buffers hold.
fn index_bytes() -> u64 {
    let mb = std::env::var("LARP_MESH_INDICES_MB")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map_or(16, |mb| mb.clamp(4, 256));
    mb << 20
}

/// The index list's buffer ([`indexed_on`]), made on first use; none if the host gives no
/// memory for it (said once). Between mesh dispatches it is in the common state: a part's
/// compute pass writes it as an unordered access view, its draw reads it as the index buffer,
/// and the dispatch leaves it common again ([`transition`]).
pub(crate) fn indices() -> Option<&'static Records> {
    static MADE: MadeOnce<Records> = MadeOnce::new();
    let size = index_bytes();
    MADE.get_or_try("mesh records' index list buffer", Of::Card, size, || {
        let host = crate::host::host().ok_or(Not::Off)?;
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
        // SAFETY: plain creation of a buffer, in the common state.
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
        r?;
        let buffer = made.ok_or(Not::Off)?;
        crate::hostmem::committed(crate::hostmem::Pool::Bind, &heap, &buffer);
        crate::host::note_buffer("mesh record indices", &buffer, size);
        crate::host::name(&buffer, || "mesh record indices".to_owned());
        // SAFETY: a plain query of a live buffer.
        let gpu = unsafe { buffer.GetGPUVirtualAddress() };
        tracing::info!(mib = size >> 20, "mesh records: index list buffer made");
        Ok(Records { buffer, gpu, bytes: size })
    })
}

/// A transition of `r`'s buffer, whole, from `before` to `after` (`None` if they are the same).
pub(crate) fn transition(
    r: &Records,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) -> Option<D3D12_RESOURCE_BARRIER> {
    (before != after).then(|| D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                // SAFETY: a borrowed pointer the barrier never releases.
                pResource: unsafe { std::mem::transmute_copy(&r.buffer) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    })
}

/// A UAV barrier on `r`'s buffer.
pub(crate) fn uav(r: &Records) -> D3D12_RESOURCE_BARRIER {
    uav_of(&r.buffer)
}

fn uav_of(buffer: &ID3D12Resource) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                // SAFETY: a borrowed pointer the barrier never releases.
                pResource: unsafe { std::mem::transmute_copy(buffer) },
            }),
        },
    }
}

/// The barriers in `barriers` that are there, in one call.
pub(crate) fn barriers(list: &ID3D12GraphicsCommandList, barriers: &[Option<D3D12_RESOURCE_BARRIER>]) {
    let some: Vec<D3D12_RESOURCE_BARRIER> = barriers.iter().flatten().cloned().collect();
    if !some.is_empty() {
        // SAFETY: an open list; the buffers live as long as the process.
        unsafe { crate::drawcalls::timed(crate::drawcalls::Call::Barrier, || list.ResourceBarrier(&some)) };
    }
}

/// Parts of mesh dispatches run as records: of direct dispatches, of indirect executions (every
/// part of every record up to the execution's most, run whether its groups are there or not),
/// indirect executions, and the largest most of one.
static PARTS: [std::sync::atomic::AtomicU64; 4] = [const { std::sync::atomic::AtomicU64::new(0) }; 4];

/// A part of a mesh dispatch run as records was recorded (`indirect`: of an indirect execution).
pub(crate) fn part(indirect: bool) {
    use std::sync::atomic::Ordering::Relaxed;
    let n = PARTS[usize::from(indirect)].fetch_add(1, Relaxed) + 1;
    let all = n + PARTS[usize::from(!indirect)].load(Relaxed);
    if all % 250_000 == 0 {
        tracing::info!(
            direct = PARTS[0].load(Relaxed),
            indirect = PARTS[1].load(Relaxed),
            indirect_executions = PARTS[2].load(Relaxed),
            largest_most = PARTS[3].load(Relaxed),
            "mesh records: parts so far, of direct dispatches and of indirect executions (each record's parts up to their most)"
        );
    }
}

/// `LARP_MESH_PART_ROOM` (on; `0`: not): the place of a part of an indirect record outside a batch holds all the
/// groups the clamp may give the part ([`part_most`]).
///
/// Without it the clamp gives a part up to what the whole buffer holds, and the place is made for
/// 4,096 of them ([`crate::indirect::most_record_groups`]): a record of more (players' logs have up to
/// 8,905) can write over the places after its own, which no barrier waits for, and, where its place is
/// not the buffer's start, past the buffer's end, which a root view does not stop.
pub(crate) fn part_room() -> bool {
    static ROOM: OnceLock<bool> = OnceLock::new();
    *ROOM.get_or_init(|| {
        let on = crate::perf_flags::speed_on("LARP_MESH_PART_ROOM");
        if !on {
            tracing::info!("mesh records: a part outside a batch may run more groups than it has room for (LARP_MESH_PART_ROOM=0)");
        }
        on
    })
}

/// The most groups a part of an indirect record of `record_bytes` a group runs, of the `per_part` the
/// buffer's `bytes` hold: with [`part_room`] what its place is made for too.
pub(crate) fn part_most(per_part: u32, record_bytes: u32, bytes: u64) -> u32 {
    if !part_room() {
        return per_part;
    }
    let most = crate::indirect::most_record_groups();
    let given = room_for(per_part, record_bytes, bytes, most, LARGEST.load(std::sync::atomic::Ordering::Relaxed));
    if given > most {
        use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
        static WIDER: AtomicU64 = AtomicU64::new(0);
        let n = WIDER.fetch_add(1, Relaxed) + 1;
        if n == 1 || n.is_multiple_of(100_000) {
            tracing::info!(executions = n, groups = given, record_bytes, "mesh records: executions whose parts were given more room (LARP_MESH_PART_ROOM)");
        }
    }
    given
}

/// [`part_most`], the largest record so far having asked for `largest` groups. How many a record
/// asks for only the card knows.
///
/// - Where two places of `most` groups do not fit beside each other every such part waits as it is:
///   it takes the whole buffer. This is why a program is left out of the batches ([`holds`]).
/// - Else, so that no more parts wait, `most` groups, until a record has asked for more: then as many,
///   and a quarter. The first such record is cut to `most` until the card's figure is read, some
///   frames later, as a batch cuts it always.
fn room_for(per_part: u32, record_bytes: u32, bytes: u64, most: u32, largest: u32) -> u32 {
    if 2 * u64::from(most) * u64::from(record_bytes) > bytes {
        return per_part;
    }
    let asked = if largest > most { largest.saturating_add(largest / 4) } else { most };
    per_part.min(asked)
}

/// The most groups a record has in a batch, of the `per_part` the whole buffer holds. Without
/// [`part_room`] at most [`crate::indirect::most_record_groups`]: a record of more (players' logs have up
/// to 8,905) lost the rest, untold.
pub(crate) fn batch_groups(per_part: u32) -> u32 {
    if part_room() { per_part } else { per_part.min(crate::indirect::most_record_groups()) }
}

/// The largest record so far, for the parts of one outside a batch (0 without [`part_room`]).
pub(crate) fn largest_asked() -> u32 {
    if part_room() { LARGEST.load(std::sync::atomic::Ordering::Relaxed) } else { 0 }
}

/// An indirect execution of mesh dispatches run as records, of at most `most` records.
pub(crate) fn indirect_execution(most: u32) {
    use std::sync::atomic::Ordering::Relaxed;
    PARTS[2].fetch_add(1, Relaxed);
    PARTS[3].fetch_max(u64::from(most), Relaxed);
}

/// Whether the records' barriers name the stages they order (`LARP_MESH_RECORDS_SYNC`, `precise`
/// unless `legacy`): an enhanced buffer barrier from the part's compute pass to its draw's vertex
/// shading, and before a compute pass that writes a place used before, from the vertex shading
/// and compute of earlier parts to it. The legacy UAV barrier says no stage, and the driver waits
/// for all the work before it, the draws of earlier parts too; a frame of the street on an RX
/// 5700 XT runs some 3,500 parts (play30), each about 12 us whatever it draws.
pub(crate) fn precise_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = !std::env::var("LARP_MESH_RECORDS_SYNC").is_ok_and(|v| v.trim().eq_ignore_ascii_case("legacy"));
        tracing::info!(on, "mesh records: barriers that name the stages they order (LARP_MESH_RECORDS_SYNC)");
        on
    })
}

/// An enhanced barrier on `r`'s whole buffer, unordered access to unordered access, from the
/// stages `before` to the stages `after`.
fn buffer_barrier(list: &crate::host::HostList, r: &Records, before: D3D12_BARRIER_SYNC, after: D3D12_BARRIER_SYNC) {
    let b = D3D12_BUFFER_BARRIER {
        SyncBefore: before,
        SyncAfter: after,
        AccessBefore: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
        AccessAfter: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
        // SAFETY: a borrowed pointer the barrier never releases.
        pResource: unsafe { std::mem::transmute_copy(&r.buffer) },
        Offset: 0,
        Size: u64::MAX,
    };
    let group = D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_BUFFER,
        NumBarriers: 1,
        Anonymous: D3D12_BARRIER_GROUP_0 { pBufferBarriers: &b },
    };
    // SAFETY: an open list; the buffer lives as long as the process.
    unsafe { list.list7().Barrier(&[group]) };
}

/// Before a part's compute pass: with `wait` (the list's first part, or the ring went round) the
/// earlier parts' uses of the records' buffer `r` are finished, and `other` (a transition of
/// the index list) is recorded.
pub(crate) fn before_compute(list: &crate::host::HostList, r: &Records, wait: bool, other: Option<D3D12_RESOURCE_BARRIER>) {
    if precise_on() {
        if wait {
            buffer_barrier(list, r, D3D12_BARRIER_SYNC_VERTEX_SHADING | D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_BARRIER_SYNC_COMPUTE_SHADING);
        }
        barriers(&list.list(), &[other]);
    } else {
        barriers(&list.list(), &[wait.then(|| uav(r)), other]);
    }
}

/// Before a batch's clamps, with nothing between the two: the uses the batches before it make of the
/// records' buffer `r` and of the place words are finished.
pub(crate) fn before_batch(list: &crate::host::HostList, r: &Records) {
    let Some((places, _)) = crate::indirect::place_words() else {
        return before_compute(list, r, true, None);
    };
    if !precise_on() {
        return barriers(list.list(), &[Some(uav(r)), Some(uav_of(places))]);
    }
    let both = [&r.buffer, places].map(|buffer| D3D12_BUFFER_BARRIER {
        SyncBefore: D3D12_BARRIER_SYNC_VERTEX_SHADING | D3D12_BARRIER_SYNC_COMPUTE_SHADING,
        SyncAfter: D3D12_BARRIER_SYNC_COMPUTE_SHADING,
        AccessBefore: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
        AccessAfter: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
        // SAFETY: a borrowed pointer the barrier never releases.
        pResource: unsafe { std::mem::transmute_copy(buffer) },
        Offset: 0,
        Size: u64::MAX,
    });
    let group = D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_BUFFER,
        NumBarriers: both.len() as u32,
        Anonymous: D3D12_BARRIER_GROUP_0 { pBufferBarriers: both.as_ptr() },
    };
    // SAFETY: an open list; the buffers live as long as the process.
    unsafe { list.list7().Barrier(&[group]) };
}

/// What holds where `LARP_MESH_CLAMP_EARLY` is not set, by the card's maker: on for AMD's, where it
/// ran for hours. Not for others': no such card ran it here, and one lost the device in these
/// batches before there was the switch, for a reason not known.
fn early_by_itself(vendor: Option<u32>) -> u8 {
    u8::from(vendor == Some(0x1002))
}

/// What `LARP_MESH_CLAMP_EARLY` (`value`) asks for on a card of `vendor`: 0 off, 1 on, 2 in turns.
fn early_from(value: Option<&str>, vendor: Option<u32>) -> u8 {
    let Some(value) = value else { return early_by_itself(vendor) };
    match value.trim() {
        "1" => 1,
        "turns" => 2,
        _ => 0,
    }
}

/// `LARP_MESH_CLAMP_EARLY`, where it can be had.
fn early_asked() -> u8 {
    static ASKED: OnceLock<u8> = OnceLock::new();
    *ASKED.get_or_init(|| {
        let asked = early_from(std::env::var("LARP_MESH_CLAMP_EARLY").ok().as_deref(), crate::caps::card_vendor());
        if asked == 0 {
            return 0;
        }
        let fits = precise_on() && halves_on() && batch_size() <= crate::indirect::MOST_OWN;
        tracing::info!(
            on = fits,
            in_turns = asked == 2,
            "mesh records: a batch's clamp runs before the batch waits for the draws before it, one wait after it \
             (LARP_MESH_CLAMP_EARLY; needs LARP_MESH_RECORDS_SYNC, LARP_MESH_HALVES and batches of 128 at most)"
        );
        if fits { asked } else { 0 }
    })
}

/// Whether that is on, or why not (`crate::speedset`).
pub(crate) fn early_state() -> Result<(), String> {
    const NAME: &str = "LARP_MESH_CLAMP_EARLY";
    if !crate::pipeline::mesh_records_on() {
        return Err("not needed with mesh shaders".to_owned());
    }
    if early_asked() != 0 {
        return Ok(());
    }
    let (set, vendor) = (std::env::var(NAME).ok(), crate::caps::card_vendor());
    Err(if early_from(set.as_deref(), vendor) != 0 {
        "not with the other switches set".to_owned()
    } else if set.is_none() && vendor != Some(0x1002) {
        "not an AMD card".to_owned()
    } else {
        crate::speedset::unset_or_set(NAME)
    })
}

/// Whether place words of the pairs' own are made ([`early_now`]).
pub(crate) fn early_made() -> bool {
    cfg!(test) || early_asked() != 0
}

/// Tests: the way every batch goes from now on.
#[cfg(test)]
pub(crate) static TEST_EARLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
fn test_early() -> bool {
    TEST_EARLY.load(std::sync::atomic::Ordering::Relaxed)
}
#[cfg(not(test))]
fn test_early() -> bool {
    false
}

/// How long each way lasts with `LARP_MESH_CLAMP_EARLY=turns`.
const TURN_SECONDS: u64 = 10;

/// Whether a pair of batches that begins now is clamped before it waits. As it was, a batch that
/// writes the records' buffer from its start waited for the draws before it to be done with their
/// corners, ran its clamp on a card that had nothing else to do, and waited for that. The clamp
/// touches nothing those draws read once its places are written to words of the pair's own
/// (`crate::indirect::Pair::own_places`): it runs beside them, and one wait after it is for both.
pub(crate) fn early_now() -> bool {
    // (Tests run both ways, whatever is on by default.)
    if cfg!(test) {
        return test_early();
    }
    match early_asked() {
        0 => false,
        1 => true,
        _ => {
            static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
            let turn = seconds() / TURN_SECONDS;
            if LAST.swap(turn, std::sync::atomic::Ordering::Relaxed) != turn {
                tracing::info!("mesh records: clamps before the wait from now on: {}", if on_in(turn) { "on" } else { "off" });
            }
            on_in(turn)
        }
    }
}

/// Seconds since the first batch that asked.
fn seconds() -> u64 {
    static BEGAN: OnceLock<std::time::Instant> = OnceLock::new();
    BEGAN.get_or_init(std::time::Instant::now).elapsed().as_secs()
}

fn on_in(turn: u64) -> bool {
    turn % 2 == 1
}

const fn global(sync: [D3D12_BARRIER_SYNC; 2], access: [D3D12_BARRIER_ACCESS; 2]) -> D3D12_GLOBAL_BARRIER {
    D3D12_GLOBAL_BARRIER { SyncBefore: sync[0], SyncAfter: sync[1], AccessBefore: access[0], AccessAfter: access[1] }
}

/// What compute passes wrote, before the executions fetch it as their arguments.
const TO_ARGUMENTS: D3D12_GLOBAL_BARRIER = global(
    [D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_BARRIER_SYNC_EXECUTE_INDIRECT],
    [D3D12_BARRIER_ACCESS_UNORDERED_ACCESS, D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT],
);
/// The place words a clamp wrote, before a batch's passes and draws read them.
const TO_PLACES: D3D12_GLOBAL_BARRIER = global(
    [D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_BARRIER_SYNC(D3D12_BARRIER_SYNC_COMPUTE_SHADING.0 | D3D12_BARRIER_SYNC_VERTEX_SHADING.0)],
    [D3D12_BARRIER_ACCESS_UNORDERED_ACCESS, D3D12_BARRIER_ACCESS_UNORDERED_ACCESS],
);

/// One call with `globals` and, with `records`, the records' buffer from the stages before to those after.
fn in_one_call(list: &crate::host::HostList, globals: &[D3D12_GLOBAL_BARRIER], records: Option<(&Records, D3D12_BARRIER_SYNC, D3D12_BARRIER_SYNC)>) {
    list.noted_barrier();
    let own = records.map(|(r, before, after)| D3D12_BUFFER_BARRIER {
        SyncBefore: before,
        SyncAfter: after,
        AccessBefore: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
        AccessAfter: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
        // SAFETY: a borrowed pointer the barrier never releases.
        pResource: unsafe { std::mem::transmute_copy(&r.buffer) },
        Offset: 0,
        Size: u64::MAX,
    });
    let mut groups = vec![D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_GLOBAL,
        NumBarriers: globals.len() as u32,
        Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: globals.as_ptr() },
    }];
    if let Some(own) = &own {
        groups.push(D3D12_BARRIER_GROUP {
            Type: D3D12_BARRIER_TYPE_BUFFER,
            NumBarriers: 1,
            Anonymous: D3D12_BARRIER_GROUP_0 { pBufferBarriers: own },
        });
    }
    // SAFETY: an open list; the barriers live through the call, the buffer as long as the process.
    unsafe { list.list7().Barrier(&groups) };
}

/// After the clamps of a batch that did not wait before them ([`early_now`]): what they wrote before
/// the batch reads it and, with `wait`, the earlier uses of the records' buffer finished before its
/// passes write there.
pub(crate) fn clamped_early(list: &crate::host::HostList, r: &Records, wait: bool) {
    let before = D3D12_BARRIER_SYNC_VERTEX_SHADING | D3D12_BARRIER_SYNC_COMPUTE_SHADING;
    in_one_call(list, &[TO_ARGUMENTS, TO_PLACES], wait.then_some((r, before, D3D12_BARRIER_SYNC_COMPUTE_SHADING)));
}

/// Between a batch's passes and a look at what they wrote (`crate::pieces::fullest::look`).
pub(crate) fn before_look(list: &crate::host::HostList, r: &Records) {
    barriers(&list.list(), &[Some(uav(r))]);
}

/// After a part's compute pass: its records written before its draw reads them, and `other` (a
/// transition of the index list) is recorded.
pub(crate) fn after_compute(list: &crate::host::HostList, r: &Records, other: Option<D3D12_RESOURCE_BARRIER>) {
    if precise_on() {
        buffer_barrier(list, r, D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_BARRIER_SYNC_VERTEX_SHADING);
        barriers(&list.list(), &[other]);
    } else {
        barriers(&list.list(), &[Some(uav(r)), other]);
    }
}

/// The most indirect mesh executions run as records gathered into one batch
/// (`LARP_MESH_RECORDS_BATCH`, 0 to 1024, else 128; 0: none, each runs at
/// once): their clamps, then their compute passes, then their draws, with
/// four barriers a batch instead of two or three an execution
/// (`crate::draw::State::flush_mesh`). Each record's groups take a place in
/// the records' buffer the clamp gives (`crate::indirect`
/// `mesh_records_batch_args`); a record the buffer has no room left for in
/// its batch runs after it ([`again_now`]) or empty, which the frame report
/// says. [`batch_now`] keeps the batches below that.
///
/// 128 by default: with 32, two thirds of the batches in the city ended only because they were
/// full. At 128 the largest batch took about 62 MB of a 128 MB half; 256 overflowed now and then.
/// In a smaller half fewer ([`batch_for`]).
pub(crate) fn batch_size() -> usize {
    static SIZE: OnceLock<usize> = OnceLock::new();
    *SIZE.get_or_init(|| {
        let n = std::env::var("LARP_MESH_RECORDS_BATCH")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok());
        let n = batch_for(n, half_bytes(), rule_of(BY_ROOM.on(), false));
        tracing::info!(n, "mesh records: indirect executions gathered into batches of at most this many (LARP_MESH_RECORDS_BATCH)");
        n
    })
}

/// [`batch_size`] for `set` asked for and halves of `half` bytes: 128, and in halves smaller than
/// [`HALF`] about half of what their size would give, so that each record has twice the room it has in a
/// full half. The batches would shrink by themselves ([`Sizer`]), but only after one has asked for too
/// much, and what does not fit until then is drawn late ([`again_now`]) or not at all.
///
/// By the room ([`BY_ROOM`]) twice as many: what 128 ask for has fitted a half of 96 MB in all of our
/// runs since there is one, and what 64 ask for one of 64 MB.
fn batch_for(set: Option<usize>, half: u64, rule: Rule) -> usize {
    match set {
        Some(n) => n.min(1024),
        None if rule == Rule::ByRoom && half >= HALF_8GB => 128,
        None if rule == Rule::ByRoom => ((half >> 20) as usize).clamp(BATCH_EASY, 128),
        None if half >= HALF => 128,
        None if half >= HALF_8GB => 64,
        None => ((half >> 21) as usize).clamp(BATCH_EASY, 128),
    }
}

/// The largest group count a record of the run asked for, as the card reported it.
static LARGEST: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A list's last run had a record that asked for `groups` groups, the most of its records.
pub(crate) fn groups_asked(groups: u32) {
    LARGEST.fetch_max(groups, std::sync::atomic::Ordering::Relaxed);
}

/// Whether an indirect record with groups of `record_bytes` may go into a batch: its groups past
/// what a batch has for sure ([`batch_room`]) are not drawn, in the batch or after it
/// ([`again_now`]). Alone, a record has the whole buffer, in parts.
pub(crate) fn batch_holds(records: &Records, record_bytes: u32) -> bool {
    let largest = LARGEST.load(std::sync::atomic::Ordering::Relaxed);
    // (one that the whole buffer does not hold runs in parts)
    let whole = !part_room() || u64::from(largest) * u64::from(record_bytes) <= records.bytes;
    whole && holds(batch_room(records), record_bytes, largest)
}

/// [`batch_holds`] for `room` bytes, the largest record so far having asked for `largest` groups:
/// always in a full half; in a smaller one where a quarter more groups than that fit, and at least
/// 2,560 (the largest records players' cards met had 1,500 to 2,900).
fn holds(room: u64, record_bytes: u32, largest: u32) -> bool {
    let groups = (u64::from(largest) * 5 / 4).clamp(2_560, 4_096);
    room >= HALF || groups * u64::from(record_bytes) <= room
}

/// The bytes of the records' buffer one batch has for sure: a half with [`halves_on`]. Two batches
/// in a row share the buffer, the second from where the first ended (`crate::draw`
/// `State::flush_mesh`), so one may ask for more where the other leaves it.
pub(crate) fn batch_room(records: &Records) -> u64 {
    if halves_on() { records.bytes / 2 } else { records.bytes }
}

/// The least a batch is made ahead of need. Smaller ones cost more barriers a frame, so they are
/// made only where a batch of this many is about to ask for more than its room ([`Rule::full`]): in
/// players' logs eight records asked for up to 187 MB of 128 (RX 5700 XT), and what did not fit was
/// not drawn. A record alone always fits (`crate::draw` `defer_mesh`, its groups a part).
const BATCH_EASY: usize = 8;
/// Frames after a change before what the card says is of batches made since.
const BATCH_SETTLES: u64 = 6;
/// Frames in which no batch asked for much before batches grow again.
const BATCH_CALM: u64 = 90;
/// The same by the room ([`Rule::ByRoom`]).
const BATCH_CALM_BY_ROOM: u64 = 30;

/// `LARP_MESH_BATCH_ROOM` (on for cards of 8 GB and more, [`room_enough`]; `0`: off): batches are made smaller where one is about to ask for more than its
/// room, not from three eighths of it on ([`Rule::ByRoom`]), and are larger to begin with
/// ([`batch_for`]). Never in turns: the size is a memory of the last seconds, and the places of a pair's
/// own are made for the largest batch at the start.
static BY_ROOM: larp_core::turns::Switch = larp_core::turns::Switch::still_by("LARP_MESH_BATCH_ROOM", || room_enough(crate::cardmem::card_size()));

/// Whether batches go by the room unless told otherwise: with halves of 96 MB and more. Those of the smaller cards were
/// not tried on one.
fn room_enough(size: crate::cardmem::CardSize) -> bool {
    use crate::cardmem::CardSize::{Gb8, Larger};
    matches!(size, Gb8 | Larger)
}

/// When batches are made smaller and larger ([`Sizer`]).
///
/// Half as many records do not ask for half as much: the large ones stand together. On one drive
/// through the city batches of 64, 32 and 16 asked for 0.70, 0.53 and 0.44 of what 128 did. So the
/// early step costs batches (some 8 us of the card's time each on an RX 5700 XT) and buys little room;
/// and whether the most of a second came to 35 or to 37 of 96 MB decided if a run had 140 batches a
/// frame or 230.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Rule {
    /// Smaller past three eighths of the room, larger after [`BATCH_CALM`] frames under three
    /// sixteenths: between the two the size stays what it happened to be.
    Early,
    /// Smaller past three quarters, larger after [`BATCH_CALM_BY_ROOM`] frames under three eighths.
    ByRoom,
}

fn rule() -> Rule {
    rule_of(BY_ROOM.on(), FELL_BACK.load(std::sync::atomic::Ordering::Relaxed))
}

fn rule_of(by_room: bool, fell_back: bool) -> Rule {
    if by_room && !fell_back { Rule::ByRoom } else { Rule::Early }
}

/// The most a batch holds after that: what it would without the switch.
fn most_after_a_fall() -> usize {
    batch_size().min(batch_for(None, half_bytes(), Rule::Early))
}

/// Whether batches by the room once had no room for a record: the old rule from then on, for the run.
static FELL_BACK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A list's last run had `records` its batches had no room for, drawn after them or not at all. From
/// here on every batch gathered is no larger than without the switch, and what has no room runs after it
/// ([`again_now`]). Lists recorded before, as many as the card is behind, stay as they are.
pub(crate) fn no_room(records: u32) {
    use std::sync::atomic::Ordering::Relaxed;
    if records > 0 && rule() == Rule::ByRoom && !FELL_BACK.swap(true, Relaxed) {
        tracing::warn!(records, "mesh records: a batch had no room for all its records, smaller batches from now on, as without LARP_MESH_BATCH_ROOM");
        let mut sizer = SIZER.lock().unwrap_or_else(|e| e.into_inner());
        sizer.fall_back(crate::frame::current(), most_after_a_fall());
        BATCH_NOW.fetch_min(sizer.now, Relaxed);
        AGAIN_UNTIL.fetch_max(sizer.again, Relaxed);
    }
}

impl Rule {
    /// Whether batches of `now` records that ask for `asked` of `room` bytes are to be smaller.
    fn full(self, asked: u64, room: u64, now: usize) -> bool {
        let eighths = match self {
            _ if now <= BATCH_EASY => 7,
            Rule::Early => 3,
            Rule::ByRoom => 6,
        };
        now > 1 && asked * 8 > room * eighths
    }

    /// Whether batches of `now` records that ask for `asked` of `room` bytes are not to grow. (Twice as
    /// large they ask for twice as much at the most, which is then not [`Rule::full`].)
    fn busy(self, asked: u64, room: u64, now: usize) -> bool {
        let sixteenths = if self == Rule::Early && now >= BATCH_EASY { 3 } else { 6 };
        asked * 16 >= room * sixteenths
    }

    fn calm(self) -> u64 {
        match self {
            Rule::Early => BATCH_CALM,
            Rule::ByRoom => BATCH_CALM_BY_ROOM,
        }
    }
}

/// The size of the batches as their room allows. How much a record asks for
/// is known to the card alone, so the batches follow what the last ones
/// asked for ([`asked`]): past three eighths of the room (seven, from
/// [`BATCH_EASY`] down) they are made smaller by halves, before one of them
/// asks for more than there is; after [`BATCH_CALM`] frames under three
/// sixteenths (three eighths, below [`BATCH_EASY`]), larger again up to
/// [`batch_size`]. Twice as large, they stay below what makes them smaller.
///
/// Three eighths, not five as before: the card says what a batch asked for some frames late, and a
/// scene that asks for much more at once must fit until then. [`Rule::ByRoom`] has other bounds.
struct Sizer {
    now: usize,
    changed: u64,
    busy: u64,
    /// Until this frame, what a batch has no room for runs after it ([`again_now`]).
    again: u64,
}

/// Frames for which what a batch has no room for runs after it, from the last that asked for much.
const BATCH_AGAIN: u64 = 30;

impl Sizer {
    /// A batch asked for `asked` of `room` bytes, read in frame `frame`; the most one asked for
    /// without its records of more than 4,096 groups was `rest`. Those ask for the same in any batch, so the
    /// size goes by the rest. (One batch of one such record each would cost all others theirs.)
    fn asked_beside(&mut self, rule: Rule, (whole, rest): (u64, u64), room: u64, frame: u64, most: usize) {
        let asked = rest;
        self.now = self.now.min(most);
        let settled = frame >= self.changed + BATCH_SETTLES;
        if rule.busy(asked, room, self.now) {
            self.busy = frame;
        }
        if rule.full(asked, room, self.now) || whole > room {
            self.again = frame + BATCH_AGAIN;
        }
        let mut asked = asked;
        if settled && rule.full(asked, room, self.now) {
            while rule.full(asked, room, self.now) {
                // (stops at [`BATCH_EASY`] on its way down, for the other measure from there on)
                let half = self.now / 2;
                self.now = if self.now > BATCH_EASY { half.max(BATCH_EASY) } else { half };
                asked /= 2;
                self.changed = frame;
            }
        } else if self.now < most && frame >= self.busy.max(self.changed) + rule.calm() {
            self.now = (self.now * 2).min(most);
            self.changed = frame;
        }
    }

    /// A record had no room ([`no_room`]): at most `most` a batch at once, however lately the size changed,
    /// and the second run on.
    fn fall_back(&mut self, frame: u64, most: usize) {
        self.now = self.now.min(most);
        self.again = self.again.max(frame + BATCH_AGAIN);
    }

    #[cfg(test)]
    fn asked_by(&mut self, rule: Rule, asked: u64, room: u64, frame: u64, most: usize) {
        self.asked_beside(rule, (asked, asked), room, frame, most);
    }

    #[cfg(test)]
    fn asked(&mut self, asked: u64, room: u64, frame: u64, most: usize) {
        self.asked_by(Rule::Early, asked, room, frame, most);
    }
}

static SIZER: std::sync::Mutex<Sizer> = std::sync::Mutex::new(Sizer { now: usize::MAX, changed: 0, busy: 0, again: 0 });
/// [`Sizer::now`] and [`Sizer::again`], for the recording threads.
static BATCH_NOW: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX);
static AGAIN_UNTIL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether what a batch has no room for in the records' buffer runs after it, an execution at a
/// time, each with the whole buffer (`LARP_MESH_RECORDS_AGAIN`: `1`, the default, while batches
/// ask for much of their room; `2`, always; `0`, never: it is not drawn).
///
/// Not always, for which ones are left out is known to the card alone: every execution of the
/// batch is recorded twice, with two barriers between, and those cost the card the same with
/// nothing to do (1.15 us an execution on an RX 5700 XT, some 3,500 of them a frame in the street;
/// predication skips no barrier, and made the empty executions no cheaper).
pub(crate) fn again_now() -> bool {
    static MODE: OnceLock<u8> = OnceLock::new();
    let mode = *MODE.get_or_init(|| {
        let mode = std::env::var("LARP_MESH_RECORDS_AGAIN").ok().and_then(|v| v.trim().parse::<u8>().ok()).map_or(1, |m| m.min(2));
        tracing::info!(mode, "mesh records: what a batch has no room for runs after it (LARP_MESH_RECORDS_AGAIN; 1: while batches ask for much)");
        mode
    });
    match mode {
        0 => false,
        1 => crate::frame::current() < AGAIN_UNTIL.load(std::sync::atomic::Ordering::Relaxed),
        _ => true,
    }
}

/// The most executions gathered into a batch now: [`batch_size`], or fewer
/// while batches ask for much of their room.
pub(crate) fn batch_now() -> usize {
    batch_size().min(BATCH_NOW.load(std::sync::atomic::Ordering::Relaxed))
}

/// [`again_now`] on or off, until a batch's figures are read again.
#[cfg(test)]
pub(crate) fn set_again_for_test(on: bool) {
    AGAIN_UNTIL.store(if on { u64::MAX } else { 0 }, std::sync::atomic::Ordering::Relaxed);
}

/// The most a batch of a list's last run asked for, in bytes (0: it had none), and the most one
/// asked for without its records of more than 4,096 groups (not of the same batch, it may be).
pub(crate) fn asked(bytes: u64, rest: u64) {
    if bytes == 0 {
        return;
    }
    let Some(records) = records() else { return };
    let mut sizer = SIZER.lock().unwrap_or_else(|e| e.into_inner());
    let rule = rule();
    // (after a fall back no more than there would have been without the switch)
    let most = if BY_ROOM.on() && rule == Rule::Early { most_after_a_fall() } else { batch_size() };
    sizer.asked_beside(rule, (bytes, rest), batch_room(records), crate::frame::current(), most);
    BATCH_NOW.store(sizer.now, std::sync::atomic::Ordering::Relaxed);
    AGAIN_UNTIL.store(sizer.again, std::sync::atomic::Ordering::Relaxed);
}

/// The command signature of a batched record's compute pass (`draw` false:
/// the records' address into root parameter `param`, then a dispatch) or of
/// its draw (the address, then a draw), under `root`, made once.
pub(crate) fn batch_signature(root: &ID3D12RootSignature, param: u32, draw: bool) -> Option<ID3D12CommandSignature> {
    type Made = Vec<(usize, u32, bool, ID3D12RootSignature, ID3D12CommandSignature)>;
    static MADE: std::sync::Mutex<Made> = std::sync::Mutex::new(Vec::new());
    let key = windows::core::Interface::as_raw(root) as usize;
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((.., s)) = made.iter().find(|(k, p, d, ..)| (*k, *p, *d) == (key, param, draw)) {
        return Some(s.clone());
    }
    let arguments = [
        D3D12_INDIRECT_ARGUMENT_DESC {
            Type: D3D12_INDIRECT_ARGUMENT_TYPE_UNORDERED_ACCESS_VIEW,
            Anonymous: D3D12_INDIRECT_ARGUMENT_DESC_0 {
                UnorderedAccessView: D3D12_INDIRECT_ARGUMENT_DESC_0_4 { RootParameterIndex: param },
            },
        },
        D3D12_INDIRECT_ARGUMENT_DESC {
            Type: if draw { D3D12_INDIRECT_ARGUMENT_TYPE_DRAW } else { D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH },
            ..Default::default()
        },
    ];
    let desc = D3D12_COMMAND_SIGNATURE_DESC {
        ByteStride: crate::indirect::BATCH_RECORD_BYTES as u32,
        NumArgumentDescs: arguments.len() as u32,
        pArgumentDescs: arguments.as_ptr(),
        NodeMask: 0,
    };
    let mut signature: Option<ID3D12CommandSignature> = None;
    // SAFETY: a description of two arguments under `root`, which has `param`.
    let r = unsafe { crate::host::host()?.device.CreateCommandSignature(&desc, root, &mut signature) };
    match (r, signature) {
        (Ok(()), Some(s)) => {
            made.push((key, param, draw, root.clone(), s.clone()));
            Some(s)
        }
        (r, _) => {
            tracing::warn!(error = ?r.err(), param, draw, "mesh records: no command signature for a batched record, its draws are dropped");
            None
        }
    }
}

/// Command signature for a batched dispatch or draw with no root argument. If the device refuses
/// it, batches fall back to the signatures with one.
pub(crate) fn plain_signature(draw: bool) -> Option<ID3D12CommandSignature> {
    static MADE: OnceLock<[Option<ID3D12CommandSignature>; 2]> = OnceLock::new();
    MADE.get_or_init(|| {
        let make = |draw: bool| {
            let arg = D3D12_INDIRECT_ARGUMENT_DESC {
                Type: if draw { D3D12_INDIRECT_ARGUMENT_TYPE_DRAW } else { D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH },
                ..Default::default()
            };
            let desc = D3D12_COMMAND_SIGNATURE_DESC {
                ByteStride: crate::indirect::BATCH_RECORD_BYTES as u32,
                NumArgumentDescs: 1,
                pArgumentDescs: &arg,
                NodeMask: 0,
            };
            let mut s: Option<ID3D12CommandSignature> = None;
            // SAFETY: a description of one argument and no root signature.
            let r = unsafe { crate::host::host()?.device.CreateCommandSignature(&desc, None, &mut s) };
            if let Err(e) = r {
                tracing::warn!(%e, draw, "mesh records: no signature without a root argument, batches set the place as one");
            }
            s
        };
        [make(false), make(true)]
    })[usize::from(draw)]
    .clone()
}

/// Barrier between a batch's clamps and its passes, which read the place words.
pub(crate) fn clamp_to_records(list: &crate::host::HostList) {
    let b = D3D12_GLOBAL_BARRIER {
        SyncBefore: D3D12_BARRIER_SYNC_COMPUTE_SHADING,
        SyncAfter: D3D12_BARRIER_SYNC_COMPUTE_SHADING | D3D12_BARRIER_SYNC_VERTEX_SHADING,
        AccessBefore: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
        AccessAfter: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
    };
    let group = D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_GLOBAL,
        NumBarriers: 1,
        Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: &b },
    };
    // SAFETY: an open list.
    unsafe { list.list7().Barrier(&[group]) };
}

/// `LARP_MESH_DEPTH_BIND` (on; `0` goes back to two binds): a gathered mesh execution whose draw takes nothing of the
/// title's (depth only: our vertex shader reads the records, and there is no pixel program) is
/// bound for its compute pass alone (`crate::draw`, `State::bind_mesh_records_once`). As it was,
/// the draw got a bind of its own, whose every setting the batch set again.
pub(crate) fn depth_bound_once() -> bool {
    #[cfg(test)]
    match TEST_ONCE.load(std::sync::atomic::Ordering::Relaxed) {
        0 => return false,
        1 => return true,
        _ => {}
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = bound_once_by(std::env::var("LARP_MESH_DEPTH_BIND").ok().as_deref());
        if !on {
            tracing::info!("mesh records: draws of depth alone are bound twice, as before (LARP_MESH_DEPTH_BIND=0)");
        }
        on
    })
}

/// What the switch's value says: once, but for `0`.
fn bound_once_by(value: Option<&str>) -> bool {
    value.is_none_or(|v| v.trim() != "0")
}

#[cfg(test)]
#[test]
fn draws_of_depth_alone_are_bound_once_unless_told_otherwise() {
    assert!([None, Some(""), Some("once"), Some("1")].into_iter().all(bound_once_by));
    assert!(!bound_once_by(Some("0")) && !bound_once_by(Some(" 0 ")));
}

/// Tests: [`depth_bound_once`] from now on: 0 off, 1 on, else as the switch says.
#[cfg(test)]
pub(crate) static TEST_ONCE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(2);

/// `LARP_MESH_ARGS_ONCE` (on; `0` goes back): the root signatures and arguments of a mesh execution gathered for a
/// batch go into the batch's item alone. As it was, its bind sent them to the list too, where nothing ran
/// with them before the batch set them all again. The batch also sets the records' view once for items
/// in a row under one root signature, and asks for a buffer's address once for items in a row that
/// share it. After Shoouie's change for LumeGX-RDNA1 (pull request 403).
pub(crate) fn args_once() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_ARGS.get() {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = larp_core::switch::on_or("LARP_MESH_ARGS_ONCE", true);
        if on {
            tracing::info!("mesh records: a gathered execution's root arguments are set by its batch alone (LARP_MESH_ARGS_ONCE)");
        }
        on
    })
}

#[cfg(test)]
thread_local! {
    /// Tests: [`args_once`] on this thread from now on; none: as the switch says.
    pub(crate) static TEST_ARGS: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// The calls [`args_once`] left out where executions were gathered.
static ARGS_LEFT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(crate) fn args_left_out(calls: u64) {
    if calls > 0 {
        ARGS_LEFT.fetch_add(calls, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Tests: the calls left out since the last call.
#[cfg(test)]
pub(crate) fn args_left_for_test() -> u64 {
    ARGS_LEFT.swap(0, std::sync::atomic::Ordering::Relaxed)
}

/// Binds of draws left out by [`depth_bound_once`], and the executions in batches when the last line
/// was written.
static ONCE: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

pub(crate) fn draw_bind_left_out() {
    ONCE[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// Tests: the binds left out since the last call.
#[cfg(test)]
pub(crate) fn taken_for_test() -> u64 {
    ONCE[0].swap(0, std::sync::atomic::Ordering::Relaxed)
}

/// The lines of a window of `frames` frames, each with its switch on.
pub(crate) fn window(frames: f64) {
    use std::sync::atomic::Ordering::Relaxed;
    if args_once() {
        let calls = ARGS_LEFT.swap(0, Relaxed) as f64 / frames.max(1.0);
        tracing::info!("mesh records: root signatures and arguments not sent while gathering, a frame: {calls:.0} (LARP_MESH_ARGS_ONCE)");
    }
    if !depth_bound_once() {
        return;
    }
    let left = ONCE[0].swap(0, Relaxed) as f64 / frames.max(1.0);
    let now = BATCHES[1].load(Relaxed);
    let all = (now - ONCE[1].swap(now, Relaxed)) as f64 / frames.max(1.0);
    tracing::info!("mesh records: binds of draws left out per frame {left:.0}, of {all:.0} executions in batches (LARP_MESH_DEPTH_BIND)");
}

/// Batches run and the executions in them, and those whose clamp could not be
/// recorded (dropped), for a line every 1,000 batches.
static BATCHES: [std::sync::atomic::AtomicU64; 4] = [const { std::sync::atomic::AtomicU64::new(0) }; 4];

/// A batch of `n` executions ran, `dropped` of them without a clamp; `early`: its clamps ran before
/// its wait ([`early_now`]).
pub(crate) fn batched(n: usize, dropped: usize, early: bool) {
    use std::sync::atomic::Ordering::Relaxed;
    let b = BATCHES[0].fetch_add(1, Relaxed) + 1;
    let all = BATCHES[1].fetch_add(n as u64, Relaxed) + n as u64;
    let lost = BATCHES[2].fetch_add(dropped as u64, Relaxed) + dropped as u64;
    let early = BATCHES[3].fetch_add(u64::from(early), Relaxed) + u64::from(early);
    if b == 1 || b % 20_000 == 0 {
        tracing::info!(batches = b, executions = all, without_a_clamp = lost, "mesh records: batches run so far");
        if early_made() {
            tracing::info!(clamped_before_the_wait = early, "mesh records: of these batches (LARP_MESH_CLAMP_EARLY)");
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// With the switch no part runs more groups than its place holds, and none takes more of the ring than
    /// before unless a record asked for more or every such part waited already.
    #[test]
    fn a_part_has_room_for_all_it_may_run_and_waits_no_more_often() {
        const MOST: u32 = 4_096;
        for bytes in [2 * HALF_6GB, 2 * HALF_8GB, 2 * HALF] {
            for rb in [1_000u32, 2_576, 15_000, 24_000, 25_000, 40_000] {
                let per_part = (bytes / u64::from(rb)).min(65_535) as u32;
                let place = |groups: u32| u64::from(groups) * u64::from(rb);
                let alone = 2 * place(MOST) > bytes;
                for largest in [0, 1_893, 4_096, 8_905, 65_535] {
                    let given = room_for(per_part, rb, bytes, MOST, largest);
                    assert!(place(given) <= bytes);
                    if alone {
                        assert_eq!(given, per_part);
                    } else if largest <= MOST {
                        assert_eq!(given, per_part.min(MOST), "{rb} {largest}");
                    } else {
                        assert!(given >= largest.min(per_part), "{rb} {largest}");
                    }
                }
                // What keeps a program out of the batches is a record this large.
                if !holds(bytes / 2, rb, 8_905) {
                    assert!(alone, "{rb}");
                }
            }
        }
    }

    const ROOM: u64 = 128 << 20;

    #[test]
    fn cards_of_8_gb_and_less_get_smaller_halves_and_fewer_records_a_batch() {
        use crate::cardmem::CardSize::{Gb4, Gb6, Gb8, Larger};
        assert_eq!([Gb4, Gb6, Gb8, Larger].map(|size| half_for(None, size) >> 20), [64, 64, 96, 128]);
        // Asked for: on any card.
        assert_eq!(half_for(Some(128), Gb4), 128 << 20);
        assert_eq!(half_for(Some(64), Larger), 64 << 20);
        assert_eq!(half_for(Some(1), Gb4), 16 << 20);
        assert_eq!([128 << 20, 96 << 20, 64 << 20, 32 << 20, 16 << 20].map(|h| batch_for(None, h, Rule::Early)), [128, 64, 32, 16, 8]);
        assert_eq!(batch_for(None, 1 << 30, Rule::Early), 128);
        assert_eq!(batch_for(Some(128), 64 << 20, Rule::Early), 128);
        assert_eq!(batch_for(Some(0), 64 << 20, Rule::Early), 0);
    }

    #[test]
    fn a_record_too_large_for_a_small_half_runs_alone() {
        // A full half takes every record, as before.
        assert!(holds(128 << 20, 64 << 10, 4_096));
        // In 64 MB: records of 16 KB a group up to 4,096 groups, of 24 KB while none was large.
        assert!(holds(64 << 20, 16 << 10, 4_562));
        assert!(holds(64 << 20, 24 << 10, 1_500));
        assert!(!holds(64 << 20, 24 << 10, 2_900));
        assert!(!holds(64 << 20, 32 << 10, 0));
    }

    /// What a batch of `n` records asks for where a full one of 128 asks for `full`.
    fn run(sizer: &mut Sizer, frames: std::ops::Range<u64>, full: u64) -> usize {
        for frame in frames {
            let n = sizer.now.min(128) as u64;
            sizer.asked(full * n / 128, ROOM, frame, 128);
        }
        sizer.now
    }

    #[test]
    fn early_clamps_take_turns_from_off() {
        assert_eq!([0, 1, 2, 3].map(on_in), [false, true, false, true]);
        let on = |vendor| [None, Some("0"), Some(" 1 "), Some("turns"), Some("")].map(|v| early_from(v, vendor));
        assert_eq!(on(Some(0x1002)), [1, 0, 1, 2, 0]);
        for other in [Some(0x10de), Some(0x8086), None] {
            assert_eq!(on(other), [0, 0, 1, 2, 0], "{other:x?}");
        }
    }

    #[test]
    fn batches_shrink_before_their_room_ends_and_grow_back() {
        let mut sizer = Sizer { now: usize::MAX, changed: 0, busy: 0, again: 0 };
        // A third of the room: as they are, and nothing runs twice.
        assert_eq!(run(&mut sizer, 10..200, 42 << 20), 128);
        assert_eq!(sizer.again, 0);
        // The city's usual 62 MB: smaller already, long before the room ends.
        assert_eq!(run(&mut sizer, 200..210, 62 << 20), 64);
        // It stays so, without going back and forth, and nothing runs twice for long.
        assert_eq!(run(&mut sizer, 210..1000, 62 << 20), 64);
        assert_eq!(sizer.again, 200 + BATCH_AGAIN);
        // Four times the room: small enough at once.
        assert_eq!(run(&mut sizer, 1000..1001, 512 << 20), 8);
        assert_eq!(run(&mut sizer, 1001..2000, 512 << 20), 8);
        assert_eq!(sizer.again, 1000 + BATCH_AGAIN);
        // Calm again.
        assert_eq!(run(&mut sizer, 2000..2400, 40 << 20), 128);
    }

    #[test]
    fn what_older_batches_asked_for_does_not_shrink_them_twice() {
        let mut sizer = Sizer { now: 128, changed: 0, busy: 0, again: 0 };
        for frame in 100..100 + BATCH_SETTLES {
            sizer.asked(100 << 20, ROOM, frame, 128);
        }
        assert_eq!(sizer.now, 32);
        sizer.asked(u64::from(u32::MAX) << 8, ROOM, 200, 128);
        assert_eq!(sizer.now, 1);
        // A smaller choice of the player's is kept.
        for frame in 10_000..11_000 {
            sizer.asked(1, ROOM, frame, 4);
        }
        assert_eq!(sizer.now, 4);
    }

    /// Eight records that ask for more than the room (187 MB of 128, a player's log): fewer a
    /// batch, until what they ask for fits; no fewer than that takes, and more again after.
    #[test]
    fn eight_records_too_large_for_the_room_are_split_further() {
        let mut sizer = Sizer { now: 8, changed: 0, busy: 0, again: 0 };
        let mut lost_until = 0;
        for frame in 100..2000 {
            let asked = (187 << 20) / 8 * sizer.now as u64;
            if asked > ROOM {
                lost_until = frame;
            }
            sizer.asked(asked, ROOM, frame, 128);
        }
        assert_eq!((sizer.now, lost_until), (4, 100));
        assert_eq!(run(&mut sizer, 2000..4000, 40 << 20), 128);
    }

    /// In the halves of a 4 GB card: the usual load leaves its batches of 32 as they are and runs
    /// nothing twice; too much for a half makes them as small as it takes, and never more than 32
    /// after.
    #[test]
    fn small_halves_keep_their_batches_and_shrink_as_far() {
        let most = batch_for(None, HALF_6GB, Rule::Early);
        let mut sizer = Sizer { now: usize::MAX, changed: 0, busy: 0, again: 0 };
        // (62 MB in 128 records)
        for frame in 10..1000 {
            sizer.asked((62 << 20) / 128 * sizer.now.min(most) as u64, HALF_6GB, frame, most);
        }
        assert_eq!((sizer.now, sizer.again), (32, 0));
        // (records of 23 MB: two fit)
        for frame in 1000..2000 {
            sizer.asked((23 << 20) * sizer.now as u64, HALF_6GB, frame, most);
        }
        assert_eq!(sizer.now, 2);
        assert!(sizer.again < 2000);
        for frame in 2000..4000 {
            sizer.asked(1 << 20, HALF_6GB, frame, most);
        }
        assert_eq!(sizer.now, most);
    }

    /// A few large records that fit in the room do not cost all others their batches.
    #[test]
    fn large_records_that_fit_keep_batches_of_eight() {
        let mut sizer = Sizer { now: 8, changed: 0, busy: 0, again: 0 };
        for frame in 100..2000 {
            sizer.asked(100 << 20, ROOM, frame, 128);
        }
        assert_eq!((sizer.now, sizer.again), (8, 0));
        // Two of 70 MB side by side: apart, and no further once each has the room alone.
        for frame in 2000..4000 {
            sizer.asked(if sizer.now > 1 { 140 << 20 } else { 70 << 20 }, ROOM, frame, 128);
        }
        assert_eq!(sizer.now, 1);
    }

    /// The most a batch asked for in each second of a dense part of the city, in MB, with batches
    /// of 128 throughout (RX 5700 XT).
    const CITY: [u64; 32] = [
        27, 31, 31, 32, 43, 55, 56, 38, 51, 67, 52, 63, 31, 28, 32, 32, 38, 36, 32, 35, 20, 29, 28, 27, 27, 24, 25, 25, 26, 26, 25, 26,
    ];

    /// Hundredths of what 128 records ask for that fewer ask for, from the same scene at other sizes.
    fn share(now: usize) -> u64 {
        match now {
            128.. => 100,
            64.. => 70,
            32.. => 53,
            16.. => 44,
            _ => 36,
        }
    }

    /// That scene at 28 frames a second, each figure read three frames late and `scale` hundredths of what
    /// it was: executions in whole batches (4,500 a frame), a frame; frames in which what has no room runs
    /// twice; the most of a batch, MB.
    fn city(rule: Rule, half: u64, scale: u64) -> (usize, usize, u64) {
        let most = batch_for(None, half, rule);
        let mut sizer = Sizer { now: most, changed: 0, busy: 0, again: 0 };
        let (mut batches, mut twice, mut top) = (0, 0, 0);
        let mut late = std::collections::VecDeque::from([0; 3]);
        for frame in 0..CITY.len() * 28 {
            let asked = (CITY[frame / 28] << 20) * share(sizer.now) / 100 * scale / 100;
            top = top.max(asked >> 20);
            late.push_back(asked);
            batches += 4_500 / sizer.now;
            twice += usize::from((frame as u64) < sizer.again);
            sizer.asked_by(rule, late.pop_front().unwrap(), half, frame as u64, most);
        }
        (batches / (CITY.len() * 28), twice, top)
    }

    #[test]
    fn by_the_room_is_for_cards_of_8_gb_and_more() {
        use crate::cardmem::CardSize::{Gb4, Gb6, Gb8, Larger};
        assert_eq!([Gb4, Gb6, Gb8, Larger].map(room_enough), [false, false, true, true]);
        // (The halves they have.)
        assert!([Gb8, Larger].into_iter().all(|size| half_for(None, size) >= HALF_8GB));
    }

    #[test]
    fn by_the_room_a_scene_keeps_its_batches_whatever_the_chance() {
        // As it was: a tenth more or less asked for, and the batches of the same scene differ by half.
        let early = [90, 100, 110].map(|scale| city(Rule::Early, HALF_8GB, scale));
        let room = [90, 100, 110].map(|scale| city(Rule::ByRoom, HALF_8GB, scale));
        for ((was, _, _), (is, twice, top)) in early.into_iter().zip(room) {
            assert!(is * 2 < was, "{early:?} {room:?}");
            assert!(is <= 40 && twice <= 2 * BATCH_AGAIN as usize && top <= 96, "{room:?}");
        }
        // 6 GB: 64 a batch, under the half too.
        for scale in [90, 100, 110] {
            let (was, is) = (city(Rule::Early, HALF_6GB, scale), city(Rule::ByRoom, HALF_6GB, scale));
            assert!(is.0 * 2 < was.0 && is.2 <= 64, "{was:?} {is:?}");
        }
    }

    #[test]
    fn by_the_room_the_size_settles_and_what_is_too_much_is_split_as_ever() {
        assert_eq!([128 << 20, 96 << 20, 64 << 20, 32 << 20, 4 << 20].map(|h| batch_for(None, h, Rule::ByRoom)), [128, 128, 64, 32, 8]);
        assert_eq!(batch_for(Some(64), 96 << 20, Rule::ByRoom), 64);
        // Twice as large asks for twice as much at the most: what may grow is never too full then.
        for now in [1, 2, 4, 8, 16, 32, 64] {
            for asked in 1..=96 {
                if !Rule::ByRoom.busy(asked, 96, now) {
                    assert!(!Rule::ByRoom.full(2 * asked, 96, 2 * now), "{now} {asked}");
                }
            }
        }
        // Eight records of 23 MB, for as long as the view stays: lost for the first figure at the most.
        let mut sizer = Sizer { now: 128, changed: 0, busy: 0, again: 0 };
        let mut over = 0;
        for frame in 100..1000 {
            let asked = (23 << 20) * sizer.now.min(8) as u64;
            over += u32::from(asked > HALF_8GB && frame >= sizer.again);
            sizer.asked_by(Rule::ByRoom, asked, HALF_8GB, frame, 128);
        }
        assert_eq!(over, 1);
        assert_eq!([(false, false), (false, true), (true, false), (true, true)].map(|(on, fell)| rule_of(on, fell)), [
            Rule::Early,
            Rule::Early,
            Rule::ByRoom,
            Rule::Early
        ]);
        assert!(sizer.now <= 4);
        // And back, a step each 30 calm frames.
        for frame in 1000..1000 + 6 * 31 {
            sizer.asked_by(Rule::ByRoom, 20 << 20, HALF_8GB, frame, 128);
        }
        assert_eq!(sizer.now, 128);
    }

    /// Calm for long, then a view that asks for more than both halves at 128 a batch and for more than one
    /// at 64: only the frames recorded before the card told of it are without the second run, the batches
    /// are those of the old rule from that frame on, and nothing brings the large ones back.
    #[test]
    fn a_sudden_ask_after_calm_falls_back_in_the_frame_it_is_told() {
        const LATE: usize = 3;
        let old = batch_for(None, HALF_8GB, Rule::Early);
        for (peak, ends) in [(200u64, false), (100, false), (200, true)] {
            let mut sizer = Sizer { now: 128, changed: 0, busy: 0, again: 0 };
            let (mut fell, mut missing) = (false, 0);
            // (what a batch asked for, and whether it had no room, on their way back)
            let mut told = std::collections::VecDeque::from([(0, false); LATE]);
            for frame in 0..2_000 {
                let heavy = frame >= 500 && !(ends && frame >= 502);
                let asked = ((if heavy { peak } else { 20 }) << 20) * share(sizer.now) / 100;
                // (half a buffer is what is sure: the other batch of the pair may have the rest)
                let lost = asked > HALF_8GB;
                missing += u32::from(lost && frame >= sizer.again);
                assert!(!fell || sizer.now <= old, "{frame}");
                told.push_back((asked, lost));
                let (asked, lost) = told.pop_front().unwrap();
                if lost && !fell {
                    fell = true;
                    sizer.fall_back(frame, old);
                    assert!(sizer.now <= old && frame + 1 < sizer.again, "at once");
                }
                let (rule, most) = if fell { (Rule::Early, old) } else { (Rule::ByRoom, 128) };
                sizer.asked_by(rule, asked, HALF_8GB, frame, most);
            }
            assert!(fell);
            assert_eq!(missing, if ends { 2 } else { LATE as u32 + 1 }, "{peak}");
            assert_eq!(sizer.now == old, ends, "{}", sizer.now);
        }
    }

    /// One record of 10,000 groups, 100 MB of them, does not cost the others their batches; what has no
    /// room beside it runs after the batch.
    #[test]
    fn a_very_large_record_leaves_the_size_to_the_rest() {
        for (rule, rest) in [(Rule::Early, 15 << 20), (Rule::ByRoom, 30 << 20)] {
            let mut sizer = Sizer { now: 64, changed: 0, busy: 0, again: 0 };
            for frame in 100..1000 {
                sizer.asked_beside(rule, ((100 << 20) + rest, rest), HALF_8GB, frame, 64);
            }
            assert_eq!((sizer.now, sizer.again), (64, 999 + BATCH_AGAIN), "{rule:?}");
            // Another batch of the list asks for 90 MB in small ones: that one is seen beside it.
            sizer.asked_beside(rule, (100 << 20, 90 << 20), HALF_8GB, 1000, 64);
            assert!(sizer.now < 64, "{rule:?}");
        }
    }

    /// Outside a batch the parts hold the largest record so far, whatever fits one part.
    #[test]
    fn parts_hold_the_largest_record() {
        for largest in [0, 2_754, 4_096, 4_097, 10_000, 65_535] {
            for (bytes, rb) in [(128u64 << 20, 40_000u32), (192 << 20, 24_000), (192 << 20, 10_000), (256 << 20, 15_000)] {
                let given = room_for((bytes / u64::from(rb)).min(65_535) as u32, rb, bytes, 4_096, largest);
                let parts = crate::indirect::record_parts(given, largest, 1);
                assert!(parts * given >= largest.max(4_096), "{largest} {rb}");
                assert!(largest > 4_096 || parts == 4_096u32.div_ceil(given), "no part more than before");
            }
        }
    }

    /// A large record seen once drops no execution of many small ones and takes no part from one: with
    /// 2,048 records each has at least the parts it had, with few as many as the large one needs.
    #[test]
    fn a_large_record_seen_before_costs_many_small_ones_nothing() {
        use crate::indirect::{MOST_RECORD_PARTS, record_parts};
        for per_part in [1_000u32, 2_730, 4_096, 5_000, 12_500] {
            let before = 4_096u32.div_ceil(per_part);
            for records in [1u32, 2, 100, 1_365, 1_366, 2_048, 4_096, 5_000] {
                assert_eq!(record_parts(per_part, 0, records), before);
                for largest in [4_097, 10_000, 65_535] {
                    let parts = record_parts(per_part, largest, records);
                    assert!(parts >= before);
                    // Dropped only where it was before.
                    assert_eq!(parts * records > MOST_RECORD_PARTS, before * records > MOST_RECORD_PARTS, "{per_part} {records} {largest}");
                }
            }
        }
        assert_eq!([1, 1_365, 1_366, 2_048].map(|records| record_parts(4_096, 10_000, records)), [3, 3, 2, 2]);
        assert_eq!(record_parts(4_096, 10_000, 4_096), 1);
    }

    /// A size changed the frame before does not hold the fall back up.
    #[test]
    fn the_fall_back_waits_for_nothing() {
        let mut sizer = Sizer { now: 128, changed: 700, busy: 700, again: 0 };
        sizer.fall_back(701, 64);
        assert_eq!((sizer.now, sizer.again), (64, 701 + BATCH_AGAIN));
        // Smaller already, guarded for longer already: as it is.
        let mut sizer = Sizer { now: 8, changed: 0, busy: 0, again: 900 };
        sizer.fall_back(701, 64);
        assert_eq!((sizer.now, sizer.again), (8, 900));
    }
}
