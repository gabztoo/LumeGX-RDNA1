//! The card kept awake over the gaps between two submissions (`LARP_CARD_AWAKE`, on for RX 5000 without a
//! battery; may take turns).
//!
//! Where the processor is what a frame waits for, the card runs dry several times a frame. On an RX
//! 5700 XT, once it had stood still for more than five or six milliseconds at one go, everything it ran in the
//! next 15 to 20 took 1.6 to 2 times as long: the same lighting packet 7.8 ms or 14.5, a frame's work 25
//! ms or 35 (gaps under three milliseconds changed nothing). Its clock drops and climbs back: 1,475 MHz on
//! average without this, 1,767 with it, for 134 W in place of 115. The frames then take turns: a quick one
//! leaves a gap, the next runs slowly and ends late, leaves no gap, and the one after is quick again.
//!
//! So a thread of ours looks once a millisecond whether anything of ours is left on the card. After
//! [`GAP`] without, it sends a nudge, a loop that only counts for about a millisecond, on a queue of its own, and one more after
//! each further [`GAP`]. No list of the title's waits for it and it touches nothing of theirs. After
//! [`MOST`] of one gap it stops: such a gap is a pause (a cap on the frame rate, a load), not work that
//! is late, and there the card may rest. It rests too in a menu, on the map, in a pause and outside a
//! world, by what the title says of itself, and while the PC runs from a battery ([`resting`]); and while a cap is what
//! leaves the gaps, that is while the frames come as fast as it lets them ([`Met`]): no work is late then.
//!
//! **How much.** One group of 64 that counts is enough: the change between finished pictures (median, the dense part)
//! went from 10.7 to 4.9 ms at the same frame time, and 40 or 160 groups gave no more. `loop:<groups>`, behind `turns:`
//! too, sets another number. Several, `turns:loop:1:40:160`: each block of frames that has the switch on takes the
//! one at its number modulo how many there are.
//!
//! **Never one list for a whole gap:** the title's work waits for what runs. One that was to end at a word written by the
//! processor did not on an RX 5700 XT, as the card did not see the word in time, and every picture came up to 16 ms late.
//!
//! **The other form, `<MB>:<ms>`** (behind `turns:` too): copies inside the card's memory in place of the loop. It has to be
//! busy, not only touched: 1 MB every 3 ms did nothing, 64 MB nothing sure, 256 MB every millisecond took the 11.9 ms to
//! 7.5, less than the loop does.
//!
//! It is `crate::awake` for the other side.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D12::*;

/// By itself only where the slowing was seen, and not on a PC with a battery: it takes power. (Asked for there it is on, and
/// rests off the mains.)
static SWITCH: larp_core::turns::Switch = larp_core::turns::Switch::by("LARP_CARD_AWAKE", || {
    // (Tests make no host for this.)
    !cfg!(test) && by_itself(crate::host::host().and_then(|h| h.caps.amd_generation), crate::awake::battery())
});

fn by_itself(generation: Option<crate::amdgen::AmdGen>, battery: bool) -> bool {
    generation == Some(crate::amdgen::AmdGen::Rdna1) && !battery
}

/// The card stands still so long before a nudge, and between two.
const GAP: Duration = Duration::from_millis(1);
/// How long into one gap nudges are sent.
const MOST: Duration = Duration::from_millis(16);
/// How often it is looked at.
const LOOK: Duration = Duration::from_millis(1);
/// Without a new frame for this long nothing is looked at.
const QUIET: Duration = Duration::from_secs(1);
/// How often the title is asked whether it is in play.
const ASK: Duration = Duration::from_millis(250);
/// What a nudge copies from one buffer to another, and how many times at most.
const BYTES: u64 = 1 << 20;
const MOST_COPIES: u32 = 1024;
/// The groups of a loop where the switch names none.
const USUAL: u32 = 1;

/// What a nudge is.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Form {
    /// Loops of so many groups, one a load ([`level`]).
    Loops(Vec<u32>),
    /// So many megabytes to copy.
    Copies(u32),
}

