//! Counters: always compiled, relaxed atomic adds.
//! Each present takes a snapshot of what changed since the last one, hands
//! it to the overlay hook and writes it as a row of the run's TSV file.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// What is counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum Counter {
    HostCalls,
    Draws,
    Dispatches,
    Submissions,
    Cuts,
    Holds,
    /// Gate waits longer than 0.5 ms.
    GateWaits,
    ClampedRecords,
    /// Admitted pipelines first queued at draw or dispatch.
    PsoMisses,
    ViewsMade,
    DedupHits,
    Landings,
    ClassFaults,
    ClassVFallbacks,
    NullHandles,
    Unimplemented,
    /// Host pipelines queued ahead of their first use, at the title's pipeline creation, and those a draw moved to
    /// the front before a maker took them.
    PsoAhead,
    PsoToFront,
    /// Draws and dispatches skipped for a refused pipeline.
    PsoSkipped,
    /// Draws and dispatches skipped for a pipeline still being made after the bounded wait (C5).
    PsoLate,
    /// Summed thread microseconds blocked on pipeline readiness, including timeouts.
    PsoWaitUs,
    /// Pipeline makes stuck in the driver's compiler past the stuck time (a maker added for each).
    PsoStuck,
    /// Pipelines loaded from the pipeline library instead of compiled.
    PsoLibraryLoads,
    /// Pipelines stored into the pipeline library.
    PsoLibraryStores,
    /// Programs read from the translation cache.
    TranslationHits,
    /// Programs translated (not in the translation cache, or no cache).
    TranslationMisses,
    /// Mesh programs past 32 KiB of outputs translated trimmed to a pipeline's pixel program.
    MeshTrims,
    /// Hooked calls run before the title's (the lighting set's hooks).
    HookBefore,
    /// Hooked calls run in place of the title's.
    HookReplace,
    /// Hooked calls run after the title's.
    HookAfter,
    /// Title calls a hook dropped (S1/S2).
    HookSkipped,
    /// Title bindings sent again after a hook's own.
    HookForeign,
    /// Ring slots hooks took.
    HookRingSlots,
    /// Microseconds of title-thread time in hooks (sampled).
    HookCpuUs,
    /// Lighting set: passes taken.
    LightTaken,
    /// Lighting set: passes refused.
    LightRefused,
    /// Lighting set: passes traced.
    LightTraced,
    /// Lighting set: passes run without rays.
    LightUntraced,
    /// Lighting set: sky cube found.
    LightSkyCubeSeen,
    /// Lighting set: lamp lists found.
    LightLampsSeen,
    /// Lighting set: openings read.
    LightOpenings,
    /// Lighting set: layout fixes.
    LightLayoutFix,
    /// Lighting set: frames held on the last good values.
    LightHeldFrames,
    /// Lighting set: exposure writes.
    LightExposureWrites,
    /// Ray sites made misses at translation.
    RtSitesMissed,
    /// Acceleration structure references (must stay 0).
    RtasRefs,
    /// Calls into the title's BVH builder.
    BvhCalls,
    /// BVH builder address arguments at or above 2^40.
    BvhAbove40,
    /// `XMemVirtualAlloc` requests with an address-width field (flags bits 12-14).
    XmemWidthField,
    /// Title copies refused (no window, no kernel route, scratch busy), scratch takes that waited for the card, and
    /// scratch takes refused because every chunk was held by an unsent list.
    CopiesRefused,
    ScratchWaits,
    ScratchRefused,
    /// Closed title lists executed again without a reset, and those refused (allocator reset, scratch held).
    ListsAgain,
    ListsAgainRefused,
    /// Buffer views made of no address (they read 0), or of one outside the title's memory.
    ViewsOfNothing,
    ViewsOutside,
    /// Title memory sections made, the MiB they charge, sections refused for the budget, placeholders split.
    MemSections,
    MemChargedMib,
    MemRefused,
    MemSplits,
    /// Draws and dispatches skipped because a program has no translation yet (lgx-isa), or no pipeline was made.
    NoTranslation,
    /// Draws and dispatches skipped because the driver is still compiling their pipeline.
    PipelineNotYet,
    /// Microseconds the card worked (`LGX_CARD_TIME`).
    CardUs,
    /// Pipelines not made because a program is not on the admission list (`LGX_ADMIT`).
    AdmitRefused,
    /// Draws and clears skipped for want of a card image behind the title's target (the texture lane).
    NoTarget,
    /// Draws with no target bound, run for what their pixel programs write.
    UntargetedDraws,
    /// Depth textures copied to their colour twins (a title barrier into unordered access) and back (one out of it).
    TwinsIn,
    TwinsOut,
    /// Parts of colour images zeroed because a title barrier discards them.
    Discards,
    /// Render passes begun for draws (as many as draws, unless `LGX_MERGE_PASSES`).
    Passes,
    /// Clears that a pass began with, instead of a pass of their own (`LGX_FOLD_CLEARS`).
    ClearsFolded,
    /// Title barrier calls that wait for less than everything and hold back less (`LGX_NARROW_BARRIERS`).
    BarriersNarrowed,
    /// Open passes ended because an indirect call's records had to be capped.
    PassesCapped,
    /// Batches of mesh programs run ahead of their draws, and the dispatches in them.
    MeshStreamBatches,
    MeshStreamRows,
    /// Texture copies refused until card images (the texture lane).
    TextureCopiesRefused,
    /// Indirect calls refused, for any reason (by reason: `IndirectOff` to `IndirectPath`).
    IndirectRefused,
    /// Title queries and predication not recorded on the card yet.
    QueriesSkipped,
    /// Resolves of title queries the card answers (`LGX_OCCLUSION`).
    QueriesAnswered,
    /// Texture views of a console swizzle mode the layer cannot read in place yet (retile lane).
    UnsupportedSwizzle,
    /// Vertex inputs no input-layout element matches by semantic (fetched as null).
    VertexInputUnmatched,
    /// Title draws refused by the draw path (no host list or pipeline, no target view, spill-all, no table space).
    DrawsSkipped,
    /// Texture watch: write faults on armed texture pages, textures found written, textures the sweep uploaded, and
    /// pages made read-only.
    TexWatchFaults,
    TexWatchDirtied,
    TexWatchSwept,
    TexWatchPagesArmed,
    /// Streaming request lifecycle under lgx, in order: resource maps handed out by the pager (requested) and
    /// refused, storage reads enqueued (issued), reads finished in title memory (landed), status entries written
    /// (completed: the title's batch poll sees them), maps given back (released). Issued less landed is in flight.
    StreamRequested,
    StreamRefused,
    StreamIssued,
    StreamLanded,
    StreamCompleted,
    StreamReleased,
    /// Mip residency charges refused against the stream pool budget (the title then drops the job and sets starved).
    MipRefused,
    /// Title indirect calls by the kind of their signature, run or not (`rec::indirect`): draws, indexed draws,
    /// dispatches, mesh dispatches, any other signature.
    IndirectDraws,
    IndirectIndexed,
    IndirectDispatches,
    IndirectMesh,
    IndirectOther,
    /// Indirect calls recorded on the card, and those refused by reason (`rec::indirect::Refused`; their sum is
    /// `indirect_refused`).
    IndirectRun,
    IndirectOff,
    IndirectSignature,
    IndirectThreads,
    IndirectMeshRefused,
    IndirectBuffers,
    IndirectLayout,
    IndirectRecords,
    IndirectMemory,
    IndirectRects,
    IndirectIndexBuffer,
    IndirectPipeline,
    IndirectPath,
    /// Streamed chunks placed in card memory, and left in RAM (`crate::mem::moved`).
    ChunksMoved,
    ChunksLeft,
    /// KiB copied into them.
    ChunkCopyKib,
    /// Their copies that were not what RAM held (`LGX_MEM_DRIFT`).
    ChunkDrift,
    PipelineSets,
    UserSends,
    HostBarriers,
    /// Barriers of every part of the layer as they were recorded, `HostBarriers` among them: for all memory behind writes,
    /// for all memory behind reads alone, and for named memory (`LGX_NAMED_BARRIERS`).
    GlobalBarriers,
    ReadBarriers,
    NamedBarriers,
    CapPasses,
    CapRows,
    MeshCalls,
    MeshAdjacent,
    MeshContiguous,
    DispatchCommands,
    QueueSubmits,
    QueueBuffers,
    QueueWaits,
    /// Compute work put behind uploads, zeros or new images, with the card's own compute queue.
    ComputeBehindUploads,
    PushWords,
    MeshTableNeighbors,
    MeshTableContiguous,
    /// Copies of the title into depth images that cannot be copied into, drawn instead (`LGX_DEPTH_KEPT`).
    DepthCopiesDrawn,
}

