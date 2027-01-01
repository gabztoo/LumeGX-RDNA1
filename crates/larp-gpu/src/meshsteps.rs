//! `LARP_MESH_STEPS=1` (a diagnostic switch, nothing changes in what the layer does): where the
//! mesh records' batching ([`crate::draw`]'s `State::defer_mesh` and `State::flush_mesh`) spends
//! its time, by step; what it allocates, clones and re-issues per item; how big the batches are
//! and why they end; and how often an item's arguments are those of the item before.
//!
//! The clock is `rdtsc`. A thread enters a context (the defer or the flush) and marks the end of
//! each step with [`lap`]: the ticks since the last mark, less what one `rdtsc` costs, go to that
//! step, and the clock is read again after the bookkeeping, so neither the bookkeeping nor the
//! comparisons made for the counters (which end with [`skip`]) are in any step. The steps of one
//! context follow each other without a gap: their sum is the time of the defer, or of the flush.
//! Counters live in thread-local sums handed over to the global ones every [`FLUSH`] contexts.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

const FLUSH: u32 = 256;

macro_rules! names {
    ($ty:ident, $all:ident, $n:ident, $($id:ident = $name:expr),* $(,)?) => {
        #[derive(Clone, Copy, PartialEq, Eq)]
        #[repr(usize)]
        #[allow(non_camel_case_types, dead_code)]
        pub(crate) enum $ty { $($id),* }
        const $n: usize = [$($ty::$id),*].len();
        const $all: [&str; $n] = [$($name),*];
    };
}

names! { Step, STEP_NAMES, NS,
    D_CHECKS = "defer: heaps test, records_param, records(), per_part, indices()",
    D_BIND = "defer: bind_mesh_records (both pipelines, inputs, targets)",
    D_NOTE = "defer: note_program",
    D_HAD_C = "defer: clone compute Vec<Had>",
    D_HAD_G = "defer: clone graphics Vec<Had>",
    D_COM = "defer: COM clones (pso/root x2, src, count), records_param, group_base",
    D_KEEP = "defer: list.keep x4-6",
    D_PUSH = "defer: push, heaps copy, set_topology, batch full test",
    F_PRE = "flush: take items, records(), cardzones",
    F_BARRIER0 = "flush: before_batch barrier",
    F_A_VALIDATE = "flush, per item clamp: validate_layout (twice)",
    F_A_LOOKUP = "flush, per item clamp: clamp(), list.budget()",
    F_A_SLOT = "flush, per item clamp: indirect_slot (mutex, scratch buffer clone)",
    F_A_PREP = "flush, per item clamp: addresses (GetGPUVirtualAddress x2-3), constants",
    F_A_STATE = "flush, per item clamp: SetComputeRootSignature, SetPipelineState, UAV 4, UAV 5",
    F_A_CONSTS = "flush, per item clamp: Root32BitConstants, SRV 1, SRV 2, UAV 3",
    F_A_DISPATCH = "flush, per item clamp: Dispatch",
    F_A_TAIL = "flush, per item clamp: rest of the closure (collect)",
    F_WAIT = "flush: barriers::wait(ClampAfter)",
    C_SIG = "flush compute, per item: batch_signature (mutex, search)",
    C_ROOT = "flush compute, per item: SetComputeRootSignature (when it changed)",
    C_RA_SRV = "flush compute, per item: replay SetComputeRootShaderResourceView",
    C_RA_CBV = "flush compute, per item: replay SetComputeRootConstantBufferView",
    C_RA_UAV = "flush compute, per item: replay SetComputeRootUnorderedAccessView",
    C_RA_TABLE = "flush compute, per item: replay SetComputeRootDescriptorTable",
    C_RA_CONST = "flush compute, per item: replay SetComputeRoot32BitConstants",
    C_BASE = "flush compute, per item: group base SetComputeRoot32BitConstant (and replay loop's rest)",
    C_PSO = "flush compute, per item: SetPipelineState",
    C_EXEC = "flush compute, per item: ExecuteIndirect",
    F_AFTER = "flush: after_compute barrier",
    G_TOPO = "flush: IASetPrimitiveTopology",
    G_SIG = "flush draw, per item: batch_signature (mutex, search)",
    G_SCAN = "flush draw: check consecutive indirect draws (measurement only)",
    G_ROOT = "flush draw, per item: SetGraphicsRootSignature (when it changed)",
    G_RA_SRV = "flush draw, per item: replay SetGraphicsRootShaderResourceView",
    G_RA_CBV = "flush draw, per item: replay SetGraphicsRootConstantBufferView",
    G_RA_UAV = "flush draw, per item: replay SetGraphicsRootUnorderedAccessView",
    G_RA_TABLE = "flush draw, per item: replay SetGraphicsRootDescriptorTable",
    G_RA_CONST = "flush draw, per item: replay SetGraphicsRoot32BitConstants",
    G_PSO = "flush draw, per item: SetPipelineState (and replay loop's rest)",
    G_EXEC = "flush draw, per item: ExecuteIndirect",
    F_TAIL = "flush: batched(), Sent::begin x2, set_topology, ring reset",
    F_DROP = "flush: drop items and clamp results (COM releases, Vec frees)",
}

