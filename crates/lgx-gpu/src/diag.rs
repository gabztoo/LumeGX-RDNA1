//! Crumbs, the deadline watchdog and DRED names,
//! behind `lgx.crumbs` (`LGX_CRUMBS`); the deadline is `lgx.deadline_ms`
//! (`LGX_DEADLINE_MS`, default 1000, below the 2 s TDR).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_DRED_ENABLEMENT_FORCED_ON, D3D12GetDebugInterface, ID3D12DeviceRemovedExtendedDataSettings, ID3D12Fence,
    ID3D12Object,
};
use windows::core::HSTRING;

/// The switches' environment names.
pub const CRUMBS: &str = "LGX_CRUMBS";
pub const DEADLINE_MS: &str = "LGX_DEADLINE_MS";
pub const DEFAULT_DEADLINE: Duration = Duration::from_millis(1000);

/// Whether crumbs, the watchdog and DRED names are on (read once).
pub fn crumbs_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(CRUMBS))
}

/// The watchdog's deadline (read once).
pub fn deadline() -> Duration {
    static AT: OnceLock<Duration> = OnceLock::new();
    *AT.get_or_init(|| parse_deadline(std::env::var(DEADLINE_MS).ok().as_deref()))
}

fn parse_deadline(value: Option<&str>) -> Duration {
    match value.map(str::trim) {
        None | Some("") => DEFAULT_DEADLINE,
        Some(v) => match v.parse::<u64>() {
            Ok(ms) if ms > 0 => Duration::from_millis(ms),
            _ => {
                tracing::warn!("lgx: {DEADLINE_MS}={v:?} is not a positive number of ms; 1000");
                DEFAULT_DEADLINE
            }
        },
    }
}

/// The last `N` calls of one list: (call index, title slot), lock-free,
/// written by the list's recording thread, read by the report.
pub struct CrumbRing<const N: usize> {
    calls: AtomicU64,
    ring: [AtomicU64; N],
}

impl<const N: usize> CrumbRing<N> {
    pub const fn new() -> Self {
        CrumbRing { calls: AtomicU64::new(0), ring: [const { AtomicU64::new(0) }; N] }
    }

    /// One call at table slot `slot`.
    #[inline]
    pub fn push(&self, slot: u16) {
        let call = self.calls.fetch_add(1, Ordering::Relaxed);
        self.ring[call as usize % N].store(call << 16 | u64::from(slot), Ordering::Relaxed);
    }

    /// The calls made so far.
    pub fn calls(&self) -> u64 {
        self.calls.load(Ordering::Relaxed)
    }

    /// The last calls, oldest first, as (call index, slot).
    pub fn last(&self) -> Vec<(u64, u16)> {
        let calls = self.calls();
        let from = calls.saturating_sub(N as u64);
        (from..calls)
            .map(|c| self.ring[c as usize % N].load(Ordering::Relaxed))
            .map(|w| (w >> 16, w as u16))
            .collect()
    }
}

impl<const N: usize> Default for CrumbRing<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// Names the title gave objects, kept while crumbs are on (for DRED and
/// the watchdog's report).
static NAMES: Mutex<Option<HashMap<usize, String>>> = Mutex::new(None);

/// `SetName` on a title object.
pub fn named(object: usize, name: &str) {
    if crumbs_on() {
        let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
        names.get_or_insert_default().insert(object, name.to_owned());
    }
}

/// The name the title gave `object`.
pub fn name_of(object: usize) -> Option<String> {
    NAMES.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(&object).cloned()
}

/// The DRED names hook: names a host object (a list segment, a pipeline)
/// when crumbs are on.
pub fn dred_name(object: &ID3D12Object, name: &str) {
    if crumbs_on() {
        // SAFETY: plain call on a live object.
        let _ = unsafe { object.SetName(&HSTRING::from(name)) };
    }
}