impl Counter {
    pub const ALL: [Counter; 135] = [
        Counter::HostCalls,
        Counter::Draws,
        Counter::Dispatches,
        Counter::Submissions,
        Counter::Cuts,
        Counter::Holds,
        Counter::GateWaits,
        Counter::ClampedRecords,
        Counter::PsoMisses,
        Counter::ViewsMade,
        Counter::DedupHits,
        Counter::Landings,
        Counter::ClassFaults,
        Counter::ClassVFallbacks,
        Counter::NullHandles,
        Counter::Unimplemented,
        Counter::PsoAhead,
        Counter::PsoToFront,
        Counter::PsoSkipped,
        Counter::PsoLate,
        Counter::PsoWaitUs,
        Counter::PsoStuck,
        Counter::PsoLibraryLoads,
        Counter::PsoLibraryStores,
        Counter::TranslationHits,
        Counter::TranslationMisses,
        Counter::MeshTrims,
        Counter::HookBefore,
        Counter::HookReplace,
        Counter::HookAfter,
        Counter::HookSkipped,
        Counter::HookForeign,
        Counter::HookRingSlots,
        Counter::HookCpuUs,
        Counter::LightTaken,
        Counter::LightRefused,
        Counter::LightTraced,
        Counter::LightUntraced,
        Counter::LightSkyCubeSeen,
        Counter::LightLampsSeen,
        Counter::LightOpenings,
        Counter::LightLayoutFix,
        Counter::LightHeldFrames,
        Counter::LightExposureWrites,
        Counter::RtSitesMissed,
        Counter::RtasRefs,
        Counter::BvhCalls,
        Counter::BvhAbove40,
        Counter::XmemWidthField,
        Counter::CopiesRefused,
        Counter::ScratchWaits,
        Counter::ScratchRefused,
        Counter::ListsAgain,
        Counter::ListsAgainRefused,
        Counter::ViewsOfNothing,
        Counter::ViewsOutside,
        Counter::MemSections,
        Counter::MemChargedMib,
        Counter::MemRefused,
        Counter::MemSplits,
        Counter::NoTranslation,
        Counter::PipelineNotYet,
        Counter::CardUs,
        Counter::AdmitRefused,
        Counter::NoTarget,
        Counter::UntargetedDraws,
        Counter::TwinsIn,
        Counter::TwinsOut,
        Counter::Discards,
        Counter::Passes,
        Counter::ClearsFolded,
        Counter::BarriersNarrowed,
        Counter::PassesCapped,
        Counter::MeshStreamBatches,
        Counter::MeshStreamRows,
        Counter::TextureCopiesRefused,
        Counter::IndirectRefused,
        Counter::QueriesSkipped,
        Counter::QueriesAnswered,
        Counter::UnsupportedSwizzle,
        Counter::VertexInputUnmatched,
        Counter::DrawsSkipped,
        Counter::TexWatchFaults,
        Counter::TexWatchDirtied,
        Counter::TexWatchSwept,
        Counter::TexWatchPagesArmed,
        Counter::StreamRequested,
        Counter::StreamRefused,
        Counter::StreamIssued,
        Counter::StreamLanded,
        Counter::StreamCompleted,
        Counter::StreamReleased,
        Counter::MipRefused,
        Counter::IndirectDraws,
        Counter::IndirectIndexed,
        Counter::IndirectDispatches,
        Counter::IndirectMesh,
        Counter::IndirectOther,
        Counter::IndirectRun,
        Counter::IndirectOff,
        Counter::IndirectSignature,
        Counter::IndirectThreads,
        Counter::IndirectMeshRefused,
        Counter::IndirectBuffers,
        Counter::IndirectLayout,
        Counter::IndirectRecords,
        Counter::IndirectMemory,
        Counter::IndirectRects,
        Counter::IndirectIndexBuffer,
        Counter::IndirectPipeline,
        Counter::IndirectPath,
        Counter::ChunksMoved,
        Counter::ChunksLeft,
        Counter::ChunkCopyKib,
        Counter::ChunkDrift,
        Counter::PipelineSets,
        Counter::UserSends,
        Counter::HostBarriers,
        Counter::GlobalBarriers,
        Counter::ReadBarriers,
        Counter::NamedBarriers,
        Counter::CapPasses,
        Counter::CapRows,
        Counter::MeshCalls,
        Counter::MeshAdjacent,
        Counter::MeshContiguous,
        Counter::DispatchCommands,
        Counter::QueueSubmits,
        Counter::QueueBuffers,
        Counter::QueueWaits,
        Counter::ComputeBehindUploads,
        Counter::PushWords,
        Counter::MeshTableNeighbors,
        Counter::MeshTableContiguous,
        Counter::DepthCopiesDrawn,
    ];
    pub const COUNT: usize = Self::ALL.len();

