//! `LARP_MESH_EMPTY=1`, a measurement: how many of the batched mesh executions had no group to draw, by the title's render phase.
//!
//! The card culls every group of a hidden object, and the call has been recorded by then. Without mesh shaders each such call
//! is a compute pass and a draw of ours. How many there are only the card knows: behind a batch's clamps a pass of ours is
//! executed with each record's own arguments, and its first group counts one. So what is counted is what has a group. It goes
//! with the list's other counts ([`crate::host::HostList::budget`]), and the phase and the number of executions with it.
//!
//! Executions outside batches are not counted. A list with batches of two phases is counted as mixed.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::s;

use crate::host::HostList;
use crate::indirect::{BATCH_DISPATCH_WORDS_AT, BUDGET_WORDS, Clamped};

/// The card's word of a list's counts: executions with a group.
const WITH_GROUPS: usize = 22;
/// Behind the card's words in a list's place in mapped memory, which only the processor writes: the phase (one more than its
/// number) and the executions.
const PHASE: usize = BUDGET_WORDS;
const EXECUTIONS: usize = BUDGET_WORDS + 1;
const _: () = assert!(WITH_GROUPS < BUDGET_WORDS && (EXECUTIONS as u64 + 1) * 4 <= crate::budgets::PLACE);

/// Phases by number, then none, then mixed.
const OUTSIDE: usize = 256;
const MIXED: usize = 257;
/// By phase: executions, and those with a group.
static COUNTS: [[AtomicU64; 2]; 258] = [const { [const { AtomicU64::new(0) }; 2] }; 258];

pub fn on() -> bool {
    #[cfg(test)]
    if FOR_TEST.load(Relaxed) {
        return true;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on_or("LARP_MESH_EMPTY", false))
}
#[cfg(test)]
pub(crate) static FOR_TEST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

const SOURCE: &str = "
RWByteAddressBuffer budget : register(u0); // reach: 92
[numthreads(1, 1, 1)]
void main(uint3 group : SV_GroupID) {
    if (all(group == 0)) budget.InterlockedAdd(22 * 4, 1);
}
";

struct Count {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Count {}
// SAFETY: as above.
unsafe impl Sync for Count {}

fn make() -> windows::core::Result<Count> {
    let device = &crate::host::host().ok_or_else(windows::core::Error::empty)?.device;
    let (source, mut code) = (SOURCE, None);
    // SAFETY: the source lives through the call; the out pointer is ours.
    unsafe { D3DCompile(source.as_ptr().cast(), source.len(), s!("meshempty"), None, None, s!("main"), s!("cs_5_1"), 0, 0, &mut code, None) }?;
    let code = code.ok_or_else(windows::core::Error::empty)?;
    #[cfg(any(test, feature = "diagnostics"))]
    // SAFETY: the blob's own bytes.
    crate::rootbounds::compiled(source, "main", "cs_5_1", unsafe {
        std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize())
    });
    let root = crate::host::root_signature_from_params(device, &[crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0)])?;
    // SAFETY: the description points at the blob and the root signature, which outlive the call.
    let pso = unsafe {
        device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.GetBufferPointer(), BytecodeLength: code.GetBufferSize() },
            ..Default::default()
        })
    }?;
    Ok(Count { root, pso })
}

/// Counts a batch whose clamps wrote `args`, once those may be executed and before its passes, which set all they need.
/// `again`: what had no room has its arguments in the second set.
pub(crate) fn batch(list: &HostList, args: &[Option<Clamped>], again: bool) {
    static COUNT: OnceLock<Option<Count>> = OnceLock::new();
    let count = COUNT.get_or_init(|| make().inspect_err(|e| tracing::error!(%e, "mesh records: empty executions are not counted (LARP_MESH_EMPTY)")).ok());
    let (Some(count), Some(signature), Some(budget)) = (count, crate::meshrecords::plain_signature(false), list.budget()) else { return };
    let l = &list.list();
    let mut executions = 0;
    // SAFETY: an open list; our own pipeline and root signature, which live as long as the process; the arguments are the
    // list's scratch, and its counts live as long as it does.
    unsafe {
        l.SetComputeRootSignature(&count.root);
        l.SetPipelineState(&count.pso);
        l.SetComputeRootUnorderedAccessView(0, budget);
        for (res, at, second) in args.iter().flatten() {
            executions += 1;
            for at in std::iter::once(*at).chain(again.then_some(*second)) {
                l.ExecuteIndirect(&signature, 1, &**res, at + BATCH_DISPATCH_WORDS_AT, None, 0);
            }
        }
    }
    list.note_mesh_batch(crate::phases::here().map_or(OUTSIDE, usize::from) as u32, executions);
}

