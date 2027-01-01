//! What a long wait for the card waits for, in the log while it lasts.
//!
//! A card that is reported lost has a report. A card that only stands still ends in a game that is
//! closed by hand, a frozen PC or the title's watchdog, and all the log had was that "the relay"
//! waited. So 5, 20 and 30 s into a wait the log gets the host queue and the fence value waited for,
//! the submission behind it, how far both queues and the copy queue came, and the card's first marks.
//!
//! The thread that waits says it, or the watcher for stalls (`crate::stall`), whichever comes first:
//! the one that waits asks the driver between two looks whether the card is lost, and the driver can
//! keep it. Nothing here asks the driver, and no lock another thread keeps is waited for. The first
//! line is on its way to the disk before the rest is looked up. A wait under 5 s notes nothing.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::ID3D12Fence;

/// How long a wait has lasted when each look is due, in s.
const AT_S: [u64; 3] = [5, 20, 30];
/// Lines of the marks a look has.
const MARKS: usize = 3;

/// What is waited for: `value` of `fence`, signalled on host queue `queue` (`crate::queues`).
#[derive(Clone, Copy)]
pub(crate) struct For<'a> {
    pub(crate) what: &'static str,
    pub(crate) queue: usize,
    pub(crate) fence: &'a ID3D12Fence,
    pub(crate) value: u64,
}

#[derive(Clone)]
struct Wait {
    id: usize,
    what: &'static str,
    queue: usize,
    fence: ID3D12Fence,
    value: u64,
    since: Instant,
    /// Looks taken.
    taken: usize,
}

/// The waits of 5 s and more under way, and how many.
static WAITS: Mutex<Vec<Wait>> = Mutex::new(Vec::new());
static OPEN: AtomicUsize = AtomicUsize::new(0);

/// A long wait, until dropped.
pub(crate) struct Long(usize);

/// The wait for `of` has lasted since `since` and is long: the first look, and the later ones by [`look`].
pub(crate) fn begin(of: For, since: Instant) -> Long {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    let id = NEXT.fetch_add(1, Relaxed);
    let wait = Wait { id, what: of.what, queue: of.queue, fence: of.fence.clone(), value: of.value, since, taken: 0 };
    WAITS.lock().unwrap_or_else(|e| e.into_inner()).push(wait);
    OPEN.fetch_add(1, Relaxed);
    look();
    Long(id)
}

impl Drop for Long {
    fn drop(&mut self) {
        WAITS.lock().unwrap_or_else(|e| e.into_inner()).retain(|w| w.id != self.0);
        OPEN.fetch_sub(1, Relaxed);
    }
}

/// Whether a look is due `lasted` into a wait of which `taken` were taken. One that comes late
/// stands for those it missed.
fn due(lasted: Duration, taken: &mut usize) -> bool {
    let passed = AT_S.iter().filter(|&&at| at <= lasted.as_secs()).count();
    let new = passed > *taken;
    *taken = passed.max(*taken);
    new
}

/// Says what is due of the waits under way. Costs a load while there is none.
pub(crate) fn look() {
    if OPEN.load(Relaxed) == 0 {
        return;
    }
    // (Held for copies alone: what is said is looked up with it let go.)
    let now: Vec<(Duration, Wait)> = {
        let Some(mut waits) = crate::lastword::try_lock(&WAITS) else { return };
        let looked = |w: &mut Wait| {
            let lasted = w.since.elapsed();
            due(lasted, &mut w.taken).then(|| (lasted, w.clone()))
        };
        waits.iter_mut().filter_map(looked).collect()
    };
    for (lasted, wait) in now {
        // SAFETY: a plain query of a live fence, which reads memory of ours.
        let reached = unsafe { wait.fence.GetCompletedValue() };
        tracing::warn!("{}", first_line(&wait, lasted, reached));
        larp_core::logqueue::settle();
        for line in crate::host::long_wait_lines(wait.queue, wait.value) {
            tracing::warn!("card wait: {line}");
        }
        for line in marks(crate::cardmarks::said()) {
            tracing::warn!("card wait: {line}");
        }
        larp_core::logqueue::settle();
    }
}