    /// The TSV column name.
    pub const fn name(self) -> &'static str {
        match self {
            Counter::HostCalls => "host_calls",
            Counter::Draws => "draws",
            Counter::Dispatches => "dispatches",
            Counter::Submissions => "submissions",
            Counter::Cuts => "cuts",
            Counter::Holds => "holds",
            Counter::GateWaits => "gate_waits",
            Counter::ClampedRecords => "clamped",
            Counter::PsoMisses => "pso_misses",
            Counter::ViewsMade => "views",
            Counter::DedupHits => "dedup_hits",
            Counter::Landings => "landings",
            Counter::ClassFaults => "class_faults",
            Counter::ClassVFallbacks => "class_v",
            Counter::NullHandles => "null_handles",
            Counter::Unimplemented => "unimplemented",
            Counter::PsoSkipped => "pso_skipped",
            Counter::PsoLate => "pso_late",
            Counter::PsoAhead => "pso_ahead",
            Counter::PsoToFront => "pso_to_front",
            Counter::PsoWaitUs => "pso_wait_us",
            Counter::PsoStuck => "pso_stuck",
            Counter::PsoLibraryLoads => "pso_library_loads",
            Counter::PsoLibraryStores => "pso_library_stores",
            Counter::TranslationHits => "translation_hits",
            Counter::TranslationMisses => "translation_misses",
            Counter::MeshTrims => "mesh_trims",
            Counter::HookBefore => "hook.calls_before",
            Counter::HookReplace => "hook.calls_replace",
            Counter::HookAfter => "hook.calls_after",
            Counter::HookSkipped => "hook.skipped",
            Counter::HookForeign => "hook.foreign",
            Counter::HookRingSlots => "hook.ring_slots",
            Counter::HookCpuUs => "hook.cpu_us",
            Counter::LightTaken => "light.taken",
            Counter::LightRefused => "light.refused",
            Counter::LightTraced => "light.traced",
            Counter::LightUntraced => "light.untraced",
            Counter::LightSkyCubeSeen => "light.sky_cube_seen",
            Counter::LightLampsSeen => "light.lamps_seen",
            Counter::LightOpenings => "light.openings",
            Counter::LightLayoutFix => "light.layout_fix",
            Counter::LightHeldFrames => "light.held_frames",
            Counter::LightExposureWrites => "light.exposure_writes",
            Counter::RtSitesMissed => "rt.sites_missed",
            Counter::RtasRefs => "rt.rtas_refs",
            Counter::BvhCalls => "bvh.calls",
            Counter::BvhAbove40 => "bvh.above_40_bits",
            Counter::XmemWidthField => "xmem.width_field",
            Counter::CopiesRefused => "copies_refused",
            Counter::ScratchWaits => "scratch_waits",
            Counter::ScratchRefused => "scratch_refused",
            Counter::ListsAgain => "lists_again",
            Counter::ListsAgainRefused => "lists_again_refused",
            Counter::ViewsOfNothing => "views_of_nothing",
            Counter::ViewsOutside => "views_outside",
            Counter::MemSections => "mem.sections",
            Counter::MemChargedMib => "mem.charged_mib",
            Counter::MemRefused => "mem.refused",
            Counter::MemSplits => "mem.placeholder_splits",
            Counter::NoTranslation => "no_translation",
            Counter::PipelineNotYet => "pipeline_not_yet",
            Counter::CardUs => "card_us",
            Counter::AdmitRefused => "admit.refused",
            Counter::NoTarget => "no_target",
            Counter::UntargetedDraws => "untargeted_draws",
            Counter::TwinsIn => "twins_in",
            Counter::TwinsOut => "twins_out",
            Counter::Discards => "discards",
            Counter::Passes => "passes",
            Counter::ClearsFolded => "clears_folded",
            Counter::BarriersNarrowed => "barriers_narrowed",
            Counter::PassesCapped => "passes_capped",
            Counter::MeshStreamBatches => "mesh_stream.batches",
            Counter::MeshStreamRows => "mesh_stream.rows",
            Counter::TextureCopiesRefused => "texture_copies_refused",
            Counter::IndirectRefused => "indirect_refused",
            Counter::QueriesSkipped => "queries_skipped",
            Counter::QueriesAnswered => "queries_answered",
            Counter::UnsupportedSwizzle => "unsupported_swizzle",
            Counter::VertexInputUnmatched => "vertex_input_unmatched",
            Counter::DrawsSkipped => "draws_skipped",
            Counter::TexWatchFaults => "tex_watch.faults",
            Counter::TexWatchDirtied => "tex_watch.dirtied",
            Counter::TexWatchSwept => "tex_watch.swept",
            Counter::TexWatchPagesArmed => "tex_watch.pages_armed",
            Counter::StreamRequested => "stream.requested",
            Counter::StreamRefused => "stream.refused",
            Counter::StreamIssued => "stream.issued",
            Counter::StreamLanded => "stream.landed",
            Counter::StreamCompleted => "stream.completed",
            Counter::StreamReleased => "stream.released",
            Counter::MipRefused => "mip.refused",
            Counter::IndirectDraws => "indirect.draws",
            Counter::IndirectIndexed => "indirect.indexed",
            Counter::IndirectDispatches => "indirect.dispatches",
            Counter::IndirectMesh => "indirect.mesh",
            Counter::IndirectOther => "indirect.other",
            Counter::IndirectRun => "indirect.run",
            Counter::IndirectOff => "indirect.no_switch",
            Counter::IndirectSignature => "indirect.no_signature",
            Counter::IndirectThreads => "indirect.no_threads",
            Counter::IndirectMeshRefused => "indirect.no_mesh",
            Counter::IndirectBuffers => "indirect.no_buffers",
            Counter::IndirectLayout => "indirect.no_layout",
            Counter::IndirectRecords => "indirect.no_records",
            Counter::IndirectMemory => "indirect.no_memory",
            Counter::IndirectRects => "indirect.no_rects",
            Counter::IndirectIndexBuffer => "indirect.no_index_buffer",
            Counter::IndirectPipeline => "indirect.no_pipeline",
            Counter::IndirectPath => "indirect.no_path",
            Counter::ChunksMoved => "chunks.moved",
            Counter::ChunksLeft => "chunks.left_in_ram",
            Counter::ChunkCopyKib => "chunks.copied_kib",
            Counter::ChunkDrift => "chunks.drift",
            Counter::PipelineSets => "batch.pipeline_sets",
            Counter::UserSends => "batch.user_sends",
            Counter::HostBarriers => "batch.host_barriers",
            Counter::GlobalBarriers => "batch.global_barriers",
            Counter::ReadBarriers => "batch.read_barriers",
            Counter::NamedBarriers => "batch.named_barriers",
            Counter::CapPasses => "batch.cap_passes",
            Counter::CapRows => "batch.cap_rows",
            Counter::MeshCalls => "batch.mesh_calls",
            Counter::MeshAdjacent => "batch.mesh_adjacent",
            Counter::MeshContiguous => "batch.mesh_contiguous",
            Counter::DispatchCommands => "batch.dispatch_commands",
            Counter::QueueSubmits => "batch.queue_submits",
            Counter::QueueBuffers => "batch.queue_buffers",
            Counter::QueueWaits => "batch.queue_waits",
            Counter::ComputeBehindUploads => "batch.compute_behind_uploads",
            Counter::PushWords => "batch.push_words",
            Counter::MeshTableNeighbors => "batch.mesh_table_neighbors",
            Counter::MeshTableContiguous => "batch.mesh_table_contiguous",
            Counter::DepthCopiesDrawn => "depth_copies_drawn",
        }
    }
}