/// A batch of `executions` in phase `phase` is in the list whose words are at `words`: told as the list is submitted, behind
/// the taking of its last run's counts.
///
/// # Safety
/// `words` is a list's place in mapped memory, and the list's own.
pub(crate) unsafe fn note(words: *mut u32, phase: u32, executions: u32) {
    // SAFETY: the caller's promise.
    unsafe {
        let (was, now) = (words.add(PHASE).read_volatile(), phase + 1);
        words.add(PHASE).write_volatile(if was == 0 || was == now { now } else { MIXED as u32 + 1 });
        words.add(EXECUTIONS).write_volatile(words.add(EXECUTIONS).read_volatile() + executions);
    }
}

/// Takes what a list's last run counted, before the card's words are set to 0.
///
/// # Safety
/// As [`note`]; the run is over.
pub(crate) unsafe fn take(words: *mut u32) {
    // SAFETY: the caller's promise.
    let [phase, executions, with] = unsafe { [PHASE, EXECUTIONS, WITH_GROUPS].map(|k| words.add(k).read_volatile()) };
    // SAFETY: as above.
    unsafe { words.add(PHASE).write_volatile(0) };
    // SAFETY: as above.
    unsafe { words.add(EXECUTIONS).write_volatile(0) };
    if let Some(of) = (phase as usize).checked_sub(1).and_then(|p| COUNTS.get(p)) {
        of[0].fetch_add(executions.into(), Relaxed);
        of[1].fetch_add(with.into(), Relaxed);
    }
}

/// The counts since the last call: phase, executions, those with a group.
pub(crate) fn taken() -> Vec<(usize, u64, u64)> {
    let all = COUNTS.iter().enumerate().map(|(p, c)| (p, c[0].swap(0, Relaxed), c[1].swap(0, Relaxed)));
    all.filter(|c| c.1 != 0).collect()
}

fn line(mut by: Vec<(usize, u64, u64)>, frames: f64, name: impl Fn(u32) -> String) -> String {
    let empty = |c: &(usize, u64, u64)| c.1.saturating_sub(c.2);
    let part = |all: u64, empty: u64| format!("{:.1} of {:.1} ({:.0} %)", empty as f64 / frames, all as f64 / frames, empty as f64 * 100.0 / all.max(1) as f64);
    let all = part(by.iter().map(|c| c.1).sum(), by.iter().map(empty).sum());
    by.sort_by_key(|c| (std::cmp::Reverse(empty(c)), c.0));
    let named = |p: usize| match p {
        OUTSIDE => "no phase".to_owned(),
        MIXED => "lists of more than one".to_owned(),
        _ => name(p as u32),
    };
    let by: Vec<String> = by.iter().map(|c| format!("{} {}", named(c.0), part(c.1, empty(c)))).collect();
    format!("{all}; {}", by.join(", "))
}

/// The line of a window of `frames` frames.
pub(crate) fn window(frames: f64) {
    if on() {
        tracing::info!("mesh records: executions in batches without a group, a frame (LARP_MESH_EMPTY): {}", line(taken(), frames.max(1.0), crate::phases::name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lists_batches_are_one_phases_or_mixed_and_taken_once() {
        let mut words = [0u32; 64];
        let at = words.as_mut_ptr();
        // (Phases no other test records in.)
        // SAFETY: the 64 words, this thread's.
        unsafe {
            note(at, 200, 5);
            note(at, 200, 2);
            at.add(WITH_GROUPS).write(3);
            take(at);
            at.add(WITH_GROUPS).write(0);
            take(at);
            assert_eq!(COUNTS[200].each_ref().map(|c| c.swap(0, Relaxed)), [7, 3]);
            note(at, 201, 1);
            note(at, 202, 1);
            assert_eq!(at.add(PHASE).read(), MIXED as u32 + 1);
        }
    }

    #[test]
    fn the_phase_with_most_empty_ones_comes_first() {
        let said = line(vec![(24, 100, 90), (25, 200, 100), (OUTSIDE, 2, 2)], 2.0, |p| format!("phase {p}"));
        assert_eq!(said, "55.0 of 151.0 (36 %); phase 25 50.0 of 100.0 (50 %), phase 24 5.0 of 50.0 (10 %), no phase 0.0 of 1.0 (0 %)");
    }
}