names! { Ctr, CTR_NAMES, NC,
    DEFERS = "items deferred",
    FLUSHES = "flushes with items",
    FLUSHED = "items flushed",
    NO_CLAMP = "items flushed without a clamp (dropped)",
    HAD_VEC = "Vec<Had> clones (an allocation each when not empty)",
    HAD_ELEMS = "Had elements cloned",
    HAD_KNOWN = "Had elements cloned with a known argument (kind != 0)",
    HAD_WORDS = "Had elements with words copied (a Vec<u32> allocation each)",
    HAD_BYTES = "bytes cloned (elements and constants)",
    SRC_UNKNOWN = "source word vectors in unknown arguments",
    SRC_UNKNOWN_BYTES = "source word bytes in unknown arguments",
    SRC_VIEWS = "source word vectors in views or tables",
    SRC_VIEW_BYTES = "source word bytes in views or tables",
    SRC_CONSTANTS = "source word vectors in active constants",
    SRC_CONSTANT_BYTES = "source word bytes in active constants",
    COM_CLONES = "COM clones in the item (AddRef, and a Release at its drop)",
    KEEP_BIND = "list.keep calls inside the bind",
    KEEP_BIND_DUP = "  of those, the object was in the set already",
    KEEP_OWN = "list.keep calls of defer_mesh itself",
    KEEP_OWN_DUP = "  of those, the object was in the set already",
    KEEP_FILTER = "list.keep calls the bind-head filter answered (LARP_BIND_HEAD=new)",
    KEEP_FLUSH = "list.keep calls in the flush",
    DEF_PARAMS_C = "defer: compute Had params known, with a previous item in the batch",
    DEF_SAME_C = "  of those, identical to the previous item's",
    DEF_PARAMS_G = "defer: graphics Had params known, with a previous item in the batch",
    DEF_SAME_G = "  of those, identical to the previous item's",
    DEF_PREV = "defer: items with a previous item in the batch",
    DEF_VEC_SAME_C = "defer: items whose compute Vec<Had> equals the previous item's",
    DEF_VEC_SAME_G = "defer: items whose graphics Vec<Had> equals the previous item's",
    DEF_ITEM_SAME = "defer: items equal to the previous in both vectors, both pipelines and roots",
    DEF_BYTES_SAME = "defer: bytes cloned whose Had equals the previous item's",
    ROOT_SET_C = "flush compute: SetComputeRootSignature issued",
    ROOT_KEEP_C = "flush compute: root signature same as the item before (not set)",
    ROOT_SET_G = "flush draw: SetGraphicsRootSignature issued",
    ROOT_KEEP_G = "flush draw: root signature same as the item before (not set)",
    SIG_SAME_C = "flush compute: command signature same as the previous item's",
    SIG_SAME_G = "flush draw: command signature same as the previous item's",
    PSO_SAME_C = "flush compute: pipeline same as the previous item's",
    PSO_SAME_G = "flush draw: pipeline same as the previous item's",
    GROUP_SAVED = "draw groups: potential ExecuteIndirect calls saved",
    GROUP_SINGLE = "draw groups: 1 record",
    GROUP_PAIR = "draw groups: 2 records",
    GROUP_SMALL = "draw groups: 3-4 records",
    GROUP_LONG = "draw groups: 5 or more records",
    GROUP_END = "draw groups: end of batch",
    GROUP_NOTE = "draw groups: individual diagnostic note",
    GROUP_HOLE = "draw groups: no following draw or clamp",
    GROUP_ROOT = "draw groups: root or command signature changed",
    GROUP_PSO = "draw groups: pipeline changed",
    GROUP_SLOT = "draw groups: nonconsecutive offsets or buffer changed",
    GROUP_LIMIT = "draw groups: alignment or capacity",
    GROUP_ARGS = "draw groups: different root arguments",
    BASE_SAME = "flush compute: group base (param, dword) same as the previous item's",
    CL_ITEMS = "clamp passes (one a flushed item)",
    CL_BUDGET_SAME = "clamp: budget address same as the pass before's",
    CL_ALLOC_SAME = "clamp: alloc address same as the pass before's",
    CL_SRC_SAME = "clamp: source address same as the pass before's",
    CL_COUNT_SAME = "clamp: count address same as the pass before's",
    CL_DST_SAME = "clamp: destination address same as the pass before's",
    CL_CONST_WORDS = "clamp: constants words (14 a pass)",
    CL_CONST_SAME = "  of those, same as the pass before's",
    CL_CONST_ALL = "clamp: passes whose 14 constants all equal the pass before's",
    RR_C_SRV = "replay compute SRV: args", RR_C_SRV_S = "  same as the previous item's",
    RR_C_CBV = "replay compute CBV: args", RR_C_CBV_S = "  same as the previous item's",
    RR_C_UAV = "replay compute UAV: args", RR_C_UAV_S = "  same as the previous item's",
    RR_C_TABLE = "replay compute table: args", RR_C_TABLE_S = "  same as the previous item's",
    RR_C_CONST = "replay compute constants: args", RR_C_CONST_S = "  same as the previous item's",
    RR_G_SRV = "replay draw SRV: args", RR_G_SRV_S = "  same as the previous item's",
    RR_G_CBV = "replay draw CBV: args", RR_G_CBV_S = "  same as the previous item's",
    RR_G_UAV = "replay draw UAV: args", RR_G_UAV_S = "  same as the previous item's",
    RR_G_TABLE = "replay draw table: args", RR_G_TABLE_S = "  same as the previous item's",
    RR_G_CONST = "replay draw constants: args", RR_G_CONST_S = "  same as the previous item's",
    R_UNKNOWN = "flush reason: unnamed caller",
    R_FULL = "flush reason: batch full",
    R_HEAPS = "flush reason: the title's heaps changed",
    R_NONBATCH = "flush reason: an indirect mesh execution not batched (max > 1, indexed)",
    R_OTHER_INDIRECT = "flush reason: another indirect execution",
    R_COMMAND = "flush reason: another command recorded (with_state_timed)",
    R_WAIT_CUT = "flush reason: a wait cuts the list",
    R_CLOSE = "flush reason: list close",
    R_DRAW = "flush reason: a draw",
    R_DISPATCH = "flush reason: a dispatch",
    R_TARGETS = "flush reason: render targets set",
    R_STATE_CHANGE = "flush reason: a viewport, scissor, blend, stencil or depth bounds change",
    R_DIRECT = "flush reason: a direct mesh dispatch that could not join",
    ORDER_CHANGES = "flush compute: times the program changes, in the order gathered",
    ORDER_PROGRAMS = "flush compute: programs, each once a batch (the changes if sorted)",
    // (These in a diagnostics build only.)
    CUT_BARRIER = "cuts: barrier calls of the title's that found a batch open",
    CUT_BARRIER_NOTHING = "  of those, calls that then recorded nothing",
    CUT_BARRIER_ITEMS = "  the items gathered at those",
    CUT_TARGETS = "cuts: render targets set while a batch was open",
    CUT_TARGETS_SAME = "  of those, the targets set already",
    CUT_TARGETS_ITEMS = "  the items gathered at those",
}