const _: () = {
    let mut i = 0;
    while i < Counter::COUNT {
        assert!(Counter::ALL[i] as usize == i);
        i += 1;
    }
};

/// What changed between two presents.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// Presents so far, this one included.
    pub present: u64,
    /// Milliseconds since the previous snapshot.
    pub ms: f64,
    pub deltas: [u64; Counter::COUNT],
}

impl Snapshot {
    pub fn get(&self, c: Counter) -> u64 {
        self.deltas[c as usize]
    }
}

/// A set of counters and its last snapshot point.
pub struct Counters {
    counts: [AtomicU64; Counter::COUNT],
    last: Mutex<Last>,
}

struct Last {
    present: u64,
    counts: [u64; Counter::COUNT],
    at: Option<Instant>,
}

impl Counters {
    pub const fn new() -> Self {
        Counters {
            counts: [const { AtomicU64::new(0) }; Counter::COUNT],
            last: Mutex::new(Last { present: 0, counts: [0; Counter::COUNT], at: None }),
        }
    }

    #[inline]
    pub fn add(&self, c: Counter, n: u64) {
        self.counts[c as usize].fetch_add(n, Ordering::Relaxed);
    }

    /// The running total.
    pub fn total(&self, c: Counter) -> u64 {
        self.counts[c as usize].load(Ordering::Relaxed)
    }