/// The nudge and the time between two, by the switch's value: `loop:<groups>...`, `<MB>` or `<MB>:<ms>`, each also behind
/// `turns:`; with none of these a loop of [`USUAL`].
fn asked(value: &str) -> (Form, Duration) {
    let numbers = |text: &str| text.split(':').filter_map(|n| n.trim().parse::<u32>().ok()).collect::<Vec<_>>();
    if let Some((_, groups)) = value.split_once("loop") {
        let groups: Vec<u32> = numbers(groups).into_iter().filter(|&n| n > 0).map(|n| n.min(65_535)).collect();
        return (Form::Loops(if groups.is_empty() { vec![USUAL] } else { groups }), GAP);
    }
    match numbers(value)[..] {
        // (0, 1 and nothing are the switch's own words.)
        [mb, ref rest @ ..] if mb > 1 => {
            (Form::Copies(mb.min(MOST_COPIES)), rest.first().map_or(GAP, |&ms| Duration::from_millis(ms.clamp(1, 16).into())))
        }
        _ => (Form::Loops(vec![USUAL]), GAP),
    }
}

/// What each of a loop's turns counts to, about 50 us at an RX 5700 XT's full clock (by its instructions, not measured), and
/// the turns in a nudge.
const COUNTS_TO: u32 = 2_000;
const TURNS: u32 = 20;

const LOOP: &str = "RWByteAddressBuffer never : register(u0); // reach: 4
cbuffer c : register(b0) { uint to; };
[numthreads(64, 1, 1)] void main(uint3 id : SV_DispatchThreadID) {
    float v = id.x + 1;
    [loop] for (uint k = 0; k < to; k++) { v = mad(v, 0.9999, 0.37); v = mad(v, 0.9998, 0.11); v = mad(v, 0.9997, 0.23); v = mad(v, 0.9996, 0.31);
        v = mad(v, 0.9999, 0.41); v = mad(v, 0.9998, 0.13); v = mad(v, 0.9997, 0.29); v = mad(v, 0.9996, 0.17); }
    if (v == -1.0) never.Store(0, 1);
}";

/// The gap under way.
#[derive(Default)]
struct Gap {
    /// Since when the card stands still, and since when it had no nudge either.
    began: Option<Instant>,
    since: Option<Instant>,
    nudges: u32,
}

impl Gap {
    /// The card has something of ours to run (`busy`) or not, at `now`: whether to send a nudge.
    fn looked(&mut self, busy: bool, now: Instant, every: Duration) -> bool {
        if busy {
            *self = Gap::default();
            return false;
        }
        let (began, since) = (*self.began.get_or_insert(now), *self.since.get_or_insert(now));
        if now.duration_since(began) > MOST || now.duration_since(since) < every {
            return false;
        }
        (self.since, self.nudges) = (Some(now), self.nudges + 1);
        true
    }
}

/// The last frames against the cap in force.
#[derive(Default)]
struct Met {
    last: std::collections::VecDeque<Duration>,
}

/// So many frames are looked at together: one late frame among them is over the cap's pace by more than [`Met::by`] allows.
const FRAMES: usize = 16;

impl Met {
    fn frame(&mut self, took: Duration) {
        if self.last.len() == FRAMES {
            self.last.pop_front();
        }
        self.last.push_back(took);
    }

    /// Whether they came at the pace of one every `interval`, a fiftieth of it over at the most.
    fn by(&self, interval: Duration) -> bool {
        self.last.len() == FRAMES && self.last.iter().sum::<Duration>() <= (interval + interval / 50) * FRAMES as u32
    }
}

/// Nudges sent, the gaps they were in, and those left out as the one before had not run yet.
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Starts the thread if the switch is on at any time of the run. `busy`: whether the card has anything of
/// ours to run.
pub(crate) fn start(device: &ID3D12Device, busy: impl Fn() -> bool + Send + 'static) {
    static ONCE: OnceLock<()> = OnceLock::new();
    if !SWITCH.ever() || ONCE.set(()).is_err() {
        return;
    }
    let value = std::env::var("LARP_CARD_AWAKE").unwrap_or_default();
    let (form, every) = asked(&value);
    let (made, what) = match &form {
        Form::Loops(groups) => (Nudge::loops(device, groups), format!("a loop of {groups:?} groups of 64 to count, and again as often,")),
        Form::Copies(mb) => (Nudge::new(device, *mb), format!("{mb} MB to copy, and again as often,")),
    };
    let nudge = match made {
        Ok(nudge) => nudge,
        Err(e) => {
            tracing::warn!(error = %e, "card kept awake: LARP_CARD_AWAKE is on but does nothing: its queue could not be made");
            return;
        }
    };
    match std::thread::Builder::new().name("keep card awake".into()).spawn(move || watch(nudge, every, busy)) {
        Ok(_) => tracing::info!(
            "card kept awake: after {} ms with nothing to run it gets {what} for {} ms of a gap at most (LARP_CARD_AWAKE)",
            every.as_millis(),
            MOST.as_millis()
        ),
        Err(e) => tracing::warn!(error = %e, "card kept awake: LARP_CARD_AWAKE is on but does nothing: no thread"),
    }
}