/// (`lasted` and not the look's own time: a wait may be known here only later than its first look
/// was due, as with the debugging aids in `host::wait_card`.)
fn first_line(wait: &Wait, lasted: Duration, reached: u64) -> String {
    let lasted = lasted.as_secs();
    let queue = crate::queues::name(wait.queue);
    let reached = reached_said(reached);
    format!("card wait: {} has waited {lasted} s for the {queue} queue: its fence is to reach {}, {reached}", wait.what, wait.value)
}

/// (A lost device's fences read as `u64::MAX`.)
fn reached_said(reached: u64) -> String {
    if reached == u64::MAX { "and reads as a removed device's".to_owned() } else { format!("reached {reached}") }
}

/// The first of the marks' lines, whole works and not their continuations.
fn marks(said: Vec<String>) -> Vec<String> {
    said.into_iter().filter(|l| !crate::cardmarks::goes_on(l)).take(MARKS).collect()
}

/// How far host queue `queue` came: the last value `sent`, the one `reached`.
pub(crate) fn queue_said(queue: usize, sent: u64, reached: u64) -> String {
    format!("{} queue: signalled up to {sent}, {}", crate::queues::name(queue), reached_said(reached))
}

/// A submission of the line of those sent ahead.
pub(crate) struct Sent {
    pub(crate) queue: usize,
    pub(crate) number: u64,
    pub(crate) fence: u64,
    pub(crate) lists: usize,
}