/// Turns on DRED auto-breadcrumbs and page faults; the host calls it before
/// it makes its device, when crumbs are on.
pub fn enable_dred() -> bool {
    if !crumbs_on() {
        return false;
    }
    let mut settings: Option<ID3D12DeviceRemovedExtendedDataSettings> = None;
    // SAFETY: plain debug interface query.
    if unsafe { D3D12GetDebugInterface(&mut settings) }.is_err() {
        return false;
    }
    let Some(settings) = settings else { return false };
    // SAFETY: plain calls on a live settings object, before device creation.
    unsafe {
        settings.SetAutoBreadcrumbsEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
        settings.SetPageFaultEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
    }
    true
}

/// What the report adds: the crumbs of the lists in flight, the holds,
/// the last pipelines (set by the runtime parts that own them).
static ON_REPORT: OnceLock<fn() -> String> = OnceLock::new();

/// Sets what the watchdog's report adds. Only the first call counts.
pub fn on_report(extra: fn() -> String) {
    let _ = ON_REPORT.set(extra);
}

/// A submission past its deadline.
#[derive(Debug, Clone)]
pub struct Overdue {
    pub queue: u32,
    pub point: u64,
    pub completed: u64,
    pub age: Duration,
}

struct Pending {
    queue: u32,
    point: u64,
    at: Instant,
    fence: ID3D12Fence,
    reported: bool,
}

/// Watches host submissions: any not complete within the deadline is
/// reported once.
pub struct Watchdog {
    deadline: Duration,
    pending: Mutex<Vec<Pending>>,
    on_overdue: Box<dyn Fn(&Overdue) + Send + Sync>,
}

// SAFETY: D3D12 fences are free-threaded; the list is locked.
unsafe impl Send for Watchdog {}
// SAFETY: as above.
unsafe impl Sync for Watchdog {}

impl Watchdog {
    pub fn new(deadline: Duration, on_overdue: impl Fn(&Overdue) + Send + Sync + 'static) -> Self {
        Watchdog { deadline, pending: Mutex::new(Vec::new()), on_overdue: Box::new(on_overdue) }
    }

    /// The production watchdog: logs the report, then ends the run through
    /// the runtime's failure report before the driver resets the device.
    pub fn ending_the_run() -> Self {
        Self::new(deadline(), |o| {
            let extra = ON_REPORT.get().map(|f| f()).unwrap_or_default();
            let what = format!(
                "queue {} point {} not done after {} ms (completed {}){}{extra}",
                o.queue,
                o.point,
                o.age.as_millis(),
                o.completed,
                if extra.is_empty() { "" } else { "\n" },
            );
            tracing::error!("lgx: deadline: {what}");
            if let Some(fail) = lgx_gpu_common::registry::failure() {
                // (what a hung card ends the run with, DXGI_ERROR_DEVICE_HUNG)
                fail(&format!("lgx deadline: {what}"), 0x887A_0006);
            }
        })
    }

    /// Host queue `queue` signals `fence` to `point` at the end of a
    /// submission.
    pub fn submitted(&self, queue: u32, fence: &ID3D12Fence, point: u64) {
        let p = Pending { queue, point, at: Instant::now(), fence: fence.clone(), reported: false };
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).push(p);
    }

    /// Drops what completed and reports what is overdue (once each);
    /// returns the newly overdue.
    pub fn tick(&self) -> Vec<Overdue> {
        let now = Instant::now();
        let mut found = Vec::new();
        {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            pending.retain_mut(|p| {
                // SAFETY: plain query on a live fence.
                let completed = unsafe { p.fence.GetCompletedValue() };
                if completed >= p.point && completed != u64::MAX {
                    return false;
                }
                let age = now - p.at;
                if !p.reported && age >= self.deadline {
                    p.reported = true;
                    found.push(Overdue { queue: p.queue, point: p.point, completed, age });
                }
                true
            });
        }
        for o in &found {
            (self.on_overdue)(o);
        }
        found
    }

    /// Submissions not yet complete.
    pub fn pending(&self) -> usize {
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Ticks every `period` on its own thread while the watchdog lives.
    pub fn spawn(self: &Arc<Self>, period: Duration) -> std::io::Result<JoinHandle<()>> {
        let weak: Weak<Self> = Arc::downgrade(self);
        std::thread::Builder::new().name("lgx-watchdog".into()).spawn(move || {
            while let Some(w) = weak.upgrade() {
                w.tick();
                drop(w);
                std::thread::sleep(period);
            }
        })
    }
}