/// How often the compute half of a batch changes its program as it is, and if its items were sorted by it (the first one's
/// counted in both): `programs`, each item's in the order gathered.
pub(crate) fn program_changes(programs: &[usize]) -> (u64, u64) {
    let changes = programs.iter().enumerate().filter(|&(k, p)| k == 0 || programs[k - 1] != *p).count();
    let mut each = programs.to_vec();
    each.sort_unstable();
    each.dedup();
    (changes as u64, each.len() as u64)
}

#[cfg(test)]
#[test]
fn a_batch_sorted_by_program_changes_it_once_for_each() {
    assert_eq!(program_changes(&[]), (0, 0));
    assert_eq!(program_changes(&[5, 5, 5]), (1, 1));
    assert_eq!(program_changes(&[5, 7, 5, 7, 7, 9]), (5, 3));
}

/// Why a flush happens, as a [`Ctr`] of the `R_*` ones.
pub(crate) const REASONS: [Ctr; 13] = [
    Ctr::R_UNKNOWN,
    Ctr::R_FULL,
    Ctr::R_HEAPS,
    Ctr::R_NONBATCH,
    Ctr::R_OTHER_INDIRECT,
    Ctr::R_COMMAND,
    Ctr::R_WAIT_CUT,
    Ctr::R_CLOSE,
    Ctr::R_DRAW,
    Ctr::R_DISPATCH,
    Ctr::R_TARGETS,
    Ctr::R_STATE_CHANGE,
    Ctr::R_DIRECT,
];