/// Which submission a wait for `value` on `queue` is for, and the oldest of the other queue. `line`
/// is oldest first; None: another thread held it.
pub(crate) fn line_said(line: Option<&[Sent]>, queue: usize, value: u64) -> Vec<String> {
    let Some(line) = line else { return vec!["the line of submissions sent ahead was held by another thread".to_owned()] };
    let one = |s: &Sent| {
        let lists = if s.lists == 0 { "the layer's own, the present's copy".to_owned() } else { format!("{} lists", s.lists) };
        format!("submission {} ({} queue, fence {}): {lists}", s.number, crate::queues::name(s.queue), s.fence)
    };
    // (The relay waits at the first flight of the line; a wait behind it, for a list of the layer's own, has none.)
    let waited = match line.iter().find(|s| s.queue == queue && s.fence >= value) {
        Some(s) => format!("waited for: {}", one(s)),
        None => "waited for: no submission of the line".to_owned(),
    };
    let mut lines = vec![format!("{waited}; {} submissions sent ahead", line.len())];
    if let Some(s) = line.iter().find(|s| s.queue != queue) {
        lines.push(format!("the other queue's oldest: {}", one(s)));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queues::{COMPUTE, GRAPHICS};

    #[test]
    fn a_wait_is_said_at_5_20_and_30_s_and_once_each() {
        let mut taken = 0;
        let said: Vec<u64> = (0..1_200).map(|n| n * 100).filter(|&ms| due(Duration::from_millis(ms), &mut taken)).collect();
        assert_eq!(said, [5_000, 20_000, 30_000]);
        // A look that comes late stands for those it missed; the others follow.
        let mut taken = 0;
        assert_eq!([22, 23, 95, 96].map(|s| due(Duration::from_secs(s), &mut taken)), [true, false, true, false]);
        // One known only after 10 s: at once, then at 20 and 30.
        let mut taken = 0;
        let said: Vec<u64> = (10..60).filter(|&s| due(Duration::from_secs(s), &mut taken)).collect();
        assert_eq!(said, [10, 20, 30]);
    }

    fn sent(queue: usize, number: u64, fence: u64, lists: usize) -> Sent {
        Sent { queue, number, fence, lists }
    }

    #[test]
    fn the_submission_waited_for_is_named_with_the_other_queues_oldest() {
        let line = [sent(COMPUTE, 40, 7, 1), sent(GRAPHICS, 41, 30, 3), sent(GRAPHICS, 42, 31, 0), sent(COMPUTE, 43, 8, 2)];
        assert_eq!(
            line_said(Some(&line), GRAPHICS, 30),
            [
                "waited for: submission 41 (graphics queue, fence 30): 3 lists; 4 submissions sent ahead",
                "the other queue's oldest: submission 40 (compute queue, fence 7): 1 lists"
            ]
        );
        let own = line_said(Some(&line[2..3]), GRAPHICS, 31);
        assert!(own.len() == 1 && own[0].contains("submission 42") && own[0].contains("the present's copy"), "{own:?}");
        // A fence of its own, past every submission of the line.
        assert!(line_said(Some(&line), GRAPHICS, 99)[0].contains("no submission of the line"));
        assert!(line_said(Some(&[]), COMPUTE, 1)[0].ends_with("0 submissions sent ahead"));
        assert!(line_said(None, GRAPHICS, 1)[0].contains("held by another thread"));
    }

    #[test]
    fn a_queue_says_how_far_it_came_and_whether_the_card_is_gone() {
        assert_eq!(queue_said(COMPUTE, 9, 7), "compute queue: signalled up to 9, reached 7");
        assert!(queue_said(GRAPHICS, 9, u64::MAX).ends_with("a removed device's"));
    }

    #[test]
    fn a_look_has_the_first_marks_alone() {
        let said: Vec<String> = (0..9).map(|n| format!("card marks: line {n}")).collect();
        assert_eq!(marks(said.clone()), said[..MARKS]);
        assert!(marks(Vec::new()).is_empty());
    }

    /// A fence of the system's software device: a long wait is there for the watcher until it ends, its lines name
    /// what it waits for, and once the device is removed the fence reads as every value reached. In a process of its
    /// own: Direct3D has one device an adapter in a process, so the tests beside it would lose theirs.
    #[test]
    fn a_long_wait_is_under_way_until_it_ends_and_a_removed_devices_fence_reads_reached() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, D3D12CreateDevice, ID3D12Device, ID3D12Device5};
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
        use windows::core::Interface;
        const ME: &str = "longwait::tests::a_long_wait_is_under_way_until_it_ends_and_a_removed_devices_fence_reads_reached";
        const OWN: &str = "LARP_TEST_OWN_PROCESS";
        if std::env::var_os(OWN).is_none_or(|v| v != ME) {
            let out = std::process::Command::new(std::env::current_exe().unwrap()).args([ME, "--exact"]).env(OWN, ME).output().unwrap();
            let said = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&out.stderr));
            return;
        }
        // SAFETY: plain creations on the software adapter, whose device is this process's alone.
        let (device, fence) = unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
            let adapter: IDXGIAdapter = factory.EnumWarpAdapter().expect("the software adapter");
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device");
            let device = device.expect("a device");
            let fence: ID3D12Fence = device.CreateFence(3, D3D12_FENCE_FLAG_NONE).expect("a fence");
            (device, fence)
        };
        let of = For { what: "a test", queue: COMPUTE, fence: &fence, value: 4 };
        let long = begin(of, Instant::now() - Duration::from_secs(10));
        let mine = |id| WAITS.lock().unwrap().iter().find(|w| w.id == id).cloned();
        let wait = mine(long.0).expect("under way");
        assert_eq!(wait.taken, 1, "the first look is taken as it begins");
        // SAFETY: plain calls on live objects.
        let reached = || unsafe { fence.GetCompletedValue() };
        assert_eq!(first_line(&wait, Duration::from_secs(10), reached()), "card wait: a test has waited 10 s for the compute queue: its fence is to reach 4, reached 3");
        let id = long.0;
        drop(long);
        assert!(mine(id).is_none());
        // SAFETY: as above.
        unsafe { device.cast::<ID3D12Device5>().expect("a device that can be removed").RemoveDevice() };
        assert_eq!(reached(), u64::MAX);
        assert!(first_line(&wait, Duration::from_secs(20), reached()).ends_with("a removed device's"));
    }
}