/// One address argument of a BVH builder call and where it lies: the OS allocation holding it (base, size) and
/// the title reservation's class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuilderArg {
    pub name: &'static str,
    pub address: u64,
    pub allocation: Option<(u64, u64)>,
    pub class: Option<crate::mem::Class>,
}

/// Addresses at or above this reach past what the BVH builder takes.
pub const BUILDER_LIMIT: u64 = 1 << 40;

/// Calls into the title's BVH builder so far.
static CALLS: AtomicU64 = AtomicU64::new(0);

/// Whether the builder hooks should walk a call's descriptors (geometries, post-build slots) for [`builder_call`]:
/// for its first 64 calls only; later calls pass the descriptors' own words.
pub fn builder_detail() -> bool {
    CALLS.load(Ordering::Relaxed) < 64
}

/// Says once where each top-level tree of the title's lies (the first 64 places).
pub fn top_level(result: u64, instances: u64, count: u32) {
    static SAID: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.len() < 64 && !said.contains(&result) {
        said.push(result);
        tracing::info!(address = format_args!("{result:#x}"), instances = format_args!("{instances:#x}"), count, "lgx bvh: a top-level tree");
    }
}

/// The OS allocation holding `va`: its base and the bytes from there to the end of `va`'s region.
fn allocation_of(va: u64) -> Option<(u64, u64)> {
    use windows::Win32::System::Memory::{MEM_FREE, MEMORY_BASIC_INFORMATION, VirtualQuery};
    let mut info = MEMORY_BASIC_INFORMATION::default();
    // SAFETY: a query into a local; any address may be asked.
    let got = unsafe { VirtualQuery(Some(va as *const _), &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
    (got != 0 && info.State != MEM_FREE).then(|| {
        let base = info.AllocationBase as u64;
        (base, info.BaseAddress as u64 + info.RegionSize as u64 - base)
    })
}

/// Follows the title's shipped trees (`LGX_TREE_LOG=1`): how often each is unpacked, and what else reaches its bytes after.
fn tree_log() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on("LGX_TREE_LOG"))
}

/// An unpacked tree: its bytes, how often it was unpacked, and the sums of its header and of the rest as RAM holds them
/// once the card is surely past the unpacking, with the time they were last looked at.
struct Unpacked {
    bytes: u64,
    times: u32,
    looked: Instant,
    sums: Option<[u64; 2]>,
}

static UNPACKED: Mutex<std::collections::BTreeMap<u64, Unpacked>> = Mutex::new(std::collections::BTreeMap::new());
/// Looks at unpacked trees that found them as before, and that found other bytes nobody told of.
static LOOKS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The sums of the 64 bytes at `at` and of the rest of `[at, at + len)`, if all of it can be read.
fn sums(at: u64, len: u64) -> Option<[u64; 2]> {
    let mut block = vec![0u8; 64 << 10];
    let (mut sums, mut done) = ([0u64; 2], 0);
    while done < len {
        let n = if done == 0 { 64 } else { (len - done).min(block.len() as u64) } as usize;
        if !crate::obj::resource::read_guarded(at + done, &mut block[..n]) {
            return None;
        }
        let sum = &mut sums[usize::from(done > 0)];
        for w in block[..n].chunks_exact(8) {
            *sum = (*sum ^ u64::from_le_bytes(w.try_into().unwrap())).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29);
        }
        done += n as u64;
    }
    Some(sums)
}