    /// Takes the snapshot since the last one, at a present.
    pub fn snapshot(&self) -> Snapshot {
        self.take(true)
    }

    /// Takes the snapshot since the last one when no frame was presented for `stall` (the present count stays), or
    /// nothing.
    pub fn stalled(&self, stall: std::time::Duration) -> Option<Snapshot> {
        let last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        let quiet = last.at.is_some_and(|at| at.elapsed() >= stall);
        drop(last);
        quiet.then(|| self.take(false))
    }

    fn take(&self, present: bool) -> Snapshot {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let counts: [u64; Counter::COUNT] = std::array::from_fn(|i| self.counts[i].load(Ordering::Relaxed));
        let deltas = std::array::from_fn(|i| counts[i].wrapping_sub(last.counts[i]));
        let ms = last.at.map_or(0.0, |at| (now - at).as_secs_f64() * 1e3);
        last.present += u64::from(present);
        last.counts = counts;
        last.at = Some(now);
        Snapshot { present: last.present, ms, deltas }
    }
}

impl Default for Counters {
    fn default() -> Self {
        Self::new()
    }
}

/// The layer's counters.
pub static COUNTERS: Counters = Counters::new();

/// Counts one.
#[inline]
pub fn bump(c: Counter) {
    COUNTERS.add(c, 1);
}