const DCALLS: usize = 17;
const DCALL_NAMES: [&str; DCALLS] = [
    "DrawInstanced",
    "DrawIndexedInstanced",
    "Dispatch",
    "ExecuteIndirect",
    "SetPipelineState",
    "Set*RootSignature",
    "SetDescriptorHeaps",
    "Set*RootDescriptorTable",
    "Set*RootShaderResourceView",
    "Set*RootConstantBufferView",
    "Set*RootUnorderedAccessView",
    "Set*Root32BitConstants",
    "IASetVertexBuffers",
    "IASetIndexBuffer",
    "IASetPrimitiveTopology",
    "ResourceBarrier",
    "CopyDescriptorsSimple",
];

static STATE: AtomicU8 = AtomicU8::new(0);

struct Consts {
    own: u64,
    start_tsc: u64,
    start: Instant,
}

static CONSTS: OnceLock<Consts> = OnceLock::new();

#[inline(always)]
fn tsc() -> u64 {
    // SAFETY: reads the time-stamp counter.
    unsafe { core::arch::x86_64::_rdtsc() }
}

/// Whether `LARP_MESH_STEPS=1`.
#[inline(always)]
pub(crate) fn on() -> bool {
    match STATE.load(Relaxed) {
        2 => true,
        1 => false,
        _ => init(),
    }
}

#[cold]
fn init() -> bool {
    let asked = std::env::var("LARP_MESH_STEPS").is_ok_and(|v| v.trim() == "1");
    if asked {
        let mut own: Vec<u64> = (0..20_000)
            .map(|_| {
                let a = tsc();
                let b = tsc();
                b - a
            })
            .collect();
        own.sort_unstable();
        let own = own[own.len() / 2];
        let _ = CONSTS.set(Consts { own, start_tsc: tsc(), start: Instant::now() });
        tracing::info!(own_ticks = own, "mesh steps (LARP_MESH_STEPS): rdtsc timer calibrated");
        STATE.store(2, Relaxed);
    } else {
        STATE.store(1, Relaxed);
    }
    asked
}

#[derive(Clone)]
struct Acc {
    t: [u64; NS],
    c: [u64; NS],
    n: [u64; NC],
    /// D3D12 calls counted by `drawcalls::timed` inside the defer (0) and the flush (1).
    dc: [[u64; DCALLS]; 2],
}