/// Looks at each unpacked tree again every few seconds: whether RAM still holds what the unpacking left there.
pub fn trees_checked() {
    const EVERY: Duration = Duration::from_secs(4);
    /// Bytes looked at in one call.
    const MOST: u64 = 32 << 20;
    if !tree_log() {
        return;
    }
    let mut trees = UNPACKED.lock().unwrap_or_else(|e| e.into_inner());
    let mut bytes = 0;
    for (at, t) in trees.iter_mut().filter(|(_, t)| t.bytes > 0 && t.looked.elapsed() >= EVERY) {
        let Some(now) = sums(*at, t.bytes) else { continue };
        if let Some(before) = t.sums {
            let same = before == now;
            let n = LOOKS[usize::from(!same)].fetch_add(1, Ordering::Relaxed);
            if !same && n < 200 {
                tracing::warn!(at = format_args!("{at:#x}"), bytes = t.bytes, times = t.times, header = before[0] != now[0], rest = before[1] != now[1], "lgx tree: written again, and nobody told of it");
            }
        }
        (t.sums, t.looked) = (Some(now), Instant::now());
        bytes += t.bytes;
        if bytes >= MOST {
            break;
        }
    }
    static SAID: Mutex<Option<Instant>> = Mutex::new(None);
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.is_none_or(|t| t.elapsed() >= Duration::from_secs(10)) {
        *said = Some(Instant::now());
        let [same, other] = [0, 1].map(|k| LOOKS[k].load(Ordering::Relaxed));
        tracing::info!(alive = trees.len(), mib = trees.values().map(|t| t.bytes).sum::<u64>() >> 20, looks_same = same, looks_other = other, "lgx tree: unpacked trees as RAM holds them");
    }
}

/// The chunk `[at, at + len)` was released or placed anew: what was unpacked there is gone.
pub fn tree_gone(at: u64, len: u64) {
    if !tree_log() {
        return;
    }
    let mut trees = UNPACKED.lock().unwrap_or_else(|e| e.into_inner());
    let gone: Vec<u64> = trees.range(at..at + len).map(|(t, _)| *t).collect();
    gone.iter().for_each(|t| _ = trees.remove(t));
}

/// The title asks for the tree at `source` to be unpacked at `at`. `head`: its first two words as the CPU sees them.
pub fn tree_unpacked(at: u64, source: u64, head: Option<[u32; 2]>) {
    if !tree_log() {
        return;
    }
    let bytes = head.map_or(0, |h| (u64::from(h[1]) + 1) * 64);
    let mut trees = UNPACKED.lock().unwrap_or_else(|e| e.into_inner());
    let t = trees.entry(at).or_insert(Unpacked { bytes, times: 0, looked: Instant::now(), sums: None });
    t.times += 1;
    (t.bytes, t.looked, t.sums) = (bytes, Instant::now(), None);
    tracing::info!(at = format_args!("{at:#x}"), source = format_args!("{source:#x}"), head = format_args!("{:#x}", head.map_or(0, |h| h[0])), bytes, times = t.times, moved = crate::mem::moved::holds(source), "lgx tree: unpack");
}

/// `how` reached `[at, at + len)`: said for every unpacked tree there.
pub fn tree_touched(at: u64, len: u64, how: &'static str) {
    if !tree_log() {
        return;
    }
    let trees = UNPACKED.lock().unwrap_or_else(|e| e.into_inner());
    for (t, Unpacked { bytes, times, .. }) in trees.range(..at + len).rev().take(64).filter(|(t, u)| **t + u.bytes > at) {
        tracing::info!(tree = format_args!("{t:#x}"), bytes, times, at = format_args!("{at:#x}"), len, how, "lgx tree: touched");
    }
}