/// Counts `n`.
#[inline]
pub fn add(c: Counter, n: u64) {
    COUNTERS.add(c, n);
}

/// Takes over what `lgx_vk` counted since the last time.
fn take_barriers() {
    for (c, n) in [Counter::GlobalBarriers, Counter::ReadBarriers, Counter::NamedBarriers].into_iter().zip(&lgx_vk::submit::BARRIERS) {
        add(c, n.swap(0, Ordering::Relaxed));
    }
}

/// Writes snapshots as TSV rows under a header line.
pub struct Tsv<W: Write> {
    out: W,
    line: String,
}

impl<W: Write> Tsv<W> {
    pub fn new(mut out: W) -> io::Result<Self> {
        let mut header = String::from("present\tms");
        for c in Counter::ALL {
            header.push('\t');
            header.push_str(c.name());
        }
        writeln!(out, "{header}")?;
        Ok(Tsv { out, line: String::new() })
    }

    pub fn row(&mut self, s: &Snapshot) -> io::Result<()> {
        self.line.clear();
        let _ = write!(self.line, "{}\t{:.3}", s.present, s.ms);
        for d in s.deltas {
            let _ = write!(self.line, "\t{d}");
        }
        writeln!(self.out, "{}", self.line)
    }

    pub fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }

    pub fn into_inner(self) -> W {
        self.out
    }
}

/// The switch `lgx.counters`: `LGX_COUNTERS=<file>[|<presents>]` writes every counter to `<file>` as TSV, a row
/// per `<presents>` presents (60 when not given), from the first present on.
pub const COUNTERS_VAR: &str = "LGX_COUNTERS";
const EVERY_DEFAULT: u64 = 60;

/// The file and the row length of `lgx.counters` from its value.
pub fn parse_switch(value: &str) -> Option<(std::path::PathBuf, u64)> {
    let (path, every) = match value.rsplit_once('|') {
        Some((p, n)) => (p, n.trim().parse().ok().filter(|&n| n > 0)?),
        None => (value, EVERY_DEFAULT),
    };
    (!path.trim().is_empty()).then(|| (std::path::PathBuf::from(path.trim()), every))
}