impl Default for Acc {
    fn default() -> Self {
        Acc { t: [0; NS], c: [0; NS], n: [0; NC], dc: [[0; DCALLS]; 2] }
    }
}

impl Acc {
    fn add(&mut self, o: &Acc) {
        for i in 0..NS {
            self.t[i] += o.t[i];
            self.c[i] += o.c[i];
        }
        for i in 0..NC {
            self.n[i] += o.n[i];
        }
        for k in 0..2 {
            for i in 0..DCALLS {
                self.dc[k][i] += o.dc[k][i];
            }
        }
    }
}

#[derive(Default)]
struct Global {
    acc: Acc,
    sizes: Vec<u32>,
}

static GLOBAL: Mutex<Option<Global>> = Mutex::new(None);

#[derive(Default)]
struct Thr {
    ctx: u8,
    phase: u8,
    last: u64,
    reason: usize,
    acc: Acc,
    sizes: Vec<u32>,
    since: u32,
    /// The clamp pass before's addresses and constants.
    prev_clamp: Option<[u64; 5]>,
    prev_words: [u32; 15],
}

thread_local! {
    static TLS: RefCell<Thr> = RefCell::new(Thr::default());
}

/// A context (the defer is 1, the flush 2) left on drop.
pub(crate) struct Ctx(bool);

/// Enters context `ctx`; the steps' clock starts now.
#[inline(always)]
pub(crate) fn enter(ctx: u8) -> Ctx {
    if !on() {
        return Ctx(false);
    }
    TLS.with(|t| {
        let mut t = t.borrow_mut();
        t.ctx = ctx;
        t.phase = 0;
        t.last = tsc();
    });
    Ctx(true)
}

impl Drop for Ctx {
    fn drop(&mut self) {
        if !self.0 {
            return;
        }
        TLS.with(|t| {
            let mut t = t.borrow_mut();
            t.ctx = 0;
            t.since += 1;
            if t.since >= FLUSH {
                handover(&mut t);
            }
        });
    }
}

fn handover(t: &mut Thr) {
    t.since = 0;
    let acc = std::mem::take(&mut t.acc);
    let sizes = std::mem::take(&mut t.sizes);
    let mut g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let g = g.get_or_insert_with(Global::default);
    g.acc.add(&acc);
    g.sizes.extend(sizes);
}

/// Ends `step`: the ticks since the last mark, less one `rdtsc`'s own, are its.
#[inline(always)]
pub(crate) fn lap(step: Step) {
    if !on() {
        return;
    }
    TLS.with(|t| {
        let mut t = t.borrow_mut();
        if t.ctx == 0 {
            return;
        }
        let now = tsc();
        let own = CONSTS.get().map_or(0, |c| c.own);
        t.acc.t[step as usize] += now.wrapping_sub(t.last).saturating_sub(own);
        t.acc.c[step as usize] += 1;
        t.last = tsc();
    });
}

/// What was done since the last mark is no step's (counters' comparisons).
#[inline(always)]
pub(crate) fn skip() {
    if !on() {
        return;
    }
    TLS.with(|t| {
        let mut t = t.borrow_mut();
        if t.ctx != 0 {
            t.last = tsc();
        }
    });
}

/// Whether a context is open on this thread.
#[inline(always)]
pub(crate) fn active() -> bool {
    on() && TLS.with(|t| t.borrow().ctx != 0)
}

/// The context open on this thread (0 for none).
#[inline(always)]
pub(crate) fn ctx() -> u8 {
    if !on() {
        return 0;
    }
    TLS.with(|t| t.borrow().ctx)
}

/// Adds `n` to counter `c`.
#[inline(always)]
pub(crate) fn add(c: Ctr, n: u64) {
    if !on() {
        return;
    }
    TLS.with(|t| t.borrow_mut().acc.n[c as usize] += n);
}