/// a call into the title's BVH builder (`BuildRaytracingAccelerationStructure
/// Batched2X`, `Rehydrate...`) with its address arguments (result, scratch, vertex, index, transform, instance
/// descriptors; zeros are left out). Counts `bvh.calls`, and `bvh.above_40_bits` per address at or above 2^40;
/// names each argument's allocation and class, and logs it, for the first 64 calls and for the first 64 addresses
/// above 2^40 only: the builder runs on the title's frame jobs, and a query per argument of every call (thousands per
/// frame, each a walk of the address space) held a frame for seconds. The hook at the builder's import slots calls
/// this; it gives what it named.
pub fn builder_call(call: &str, args: &[(&'static str, u64)]) -> Vec<BuilderArg> {
    use crate::counters::{Counter, bump};
    static ABOVE_LOGGED: AtomicU64 = AtomicU64::new(0);
    bump(Counter::BvhCalls);
    let n = CALLS.fetch_add(1, Ordering::Relaxed);
    let mut out = Vec::new();
    for &(name, address) in args.iter().filter(|(_, a)| *a != 0) {
        let above = address >= BUILDER_LIMIT;
        if above {
            bump(Counter::BvhAbove40);
        }
        if !(n < 64 || above && ABOVE_LOGGED.fetch_add(1, Ordering::Relaxed) < 64) {
            continue;
        }
        let arg = BuilderArg { name, address, allocation: allocation_of(address), class: crate::mem::title().class_at(address) };
        {
            tracing::info!(
                call,
                arg = name,
                address = format_args!("{address:#x}"),
                above_40_bits = above,
                allocation = ?arg.allocation.map(|(b, l)| (format!("{b:#x}"), l)),
                class = ?arg.class,
                "lgx bvh: builder input"
            );
        }
        out.push(arg);
    }
    out
}

/// an `XMemVirtualAlloc` whose flags carry an address-width field (bits 12-14;
/// the title's call sites carry none) is counted (`xmem.width_field`) and logged.
pub fn xmem_flags(base: u64, len: u64, flags: u64) {
    if flags & 0x7000 != 0 {
        crate::counters::bump(crate::counters::Counter::XmemWidthField);
        tracing::info!(base = format_args!("{base:#x}"), len, flags = format_args!("{flags:#x}"), "lgx mem: a request with an address-width field");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_builder_call_names_the_allocation_of_each_address() {
        let block = vec![0u8; 1 << 20];
        let at = block.as_ptr() as u64 + 4096;
        let calls = crate::counters::COUNTERS.total(crate::counters::Counter::BvhCalls);
        let got = builder_call("test", &[("result", at), ("scratch", 0)]);
        assert_eq!(got.len(), 1, "zero addresses are left out");
        let (base, len) = got[0].allocation.expect("a committed allocation");
        assert!(base <= at && at < base + len, "{base:#x} + {len:#x} holds {at:#x}");
        assert!(crate::counters::COUNTERS.total(crate::counters::Counter::BvhCalls) > calls);
    }

    #[test]
    fn deadline_parses() {
        assert_eq!(parse_deadline(None), DEFAULT_DEADLINE);
        assert_eq!(parse_deadline(Some(" 250 ")), Duration::from_millis(250));
        assert_eq!(parse_deadline(Some("0")), DEFAULT_DEADLINE);
        assert_eq!(parse_deadline(Some("soon")), DEFAULT_DEADLINE);
    }

    #[test]
    fn crumb_ring_keeps_the_last_calls() {
        let r = CrumbRing::<4>::new();
        assert!(r.last().is_empty());
        for slot in [0x60u16, 0x68, 0x70, 0xd0, 0x1d8, 0x48] {
            r.push(slot / 8);
        }
        assert_eq!(r.calls(), 6);
        assert_eq!(r.last(), vec![(2, 0x70 / 8), (3, 0xd0 / 8), (4, 0x1d8 / 8), (5, 0x48 / 8)]);
    }
}