/// A row being summed over `every` presents.
struct Rows {
    tsv: Tsv<BufWriter<File>>,
    every: u64,
    sum: Snapshot,
}

/// The run's TSV file, once opened; `Some(None)` when `lgx.counters` was looked at and is off.
static TSV: Mutex<Option<Option<Rows>>> = Mutex::new(None);

/// Writes a row per `every` presents to `path` from now on.
pub fn write_tsv(path: &Path, every: u64) -> io::Result<()> {
    let tsv = Tsv::new(BufWriter::new(File::create(path)?))?;
    let sum = Snapshot { present: 0, ms: 0.0, deltas: [0; Counter::COUNT] };
    *TSV.lock().unwrap_or_else(|e| e.into_inner()) = Some(Some(Rows { tsv, every: every.max(1), sum }));
    Ok(())
}

fn tsv_from_env() -> Option<Rows> {
    let value = std::env::var(COUNTERS_VAR).ok()?;
    let Some((path, every)) = parse_switch(&value) else {
        tracing::warn!("lgx: {COUNTERS_VAR}={value:?} is not <file>[|<presents>]");
        return None;
    };
    let tsv = Tsv::new(BufWriter::new(File::create(&path).ok()?)).ok()?;
    tracing::info!(path = %path.display(), every, "lgx: counters TSV");
    Some(Rows { tsv, every, sum: Snapshot { present: 0, ms: 0.0, deltas: [0; Counter::COUNT] } })
}

impl Rows {
    /// Adds a present's snapshot; writes the row when `every` presents are in it.
    fn add(&mut self, s: &Snapshot) -> io::Result<()> {
        self.sum.present = s.present;
        self.sum.ms += s.ms;
        for (a, d) in self.sum.deltas.iter_mut().zip(s.deltas) {
            *a += d;
        }
        if !s.present.is_multiple_of(self.every) {
            return Ok(());
        }
        self.tsv.row(&self.sum)?;
        self.sum.ms = 0.0;
        self.sum.deltas = [0; Counter::COUNT];
        // (Each row at once: a run is ended from outside.)
        self.tsv.flush()
    }

    /// Adds a stall's snapshot and writes the row at once, flushed.
    fn stalled(&mut self, s: &Snapshot) -> io::Result<()> {
        self.sum.present = s.present;
        self.sum.ms += s.ms;
        for (a, d) in self.sum.deltas.iter_mut().zip(s.deltas) {
            *a += d;
        }
        self.tsv.row(&self.sum)?;
        self.sum.ms = 0.0;
        self.sum.deltas = [0; Counter::COUNT];
        self.tsv.flush()
    }
}

/// No frame was presented for `stall`: what was counted since the last row goes to the TSV file as a row now, its
/// present number repeated, and the file is flushed (a stall may end the run).
pub fn stall_row(stall: std::time::Duration) {
    let mut tsv = TSV.lock().unwrap_or_else(|e| e.into_inner());
    let Some(Some(rows)) = tsv.as_mut() else { return };
    take_barriers();
    let Some(s) = COUNTERS.stalled(stall) else { return };
    if let Err(e) = rows.stalled(&s) {
        tracing::warn!("lgx: counters TSV: {e}; stopped");
        *tsv = Some(None);
    }
}

/// Flushes the run's TSV file (at the end of a run).
pub fn finish() {
    if let Some(Some(rows)) = TSV.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
        && let Err(e) = rows.tsv.flush()
    {
        tracing::warn!("lgx: counters TSV: {e}");
    }
}

/// The overlay panel's feed: called with each present's snapshot.
static ON_SNAPSHOT: OnceLock<fn(&Snapshot)> = OnceLock::new();

/// Sets the overlay feed. Only the first call counts.
pub fn on_snapshot(feed: fn(&Snapshot)) {
    let _ = ON_SNAPSHOT.set(feed);
}