/// With step timing on, only measure spans. Keep all original calls.
pub(crate) fn draw_span(count: u32, stop: Ctr) {
    let size = match count {
        1 => Ctr::GROUP_SINGLE,
        2 => Ctr::GROUP_PAIR,
        3..=4 => Ctr::GROUP_SMALL,
        _ => Ctr::GROUP_LONG,
    };
    add(size, 1);
    add(stop, 1);
    add(Ctr::GROUP_SAVED, u64::from(count - 1));
}

/// Sets the phase of the defer: 0 the bind and what precedes it, 1 `defer_mesh`'s own keeps.
pub(crate) fn phase(p: u8) {
    if on() {
        TLS.with(|t| t.borrow_mut().phase = p);
    }
}

/// A `HostList::keep` ran: `filter` the bind-head filter answered, `dup` the object was in the set.
pub(crate) fn keep(filter: bool, dup: bool) {
    if !on() {
        return;
    }
    TLS.with(|t| {
        let mut t = t.borrow_mut();
        let (n, d) = match (t.ctx, t.phase) {
            (1, 0) => (Ctr::KEEP_BIND, Some(Ctr::KEEP_BIND_DUP)),
            (1, _) => (Ctr::KEEP_OWN, Some(Ctr::KEEP_OWN_DUP)),
            (2, _) => (Ctr::KEEP_FLUSH, None),
            _ => return,
        };
        t.acc.n[n as usize] += 1;
        if filter {
            t.acc.n[Ctr::KEEP_FILTER as usize] += 1;
        }
        if let (true, Some(d)) = (dup || filter, d) {
            t.acc.n[d as usize] += 1;
        }
    });
}

/// A D3D12 call of `drawcalls::Call` number `call` was made.
pub(crate) fn dcall(call: usize) {
    if !on() {
        return;
    }
    TLS.with(|t| {
        let mut t = t.borrow_mut();
        let k = match t.ctx {
            1 => 0,
            2 => 1,
            _ => return,
        };
        t.acc.dc[k][call] += 1;
    });
}

/// The reason the next flush has (a `Ctr::R_*`).
pub(crate) fn reason(why: Ctr) {
    if on() {
        TLS.with(|t| t.borrow_mut().reason = why as usize);
    }
}

/// The reason set for this flush, reset.
pub(crate) fn take_reason() -> Ctr {
    if !on() {
        return Ctr::R_UNKNOWN;
    }
    let r = TLS.with(|t| std::mem::take(&mut t.borrow_mut().reason));
    *REASONS.iter().find(|c| **c as usize == r).unwrap_or(&Ctr::R_UNKNOWN)
}

/// A flush of `items` items for `why`.
pub(crate) fn flush_begin(why: Ctr, items: usize) {
    if !on() {
        return;
    }
    TLS.with(|t| {
        let mut t = t.borrow_mut();
        t.acc.n[Ctr::FLUSHES as usize] += 1;
        t.acc.n[Ctr::FLUSHED as usize] += items as u64;
        t.acc.n[why as usize] += 1;
        t.sizes.push(items as u32);
        t.prev_clamp = None;
    });
}

/// One clamp pass (`crate::indirect`): its addresses (budget, alloc, source, count, destination) and constants,
/// against the pass before's in this flush.
pub(crate) fn clamp_pass(addresses: [u64; 5], words: &[u32]) {
    if !on() {
        return;
    }
    TLS.with(|t| {
        let mut t = t.borrow_mut();
        if t.ctx != 2 {
            return;
        }
        t.acc.n[Ctr::CL_ITEMS as usize] += 1;
        if let Some(prev) = t.prev_clamp {
            for (i, c) in [Ctr::CL_BUDGET_SAME, Ctr::CL_ALLOC_SAME, Ctr::CL_SRC_SAME, Ctr::CL_COUNT_SAME, Ctr::CL_DST_SAME].into_iter().enumerate() {
                if prev[i] == addresses[i] {
                    t.acc.n[c as usize] += 1;
                }
            }
            let mut all = true;
            for (i, w) in words.iter().enumerate().take(15) {
                t.acc.n[Ctr::CL_CONST_WORDS as usize] += 1;
                if t.prev_words[i] == *w {
                    t.acc.n[Ctr::CL_CONST_SAME as usize] += 1;
                } else {
                    all = false;
                }
            }
            if all {
                t.acc.n[Ctr::CL_CONST_ALL as usize] += 1;
            }
        }
        t.prev_clamp = Some(addresses);
        for (i, w) in words.iter().enumerate().take(15) {
            t.prev_words[i] = *w;
        }
        t.last = tsc();
    });
}