/// Whether nothing is played (no world, a menu, the map or a pause), or the PC runs from its battery.
fn resting() -> bool {
    !crate::pager::pressure::in_world() || crate::pager::in_menu() || crate::awake::on_battery()
}

fn watch(mut nudge: Nudge, every: Duration, busy: impl Fn() -> bool) {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
    larp_core::stack::commit();
    // (Some microseconds a millisecond. At the title's own priority it would wait for a processor just
    // where there are few of them, and come after the gap.)
    // SAFETY: the calling thread's pseudo-handle.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
    let (mut frame, mut since) = (crate::frame::current(), Instant::now());
    let (mut gap, mut met) = (Gap::default(), Met::default());
    let mut capped = false;
    let (mut rests, mut asked) = (resting(), Instant::now());
    loop {
        let now = Instant::now();
        if now.duration_since(asked) >= ASK {
            (rests, asked) = (resting(), now);
        }
        let current = crate::frame::current();
        if current != frame {
            met.frame(now.duration_since(since));
            capped = met.by(crate::frame::flip_interval());
            (frame, since) = (current, now);
        }
        if rests || now.duration_since(since) > QUIET {
            gap = Gap::default();
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        if !SWITCH.on() || capped {
            gap = Gap::default();
        } else if gap.looked(busy(), now, every) {
            match nudge.send(level(nudge.lists.len())) {
                Ok(true) => {
                    COUNTS[0].fetch_add(1, Relaxed);
                    COUNTS[1].fetch_add(u64::from(gap.nudges == 1), Relaxed);
                }
                Ok(false) => _ = COUNTS[2].fetch_add(1, Relaxed),
                Err(e) => {
                    tracing::warn!(error = %e, "card kept awake: a nudge could not be sent; no more in this run");
                    return;
                }
            }
        }
        std::thread::sleep(LOOK);
    }
}

/// Which of `n` loads this block of frames has.
fn level(n: usize) -> usize {
    static AT: OnceLock<Option<usize>> = OnceLock::new();
    let at = AT.get_or_init(|| larp_core::turns::names().iter().position(|name| name == SWITCH.name()));
    at.map_or(0, |at| larp_core::turns::blocks()[at].unsigned_abs() as usize) % n.max(1)
}

/// For the log, beside the frame-rate line.
pub(crate) fn line(frames: f64) {
    if !SWITCH.ever() || frames <= 0.0 {
        return;
    }
    let [sent, gaps, late] = COUNTS.each_ref().map(|c| c.swap(0, Relaxed));
    tracing::info!(
        "card kept awake (LARP_CARD_AWAKE): {:.2} nudges a frame in {:.2} gaps; {late} not sent as the last had not run",
        sent as f64 / frames,
        gaps as f64 / frames
    );
}

/// A queue, and lists that are recorded once and sent again and again.
struct Nudge {
    queue: ID3D12CommandQueue,
    /// One a load ([`level`]).
    lists: Vec<ID3D12CommandList>,
    fence: ID3D12Fence,
    sent: u64,
    _allocators: Vec<ID3D12CommandAllocator>,
    _buffers: Vec<ID3D12Resource>,
    _pipeline: Option<(ID3D12RootSignature, ID3D12PipelineState)>,
}

// SAFETY: free-threaded objects, used by the one thread that has it.
unsafe impl Send for Nudge {}

impl Nudge {
    fn new(device: &ID3D12Device, copies: u32) -> windows::core::Result<Nudge> {
        use windows::core::Interface;
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: BYTES,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        // SAFETY: plain creations on a live device; the list is closed before it is ever sent.
        unsafe {
            // (Of the graphics kind: it is that engine that is to stay awake.)
            let queue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })?;
            let buffer = || {
                let mut made: Option<ID3D12Resource> = None;
                device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut made)?;
                made.ok_or(windows::core::Error::from(windows::Win32::Foundation::E_FAIL))
            };
            let buffers: [ID3D12Resource; 2] = [buffer()?, buffer()?];
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
            // (Buffers go from the common state to a copy's by themselves, and back once the list has run.)
            for _ in 0..copies {
                list.CopyBufferRegion(&buffers[1], 0, &buffers[0], 0, BYTES);
            }
            list.Close()?;
            let fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
            Ok(Nudge { queue, lists: vec![list.cast()?], fence, sent: 0, _allocators: vec![allocator], _buffers: buffers.into(), _pipeline: None })
        }
    }

    /// The loop's form: a list for each of `groups`.
    fn loops(device: &ID3D12Device, groups: &[u32]) -> windows::core::Result<Nudge> {
        use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
        use windows::Win32::Graphics::Direct3D::ID3DBlob;
        use windows::core::{Interface, s};
        let none = || windows::core::Error::from(windows::Win32::Foundation::E_FAIL);
        let never = {
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: 256,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                ..Default::default()
            };
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: a plain creation on a live device.
            unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut made) }?;
            made.ok_or_else(none)?
        };
        // SAFETY: plain creations; the blobs, names and descriptions live through the calls; the lists are closed before one is sent.
        unsafe {
            let descriptor = D3D12_ROOT_PARAMETER_0 { Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: 0, RegisterSpace: 0 } };
            let parameter = |kind, inside| D3D12_ROOT_PARAMETER { ParameterType: kind, Anonymous: inside, ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL };
            let parameters = [
                parameter(D3D12_ROOT_PARAMETER_TYPE_UAV, descriptor),
                parameter(D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS, D3D12_ROOT_PARAMETER_0 { Constants: D3D12_ROOT_CONSTANTS { Num32BitValues: 1, ..Default::default() } }),
            ];
            let desc = D3D12_ROOT_SIGNATURE_DESC { NumParameters: 2, pParameters: parameters.as_ptr(), ..Default::default() };
            let mut blob: Option<ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(none)?;
            let root: ID3D12RootSignature =
                device.CreateRootSignature(0, std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()))?;
            let mut code: Option<ID3DBlob> = None;
            D3DCompile(LOOP.as_ptr().cast(), LOOP.len(), None, None, None, s!("main"), s!("cs_5_0"), 0, 0, &mut code, None)?;
            let code = code.ok_or_else(none)?;
            let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.GetBufferPointer(), BytecodeLength: code.GetBufferSize() },
                ..Default::default()
            };
            let pipeline: ID3D12PipelineState = device.CreateComputePipelineState(&desc)?;
            let queue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })?;
            let (mut lists, mut allocators) = (Vec::new(), Vec::new());
            for &groups in groups {
                let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
                let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, &pipeline)?;
                list.SetComputeRootSignature(&root);
                list.SetComputeRootUnorderedAccessView(0, never.GetGPUVirtualAddress());
                list.SetComputeRoot32BitConstant(1, COUNTS_TO, 0);
                // (Each turn begins when the one before has ended.)
                let after = [D3D12_RESOURCE_BARRIER {
                    Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                    Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                    Anonymous: D3D12_RESOURCE_BARRIER_0 {
                        UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::ManuallyDrop::new(None) }),
                    },
                }];
                for _ in 0..TURNS {
                    list.Dispatch(groups, 1, 1);
                    list.ResourceBarrier(&after);
                }
                list.Close()?;
                lists.push(list.cast()?);
                allocators.push(allocator);
            }
            let fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
            Ok(Nudge { queue, lists, fence, sent: 0, _allocators: allocators, _buffers: vec![never], _pipeline: Some((root, pipeline)) })
        }
    }

    /// Whether it was sent: not while the one before has not run.
    fn send(&mut self, load: usize) -> windows::core::Result<bool> {
        // SAFETY: a closed list of ours that is not on the card, our queue and fence.
        unsafe {
            if self.fence.GetCompletedValue() < self.sent {
                return Ok(false);
            }
            self.queue.ExecuteCommandLists(&[Some(self.lists[load].clone())]);
            self.sent += 1;
            self.queue.Signal(&self.fence, self.sent)?;
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_rests_while_the_cap_is_what_a_frame_waits_for() {
        let ms = |ms: u64| Duration::from_millis(ms);
        let met = |frames: &[u64], cap: Duration| {
            let mut met = Met::default();
            frames.iter().cycle().take(40).for_each(|&f| met.frame(ms(f)));
            met.by(cap)
        };
        let [thirty, sixty] = [30, 60].map(|n| Duration::from_secs(1) / n);
        // At the cap, as a look once a millisecond sees it.
        assert!(met(&[33, 34, 33], thirty) && met(&[16, 17, 17], sixty));
        // Quick and slow by turns under a cap, one late frame in sixteen, and frames far from the cap: the gaps are late work's.
        let mut late = [33; 16];
        late[3] = 50;
        assert!(!met(&[33, 45], thirty) && !met(&late, thirty) && !met(&[29, 31], sixty));
        // Nothing is known after the first few.
        let mut few = Met::default();
        (0..FRAMES - 1).for_each(|_| few.frame(ms(33)));
        assert!(!few.by(thirty));
    }

    fn at(ms: u64) -> Instant {
        static START: OnceLock<Instant> = OnceLock::new();
        *START.get_or_init(Instant::now) + Duration::from_millis(ms)
    }

    /// Looked at each millisecond: a gap never grows past its limit without a nudge, one under it gets
    /// none, and a long one, a pause, is left alone after a few.
    #[test]
    fn a_gap_gets_a_nudge_before_the_card_slows_down_and_a_pause_only_a_few() {
        let nudged = |busy: &dyn Fn(u64) -> bool, until| {
            let mut gap = Gap::default();
            (0..until).filter(|&ms| gap.looked(busy(ms), at(ms), Duration::from_millis(3))).collect::<Vec<u64>>()
        };
        assert_eq!(nudged(&|_| true, 50), [0u64; 0]);
        // Work of 5 ms, 2 ms without, again and again.
        assert_eq!(nudged(&|ms| ms % 7 < 5, 70), [0u64; 0]);
        // One gap from 10 to 21.
        assert_eq!(nudged(&|ms| !(10..21).contains(&ms), 40), [13, 16, 19]);
        // Two gaps: the second counts anew.
        assert_eq!(nudged(&|ms| !(10..14).contains(&ms) && !(20..24).contains(&ms), 40), [13, 23]);
        assert_eq!(nudged(&|_| false, 1000), [3, 6, 9, 12, 15]);
    }

    #[test]
    fn by_itself_on_an_rx_5000_without_a_battery_alone() {
        use crate::amdgen::AmdGen::*;
        assert!(by_itself(Some(Rdna1), false));
        assert!(!by_itself(Some(Rdna1), true) && !by_itself(Some(Rdna2), false) && !by_itself(None, false));
    }

    #[test]
    fn on_is_the_least_loop_and_a_number_or_loop_says_another_nudge() {
        let ms = Duration::from_millis;
        for value in ["", "1", "0", "turns", "loop", "turns:loop", "loop:0"] {
            assert_eq!(asked(value), (Form::Loops(vec![1]), GAP), "{value}");
        }
        assert_eq!(asked("loop:8"), (Form::Loops(vec![8]), GAP));
        assert_eq!(asked("turns:loop:1:40:640"), (Form::Loops(vec![1, 40, 640]), GAP));
        assert_eq!(["turns:8", "9000", "256"].map(asked), [8, MOST_COPIES, 256].map(|mb| (Form::Copies(mb), GAP)));
        assert_eq!(["turns:256:3", "64:2", "2:0"].map(asked), [(256, 3), (64, 2), (2, 1)].map(|(mb, every)| (Form::Copies(mb), ms(every))));
    }

    /// On Windows' software device: a nudge runs, and the same list again.
    #[test]
    fn a_nudge_runs_again_and_again() {
        let _one = crate::softdevice::one();
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain queries and creations.
        let made = unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
            factory.EnumWarpAdapter::<IDXGIAdapter>().and_then(|a| D3D12CreateDevice(&a, D3D_FEATURE_LEVEL_12_0, &mut device))
        };
        if made.is_err() {
            return;
        }
        let device = device.expect("a device");
        let mut nudge = Nudge::new(&device, 2).expect("a nudge");
        for n in 1..=3 {
            assert!(nudge.send(0).expect("sent"));
            // SAFETY: a wait of this thread's for a value that was signalled.
            unsafe { nudge.fence.SetEventOnCompletion(n, windows::Win32::Foundation::HANDLE::default()) }.expect("run");
        }
        // The loops' form, each load.
        let mut nudge = Nudge::loops(&device, &[1, 3]).expect("loops");
        for n in 1..=4 {
            assert!(nudge.send(n as usize % 2).expect("sent"));
            // SAFETY: as above.
            unsafe { nudge.fence.SetEventOnCompletion(n, windows::Win32::Foundation::HANDLE::default()) }.expect("run");
        }
    }
}