/// At each present: the snapshot, to the overlay and the TSV file.
pub fn present() -> Snapshot {
    take_barriers();
    let s = COUNTERS.snapshot();
    if let Some(feed) = ON_SNAPSHOT.get() {
        feed(&s);
    }
    let mut tsv = TSV.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(rows) = tsv.get_or_insert_with(tsv_from_env).as_mut()
        && let Err(e) = rows.add(&s)
    {
        tracing::warn!("lgx: counters TSV: {e}; stopped");
        *tsv = Some(None);
    }
    drop(tsv);
    crate::rec::pass::sample_barriers(s.present);
    crate::capture::present(s.present);
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn snapshots_are_deltas() {
        let c = Counters::new();
        c.add(Counter::Draws, 3);
        c.add(Counter::HostCalls, 7);
        let a = c.snapshot();
        assert_eq!((a.present, a.get(Counter::Draws), a.get(Counter::HostCalls)), (1, 3, 7));
        c.add(Counter::Draws, 2);
        let b = c.snapshot();
        assert_eq!((b.present, b.get(Counter::Draws), b.get(Counter::HostCalls)), (2, 2, 0));
        assert_eq!(c.total(Counter::Draws), 5);
    }

    /// A stall's snapshot comes only after the quiet time, and keeps the present count.
    #[test]
    fn a_stall_snapshot_keeps_the_present_count() {
        let c = Counters::new();
        assert_eq!(c.stalled(Duration::ZERO), None, "nothing before the first present");
        c.snapshot();
        c.add(Counter::Draws, 4);
        assert_eq!(c.stalled(Duration::from_secs(60)), None, "not quiet long enough");
        let s = c.stalled(Duration::ZERO).expect("quiet");
        assert_eq!((s.present, s.get(Counter::Draws)), (1, 4));
        assert_eq!(c.snapshot().present, 2);
    }

    #[test]
    fn counts_from_many_threads() {
        static C: Counters = Counters::new();
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| (0..1000).for_each(|_| C.add(Counter::Dispatches, 1)));
            }
        });
        assert_eq!(C.snapshot().get(Counter::Dispatches), 8000);
    }

    #[test]
    fn the_counters_switch_names_a_file_and_a_row_length() {
        assert_eq!(parse_switch("C:/run/c.tsv"), Some(("C:/run/c.tsv".into(), 60)));
        assert_eq!(parse_switch("C:/run/c.tsv|10"), Some(("C:/run/c.tsv".into(), 10)));
        assert_eq!(parse_switch("C:/run/c.tsv|0"), None);
        assert_eq!(parse_switch(""), None);
    }

    #[test]
    fn rows_sum_every_n_presents() {
        let dir = crate::pso::testdir::TestDir::new("counters-rows");
        let path = dir.path().join("c.tsv");
        let c = Counters::new();
        let tsv = Tsv::new(BufWriter::new(File::create(&path).unwrap())).unwrap();
        let mut rows = Rows { tsv, every: 3, sum: Snapshot { present: 0, ms: 0.0, deltas: [0; Counter::COUNT] } };
        for _ in 0..7 {
            c.add(Counter::Draws, 2);
            rows.add(&c.snapshot()).unwrap();
        }
        rows.tsv.flush().unwrap();
        drop(rows);
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        let draws = |l: &str| l.split('\t').nth(2 + Counter::Draws as usize).unwrap().to_string();
        assert_eq!((lines[1].split('\t').next().unwrap(), draws(lines[1]).as_str()), ("3", "6"));
        assert_eq!((lines[2].split('\t').next().unwrap(), draws(lines[2]).as_str()), ("6", "6"));
    }

    #[test]
    fn tsv_has_a_header_and_a_row_per_snapshot() {
        let c = Counters::new();
        let mut tsv = Tsv::new(Vec::new()).unwrap();
        c.add(Counter::Submissions, 4);
        tsv.row(&c.snapshot()).unwrap();
        tsv.row(&c.snapshot()).unwrap();
        let text = String::from_utf8(tsv.into_inner()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        let header: Vec<&str> = lines[0].split('\t').collect();
        assert_eq!(header.len(), 2 + Counter::COUNT);
        assert_eq!(header[2 + Counter::Submissions as usize], "submissions");
        let row: Vec<&str> = lines[1].split('\t').collect();
        assert_eq!(row[0], "1");
        assert_eq!(row[2 + Counter::Submissions as usize], "4");
        assert!(lines[2].split('\t').skip(2).all(|v| v == "0"));
    }
}

pub(crate) fn batch_stats() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on("LGX_BATCH_STATS"))
}