/// The frame report's lines (the layer's one-second window of `frames` frames).
pub(crate) fn report(frames: f64) {
    if !on() {
        return;
    }
    let Some(c) = CONSTS.get() else { return };
    let ns_per_tick = c.start.elapsed().as_nanos() as f64 / tsc().wrapping_sub(c.start_tsc).max(1) as f64;
    let (acc, mut sizes) = {
        let mut g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
        let Some(g) = g.as_mut() else { return };
        (std::mem::take(&mut g.acc), std::mem::take(&mut g.sizes))
    };
    let ms = |ticks: u64| ticks as f64 * ns_per_tick / 1e6 / frames;
    let each = |ticks: u64, n: u64| if n > 0 { ticks as f64 * ns_per_tick / n as f64 } else { 0.0 };
    let per = |n: u64| n as f64 / frames;
    let sum = |r: std::ops::Range<usize>| -> u64 { r.map(|i| acc.t[i]).sum() };
    let defer = sum(Step::D_CHECKS as usize..Step::F_PRE as usize);
    let scan = acc.t[Step::G_SCAN as usize];
    let flush = sum(Step::F_PRE as usize..NS) - scan;
    let draws = acc.c[Step::G_EXEC as usize];
    if draws != 0 {
        let saved = acc.n[Ctr::GROUP_SAVED as usize];
        tracing::info!(
            "mesh draw grouping sample: {:.2} calls/frame, {:.2} candidates/frame, scan {:.3} ms/frame, ExecuteIndirect {:.3} ms/frame",
            per(draws), per(saved), ms(scan), ms(acc.t[Step::G_EXEC as usize])
        );
    }
    tracing::info!(
        "mesh steps (LARP_MESH_STEPS): {:.0} items deferred a frame, {:.1} flushes a frame, defer {:.3} ms a frame, flush {:.3} ms a frame, both {:.3} ms a frame; timer: {:.2} ns an rdtsc",
        per(acc.n[Ctr::DEFERS as usize]),
        per(acc.n[Ctr::FLUSHES as usize]),
        ms(defer),
        ms(flush),
        ms(defer + flush),
        c.own as f64 * ns_per_tick
    );
    for i in 0..NS {
        if acc.c[i] > 0 {
            tracing::info!("mesh step [{}]: {:.0} calls a frame, {:.3} ms a frame, {:.0} ns each", STEP_NAMES[i], per(acc.c[i]), ms(acc.t[i]), each(acc.t[i], acc.c[i]));
        }
    }
    for i in 0..NC {
        if acc.n[i] > 0 {
            tracing::info!("mesh counter [{}]: {:.2} a frame, raw {}", CTR_NAMES[i], per(acc.n[i]), acc.n[i]);
        }
    }
    for (k, what) in ["defer (the bind)", "flush"].into_iter().enumerate() {
        let list: Vec<String> = (0..DCALLS).filter(|&i| acc.dc[k][i] > 0).map(|i| format!("{} {:.0}", DCALL_NAMES[i], per(acc.dc[k][i]))).collect();
        if !list.is_empty() {
            tracing::info!("mesh drawcalls in {} a frame: {}", what, list.join("; "));
        }
    }
    if !sizes.is_empty() {
        sizes.sort_unstable();
        let n = sizes.len();
        let mean = sizes.iter().map(|&s| f64::from(s)).sum::<f64>() / n as f64;
        tracing::info!(
            "mesh batch sizes: {} flushes, mean {:.2}, median {}, p90 {}, max {}",
            n,
            mean,
            sizes[n / 2],
            sizes[(n * 9 / 10).min(n - 1)],
            sizes[n - 1]
        );
    }
}
