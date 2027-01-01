//! Pictures between MVFG's while the camera turns ("Turning rate" in the `F10` menu, off by default; to try).
//!
//! MVFG's pictures come some sixty times a second and cost the card milliseconds each; a screen shows two or three times as
//! many. Between two of them the last is shown again, turned on toward the next: where the camera looks in either is known
//! ([`crate::latecam`]), so nothing is guessed, and the way from one to the other comes out even. That is one draw into the
//! swap chain's buffer. Only the camera's turn is made smoother: what moves by itself, the player and a walk go at MVFG's
//! rate, and what the camera goes round stands where it is.
//!
//! While it turns, all pictures are shown on an even beat ([`Beat`]), MVFG's too, each turned to where the camera is at that
//! time. Where the card has not come to the last one yet, or the last call was held, a beat is left out: MVFG's own are never
//! late for one of these. Where the calls get long the beat gets slower, and where they stay so there is none ([`called`]).
//!
//! Only with a queue for the presents ([`crate::presentqueue`]): on the title's own such a picture would stand behind a whole
//! frame of it. And not with the interface drawn into the picture, which would turn too.

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

type M4 = [[f64; 4]; 4];

/// What the player asked for (`turning_rate` in the settings): percent of the screen's refresh rate, 0 off.
static ASKED: AtomicU32 = AtomicU32::new(0);

/// Turns it on, at so many percent of the screen's rate, or off, also while the title runs.
pub fn ask(percent: u32) {
    let percent = percent.min(100);
    if ASKED.swap(percent, Relaxed) != percent {
        if percent == 0 {
            tracing::info!("turning: no pictures between MVFG's");
        } else {
            tracing::info!("turning: pictures between MVFG's while the camera turns, at {percent}% of the screen's rate");
        }
    }
}

/// Whether there may be some: asked for, with the pictures turned on with the mouse and a queue for them.
pub(crate) fn wanted() -> bool {
    ASKED.load(Relaxed) != 0 && crate::latecam::wanted() && crate::presentqueue::own().is_some()
}

/// Why it does nothing now, though asked for: whether the pictures' queue is missing.
pub fn needs_queue() -> bool {
    ASKED.load(Relaxed) != 0 && crate::presentqueue::own().is_none()
}

/// How long the Present calls take, and what beat that allows.
static CALLS: Mutex<Calls> = Mutex::new(Calls { mean: 3_000.0, level: FIRST, since: 0, rests: 0, climbs: 0, climbed: false, long: 0 });
static LEVEL: AtomicUsize = AtomicUsize::new(FIRST);
static MEAN_US: AtomicU32 = AtomicU32::new(0);

/// The beat's parts of what was asked for, the quickest first; after the last it rests.
const PARTS: [f64; 4] = [1.0, 1.5, 2.0, 2.5];
const FIRST: usize = 2;
const RESTS: usize = PARTS.len();

#[derive(Clone, Copy)]
struct Calls {
    /// Microseconds.
    mean: f64,
    level: usize,
    /// When it last came to that, how long it rests at least, and how long it stays before it tries a quicker one.
    since: u64,
    rests: u64,
    climbs: u64,
    /// It came there from a slower one.
    climbed: bool,
    /// When the calls were last not short.
    long: u64,
}

impl Calls {
    /// A call that ended `now` took `us`: whether the beat is another from now on. A slower one as the calls get long, and a
    /// quicker one only after a good while of short ones: to and fro with every second is worse than any of them.
    fn next(&mut self, now: u64, us: f64) -> bool {
        const LONG: f64 = 6_000.0;
        const SHORT: f64 = 2_000.0;
        const SETTLES: u64 = 1_500_000;
        const LEAST: u64 = 15_000_000;
        const MOST: u64 = 240_000_000;
        self.mean += (us.min(50_000.0) - self.mean) / 32.0;
        if self.mean >= SHORT {
            self.long = now;
        }
        let gone = now.saturating_sub(self.since);
        let short = now.saturating_sub(self.since.max(self.long));
        let slower = self.level < RESTS && self.mean > LONG && gone > SETTLES;
        let quicker = match self.level {
            0 => false,
            // (The slowest beat asks for less than the quicker ones.)
            RESTS => self.mean < 2.0 * SHORT && gone > self.rests.max(LEAST),
            _ => short > self.climbs.max(LEAST),
        };
        if slower {
            if self.climbed && gone < 60_000_000 {
                // It was too much to try: not again so soon.
                let wait = if self.level + 1 == RESTS { &mut self.rests } else { &mut self.climbs };
                *wait = ((*wait).max(LEAST) * 2).min(MOST);
            }
            self.level += 1;
            // (What the next one does to the calls is seen from here on.)
            self.mean = 0.5 * LONG;
        } else if quicker {
            self.level -= 1;
        } else {
            return false;
        }
        (self.climbed, self.since) = (quicker, now);
        true
    }
}

/// A Present call took so long. With the card or its memory full each waits ten milliseconds and more, and pictures 5 ms
/// apart come unevenly, MVFG's own too. So the beat is as quick as the calls allow, and there is none where they allow none.
pub(crate) fn called(took: Duration) {
    let mut calls = CALLS.lock().unwrap_or_else(PoisonError::into_inner);
    let other = calls.next(crate::inputage::now(), took.as_micros() as f64);
    let now = *calls;
    drop(calls);
    MEAN_US.store(now.mean as u32, Relaxed);
    LEVEL.store(now.level, Relaxed);
    if other && ASKED.load(Relaxed) != 0 {
        match PARTS.get(now.level) {
            Some(part) => tracing::info!("turning: the beat is {:.0}% of what was asked for, a Present call takes {:.1} ms", 100.0 / part, now.mean / 1e3),
            None => tracing::info!("turning: no pictures between MVFG's for now: the card is full, the Present calls take too long"),
        }
    }
}

/// Whether there are none for now, as the card is full.
pub(crate) fn rests() -> bool {
    LEVEL.load(Relaxed) >= RESTS
}

/// How long before MVFG's next picture none is shown between: it would be late for a call that takes longer.
pub(crate) fn room() -> Duration {
    Duration::from_micros(u64::from(MEAN_US.load(Relaxed)) * 3 / 2).max(Duration::from_millis(2))
}

/// A beat longer than this share of the time between MVFG's pictures adds none to them.
pub(crate) const WORTH_IT: f64 = 0.85;

/// The time between two beats, by the screen's rate and what the card allows.
pub(crate) fn step(hz: u32) -> Option<Duration> {
    let percent = ASKED.load(Relaxed);
    (hz != 0 && percent != 0).then(|| Duration::from_secs_f64(100.0 * PARTS[LEVEL.load(Relaxed).min(RESTS - 1)] / (f64::from(hz) * f64::from(percent))))
}

/// Where the camera of each of a frame's pictures looks, and what it takes to turn one on.
pub(crate) struct Views {
    /// To the left about the world's upright (the way round it went on), and up; radians.
    pub(crate) looks: Vec<[f64; 2]>,
    /// What each lacks of the mouse's motion.
    pub(crate) lacks: Vec<crate::latecam::Lacks>,
    /// What the camera goes round, in its space (right, up, back), metres.
    pub(crate) around: [f64; 3],
    pub(crate) to_clip: M4,
    pub(crate) from_clip: M4,
    pub(crate) planes: [f32; 2],
    pub(crate) depth_inverted: bool,
}

/// What the shader is told.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct Turn {
    /// From the picture's clip space to that turned on: of x, y and w what each takes of a row vector.
    to: [[f32; 4]; 3],
    /// What stands still: about where, and how far about it.
    around: [f32; 4],
    /// A place on the picture to one a metre before the camera, and the planes' distances.
    lens: [f32; 4],
    size: [f32; 2],
    depth_inverted: u32,
    none: u32,
}
const CONSTANTS: u32 = 24;
const _: () = assert!(size_of::<Turn>() == CONSTANTS as usize * 4);

impl Views {
    /// Picture `k` of `size` turned on by `by`.
    pub(crate) fn turn(&self, k: usize, by: [f64; 2], size: [u32; 2]) -> Option<Turn> {
        let look = self.looks.get(k)?;
        let up = look[1].clamp(-1.5, 1.5);
        let m = crate::latecam::turn(by, [0.0, up.cos(), -up.sin()], self.around, &self.to_clip, &self.from_clip);
        let column = |c: usize| [0, 1, 2, 3].map(|r| m[r][c] as f32);
        let far = self.around.iter().map(|v| v * v).sum::<f64>().sqrt();
        let [x, y, z] = self.around.map(|v| v as f32);
        Some(Turn {
            to: [column(0), column(1), column(3)],
            around: [x, y, z, (0.35 * far).clamp(0.8, 2.5) as f32],
            lens: [(1.0 / self.to_clip[0][0]) as f32, (1.0 / self.to_clip[1][1]) as f32, self.planes[0], self.planes[1]],
            size: size.map(|s| s as f32),
            depth_inverted: self.depth_inverted.into(),
            none: 0,
        })
    }
}

/// How far a camera has to go for it to be seen: about a third of a pixel, radians.
const SEEN: f64 = 2e-4;
/// The beat goes on for so long after the camera stands.
const GOES_ON: Duration = Duration::from_millis(150);

/// What to do with the picture that stands now.
#[derive(Debug, PartialEq)]
pub(crate) enum Do {
    /// Show it, turned on by so much.
    Show([f64; 2]),
    /// Nothing before this time has passed.
    Wait(Duration),
    /// Nothing until another picture comes.
    Rest,
}

/// The picture that stands, for the beat.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Stands {
    pub(crate) look: [f64; 2],
    /// When it is due.
    pub(crate) at: Instant,
    /// How it was last shown, if it was: turned on by so much.
    pub(crate) shown: Option<[f64; 2]>,
}

impl Stands {
    /// By how much it is turned on `now`, on the way to the one coming.
    fn toward(&self, now: Instant, coming: Option<(Instant, [f64; 2])>) -> [f64; 2] {
        let Some((at, look)) = coming else { return self.shown.unwrap_or([0.0; 2]) };
        let long = at.saturating_duration_since(self.at).as_secs_f64();
        let share = if long < 1e-4 { 0.0 } else { (now.saturating_duration_since(self.at).as_secs_f64() / long).clamp(0.0, 1.0) };
        [0, 1].map(|i| (look[i] - self.look[i]) * share)
    }
}

/// The even beat the pictures are shown on while the camera turns.
#[derive(Default)]
pub(crate) struct Beat {
    next: Option<Instant>,
    /// When the camera last turned.
    turned: Option<Instant>,
}

impl Beat {
    /// `coming`: when the picture after `stands` is due, and where it looks. `busy`: the card has not come to the last
    /// one shown yet. `room`: so long before the one coming there is none. `hand`: turned on toward this instead, by that
    /// share ([`crate::smallturns`]).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn next(&mut self, now: Instant, step: Duration, stands: Stands, coming: Option<(Instant, [f64; 2])>, busy: bool, room: Duration, hand: Option<(f64, [f64; 2])>) -> Do {
        let far = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
        if coming.is_some_and(|(_, look)| far(look, stands.look) > SEEN) || hand.is_some_and(|(_, by)| far(by, [0.0; 2]) > SEEN) {
            self.turned = Some(now);
        }
        if self.turned.is_none_or(|at| now.saturating_duration_since(at) > GOES_ON) {
            self.next = None;
            return if stands.shown.is_none() { Do::Show([0.0; 2]) } else { Do::Rest };
        }
        let next = *self.next.get_or_insert(now);
        if next > now {
            return Do::Wait(next - now);
        }
        // (By whole steps: one shown late does not put the next ones out of step.)
        let late = now.duration_since(next).as_secs_f64() / step.as_secs_f64();
        self.next = Some(next + step.mul_f64(late.floor() + 1.0));
        // (Nothing known of the next one: as it was last shown.)
        let by = stands.toward(now, coming);
        let by = hand.map_or(by, |(share, hand)| [0, 1].map(|i| by[i] + (hand[i] - by[i]) * share));
        match stands.shown {
            None => Do::Show(by),
            Some(_) if busy || coming.is_some_and(|(at, _)| at < now + room) => Do::Wait(step),
            Some(was) if far(was, by) < SEEN => if coming.is_some() || hand.is_some() { Do::Wait(step) } else { Do::Rest },
            Some(_) => Do::Show(by),
        }
    }
}

/// What the log says of them: shown between, turned ones of MVFG's, beats left out, and how long the calls took.
pub(crate) static BETWEEN: AtomicU64 = AtomicU64::new(0);
pub(crate) static TURNED: AtomicU64 = AtomicU64::new(0);
pub(crate) static BUSY: AtomicU64 = AtomicU64::new(0);
pub(crate) static CALLED_US: AtomicU64 = AtomicU64::new(0);

/// A line in the log every 15 s with some.
pub(crate) fn say(step: Duration) {
    static AT: Mutex<Option<Instant>> = Mutex::new(None);
    let mut at = AT.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    if now.duration_since(*at.get_or_insert(now)) < Duration::from_secs(15) {
        return;
    }
    *at = Some(now);
    let [between, turned, busy, us] = [&BETWEEN, &TURNED, &BUSY, &CALLED_US].map(|v| v.swap(0, Relaxed));
    if between + turned == 0 {
        return;
    }
    tracing::info!(
        "turning: {between} pictures shown between MVFG's and {turned} of MVFG's turned to the beat in the last 15 s, a beat {:.1} ms; {busy} beats \
         left out as the card was behind; Present calls between {:.2} ms each",
        step.as_secs_f64() * 1e3,
        us as f64 / 1e3 / between.max(1) as f64
    );
}

/// The picture's size to that of its depth map, each side.
pub(crate) const DEPTHS_PART: u32 = 3;

const SOURCE: &str = r#"
cbuffer Constants : register(b0)
{
    float4 to[3];
    float4 around;
    float4 lens;
    float2 size;
    uint inverted;
    uint none;
};
Texture2D<float4> picture : register(t0);
Texture2D<float4> depths : register(t1); // 1 at the near plane, 0 far away, the nearest about each place
SamplerState linearClamp : register(s0);

float4 corner(uint id : SV_VertexID) : SV_Position
{
    return float4(id == 1 ? 3.0 : -1.0, id == 2 ? -3.0 : 1.0, 0.0, 1.0);
}
float meters(float rz)
{
    const float n = min(lens.z, lens.w), f = max(lens.z, lens.w);
    if (rz <= 0.0)
        return 1e5;
    return (f > 1e6 || f <= n) ? n / max(rz, 1e-9) : n * f / (n + rz * (f - n));
}
float depth_at(float2 u)
{
    uint w, h;
    depths.GetDimensions(w, h);
    return depths.Load(int3(clamp(int2(u * float2(w, h)), int2(0, 0), int2(w, h) - 1), 0)).x;
}
// How far a place of the picture, `rz` deep, goes as the camera turns. What it goes round stands.
float2 way(float2 u, float rz)
{
    const float4 p = float4(u.x * 2.0 - 1.0, 1.0 - u.y * 2.0, inverted != 0u ? rz : 1.0 - rz, 1.0);
    const float3 c = float3(dot(p, to[0]), dot(p, to[1]), dot(p, to[2]));
    if (c.z < 1e-4)
        return float2(0.0, 0.0);
    const float2 now = float2(c.x / c.z * 0.5 + 0.5, 0.5 - c.y / c.z * 0.5);
    const float z = min(meters(rz), 1e4);
    const float3 off = (float3(p.xy * lens.xy * z, -z) - around.xyz) * float3(1.0, 0.6, 1.0);
    return (now - u) * smoothstep(around.w, 1.6 * around.w, length(off));
}
// What stands as the camera turns, the player, had something behind it that comes into view on one side now, and no picture has
// it. Shown there as it was, the traffic lights beside the player stood there twice, in a strip as wide as the turn that
// flickered with it. So what is beside the player stays at their side and is drawn out from there, less and less: the part of
// its way that a place goes, 0 where it stands itself.
bool stands(float2 u, float far)
{
    const float rz = depth_at(u);
    return rz > 0.0 && length(way(u, rz) * size) < 0.25 * far;
}
float beside(float2 u)
{
    const float2 g = way(u, 0.0);
    const float far = length(g * size);
    if (far < 0.5)
        return 1.0;
    if (stands(u, far))
        return 0.0;
    // Back along the way, so many times as far as it goes, by steps no wider than a hand.
    const float reach = 2.0;
    const int steps = clamp(int(ceil(reach * far / 14.0)), 2, 28);
    float free = 0.0;
    [loop] for (int i = 1; i <= steps; ++i)
    {
        const float at = reach * i / steps;
        if (stands(u - g * at, far))
        {
            float on = at;
            [unroll] for (int k = 0; k < 4; ++k)
            {
                const float mid = 0.5 * (free + on);
                if (stands(u - g * mid, far))
                    on = mid;
                else
                    free = mid;
            }
            return max(0.5 * (free + on) / reach, 1e-3);
        }
        free = at;
    }
    return 1.0;
}
float4 sharp(float2 u)
{
    // Catmull-Rom in five samples: a bilinear one would blur each picture shown between.
    const float2 at = u * size, c = floor(at - 0.5) + 0.5, f = at - c;
    const float2 w0 = f * (-0.5 + f * (1.0 - 0.5 * f)), w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    const float2 w2 = f * (0.5 + f * (2.0 - 1.5 * f)), w3 = f * f * (-0.5 + 0.5 * f);
    const float2 w12 = w1 + w2, a = (c - 1.0) / size, b = (c + w2 / w12) / size, d = (c + 2.0) / size;
    float4 sum = picture.SampleLevel(linearClamp, float2(b.x, a.y), 0.0) * (w12.x * w0.y);
    sum += picture.SampleLevel(linearClamp, float2(a.x, b.y), 0.0) * (w0.x * w12.y);
    sum += picture.SampleLevel(linearClamp, b, 0.0) * (w12.x * w12.y);
    sum += picture.SampleLevel(linearClamp, float2(d.x, b.y), 0.0) * (w3.x * w12.y);
    sum += picture.SampleLevel(linearClamp, float2(b.x, d.y), 0.0) * (w12.x * w3.y);
    return max(sum / (w12.x * (w0.y + w12.y + w3.y) + w12.y * (w0.x + w3.x)), 0.0);
}
float4 turned(float4 pos : SV_Position) : SV_Target
{
    const float2 u = pos.xy / size;
    const float part = beside(u);
    if (part <= 0.0)
        return picture.Load(int3(pos.xy, 0));
    // Which place of the picture comes here: sought from what is here now, and from what is far away.
    float2 a = u, b = u - part * way(u, 0.0);
    float2 ga = part * way(a, depth_at(a)), gb = part * way(b, depth_at(b));
    [unroll] for (int i = 0; i < 2; ++i)
    {
        a = u - ga;
        b = u - gb;
        ga = part * way(a, depth_at(a));
        gb = part * way(b, depth_at(b));
    }
    const float2 ea = (a + ga - u) * size, eb = (b + gb - u) * size;
    const bool is_a = length(ea) < 1.0 + 0.15 * length(ga * size), is_b = length(eb) < 1.0 + 0.15 * length(gb * size);
    // The nearer of two. Neither: it was behind something, and what is beside that stays there.
    float2 from = u;
    if (is_a && (!is_b || depth_at(a) >= depth_at(b)))
        from = a;
    else if (is_b)
        from = b;
    // At the edges what there is goes out to them, less and less.
    float2 by = u - from;
    by *= saturate((by > 0.0 ? u : 1.0 - u) / (4.0 * max(abs(by), 1e-6)));
    if (all(abs(by * size) < 0.02))
        return picture.Load(int3(pos.xy, 0));
    return sharp(u - by);
}
"#;

const VIEWS: u32 = 32;

struct Pass {
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    next: AtomicU32,
    root: ID3D12RootSignature,
    made: Mutex<Vec<(i32, Option<ID3D12PipelineState>)>>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| Pass::new(device).inspect_err(|e| tracing::warn!("turning: no pictures between MVFG's: {e}")).ok()).as_ref()
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        let range = D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: 2,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: 0,
        };
        let params = [
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 1, pDescriptorRanges: &range },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: 0, Num32BitValues: CONSTANTS },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
        ];
        let sampler = D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
            MaxLOD: f32::MAX,
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            ..Default::default()
        };
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            NumStaticSamplers: 1,
            pStaticSamplers: &sampler,
            Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
        };
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        // SAFETY: the description points at the live parameters, range and sampler; the blob's bytes are used before it is
        // dropped; plain heap creation and queries.
        unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
            let views: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: 2 * VIEWS,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            Ok(Pass {
                cpu: views.GetCPUDescriptorHandleForHeapStart().ptr,
                gpu: views.GetGPUDescriptorHandleForHeapStart().ptr,
                step: device.GetDescriptorHandleIncrementSize(kind),
                views,
                next: AtomicU32::new(0),
                root,
                made: Mutex::default(),
            })
        }
    }

    fn pipeline(&self, device: &ID3D12Device, format: DXGI_FORMAT) -> Option<ID3D12PipelineState> {
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, pipeline)) = made.iter().find(|m| m.0 == format.0) {
            return pipeline.clone();
        }
        let pipeline = self.make(device, format).inspect_err(|e| tracing::warn!("turning: no pictures between MVFG's: {e}")).ok();
        made.push((format.0, pipeline.clone()));
        pipeline
    }

    fn make(&self, device: &ID3D12Device, format: DXGI_FORMAT) -> windows::core::Result<ID3D12PipelineState> {
        use windows::core::s;
        let vs = crate::host::compile(SOURCE, s!("corner"), s!("vs_5_1"))?;
        let ps = crate::host::compile(SOURCE, s!("turned"), s!("ps_5_1"))?;
        let code = |bytes: &[u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() };
        let mut blending = D3D12_BLEND_DESC::default();
        blending.RenderTarget[0].RenderTargetWriteMask = D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8;
        let mut targets = [DXGI_FORMAT_UNKNOWN; 8];
        targets[0] = format;
        // SAFETY: the description points at live data through the call.
        unsafe {
            device.CreateGraphicsPipelineState(&D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&self.root),
                VS: code(&vs[..]),
                PS: code(&ps[..]),
                BlendState: blending,
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                RTVFormats: targets,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            })
        }
    }
}

/// Whether what draws them is there for a buffer of `format`; the first call makes it.
pub(crate) fn ready(device: &ID3D12Device, format: DXGI_FORMAT) -> bool {
    pass(device).is_some_and(|pass| pass.pipeline(device, format).is_some())
}

/// Records into `list`, one of ours, the draw of `picture` turned on into all of `back`, a render target of `format`; both
/// textures readable by pixel shaders. False: nothing was drawn.
pub(crate) fn record(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    (back, format): (&ID3D12Resource, DXGI_FORMAT),
    (picture, viewed): (&ID3D12Resource, DXGI_FORMAT),
    depths: &ID3D12Resource,
    turn: &Turn,
) -> bool {
    let Some(pass) = pass(&host.device) else { return false };
    let Some(pipeline) = pass.pipeline(&host.device, format) else { return false };
    let target = host.rtv(0, Some(back), None);
    let slot = pass.next.fetch_add(1, Relaxed) % VIEWS * 2;
    let [width, height] = turn.size;
    // SAFETY: an open list; two slots of our heap; live resources and objects (the pass's own live as long as the process).
    unsafe {
        for (at, (of, format)) in [(picture, viewed), (depths, DXGI_FORMAT_R16_FLOAT)].into_iter().enumerate() {
            let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, ..Default::default() },
                },
            };
            let cpu = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + ((slot + at as u32) * pass.step) as usize };
            host.device.CreateShaderResourceView(of, Some(&view), cpu);
        }
        list.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        list.SetGraphicsRootSignature(&pass.root);
        list.SetPipelineState(&pipeline);
        list.SetGraphicsRootDescriptorTable(0, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu + u64::from(slot * pass.step) });
        list.SetGraphicsRoot32BitConstants(1, CONSTANTS, std::ptr::from_ref(turn).cast(), 0);
        list.OMSetRenderTargets(1, Some(&target), false, None);
        list.RSSetViewports(&[D3D12_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: width, Height: height, MinDepth: 0.0, MaxDepth: 1.0 }]);
        list.RSSetScissorRects(&[RECT { left: 0, top: 0, right: width as i32, bottom: height as i32 }]);
        list.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY(4));
        list.DrawInstanced(3, 1, 0, 0);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shows an even turn, MVFG's pictures every 16.7 ms, on beats `step` apart: when each was shown and where it looked.
    fn shown(step: Duration, speed: f64, busy: impl Fn(usize) -> bool) -> Vec<(f64, f64, bool)> {
        let start = Instant::now();
        let (every, mut beat, mut out) = (1.0 / 60.0, Beat::default(), Vec::new());
        let look = |k: usize| [k as f64 * every * speed, 0.0];
        let when = |k: usize| start + Duration::from_secs_f64(k as f64 * every);
        let (mut k, mut stands) = (0, Stands { look: look(0), at: start, shown: None });
        for tick in 0..20_000 {
            let now = start + Duration::from_micros(50 * tick);
            if now >= when(k + 1) {
                k += 1;
                stands = Stands { look: look(k), at: when(k), shown: None };
            }
            if let Do::Show(by) = beat.next(now, step, stands, Some((when(k + 1), look(k + 1))), busy(out.len()), Duration::ZERO, None) {
                out.push(((now - start).as_secs_f64(), stands.look[0] + by[0], stands.shown.is_none()));
                stands.shown = Some(by);
            }
        }
        out
    }

    /// A camera that turns evenly is seen to at every rate: the steps are even, and at each the camera is where it is by then.
    #[test]
    fn a_turn_is_shown_on_an_even_beat() {
        for hz in [90.0, 100.0, 120.0, 144.0, 200.0] {
            let out = shown(Duration::from_secs_f64(1.0 / hz), 2.0, |_| false);
            assert!((out.len() as f64 - hz).abs() <= 2.0, "{hz}: {}", out.len());
            for w in out[2..].windows(2) {
                assert!((w[1].0 - w[0].0 - 1.0 / hz).abs() < 1.2e-4, "{hz}: {w:?}");
            }
            assert!(out.iter().all(|(at, look, _)| (look - 2.0 * at).abs() < 3e-4), "{hz}");
            // None of MVFG's own is left out.
            assert!(out.iter().filter(|o| o.2).count() >= 59, "{hz}");
        }
    }

    /// With the card behind MVFG's own are still shown, and nothing between them.
    #[test]
    fn with_the_card_behind_only_mvfgs_own_are_shown() {
        let out = shown(Duration::from_millis(5), 2.0, |_| true);
        assert!(out.iter().all(|o| o.2) && (59..=61).contains(&out.len()), "{}", out.len());
    }

    /// Long calls make it slower and end it, one does not; short ones bring it back step by step, not at once.
    #[test]
    fn the_beat_goes_by_the_calls() {
        let (mut calls, mut now) = (Calls { mean: 3_000.0, level: FIRST, since: 0, rests: 0, climbs: 0, climbed: false, long: 0 }, 100_000_000);
        let mut call = |ms: &dyn Fn(usize) -> f64, seconds: f64| {
            let mut turned = 0;
            for _ in 0..(seconds * 60.0) as u32 {
                now += 16_667;
                turned += u32::from(calls.next(now, ms(calls.level) * 1e3));
            }
            (calls.level, turned)
        };
        assert_eq!(call(&|_| 3.0, 30.0), (FIRST, 0));
        assert_eq!(call(&|_| 50.0, 0.02).0, FIRST);
        assert_eq!(call(&|_| 0.5, 1.0).0, FIRST);
        assert_eq!(call(&|_| 0.5, 60.0).0, 0);
        assert_eq!(call(&|_| 12.0, 12.0).0, RESTS);
        assert_eq!(call(&|_| 4.0, 60.0).0, RESTS);
        // A card that bears the third of them alone: it finds it, and stays there nearly all the time.
        let bears = |level: usize| if level < 2 { 9.0 } else { 1.0 };
        call(&bears, 60.0);
        let (level, turned) = call(&bears, 600.0);
        assert!(level == 2 && turned <= 10, "{level} {turned}");
        // Now long, now short, second by second: hardly ever another way.
        let mut to_and_fro = |seconds: usize| (0..seconds).map(|n| call(&|_| if n % 2 == 0 { 12.0 } else { 1.0 }, 1.0).1).sum::<u32>();
        let turned = [to_and_fro(120), to_and_fro(600), to_and_fro(600)];
        println!("other beats in 2, 10 and 10 minutes: {turned:?}");
        assert!(turned[0] <= 10 && turned[1] <= 10 && turned[2] <= 6, "{turned:?}");
    }

    /// While the hand turns it, a picture goes by that; and right before MVFG's next none is shown between.
    #[test]
    fn it_goes_with_the_hand_and_leaves_room() {
        let (now, ms) = (Instant::now(), Duration::from_millis);
        let stands = |shown| Stands { look: [1.0, 0.0], at: now, shown };
        let coming = |after| Some((now + ms(after), [1.1, 0.0]));
        assert_eq!(Beat::default().next(now, ms(5), stands(None), coming(16), false, ms(3), Some((1.0, [0.03, 0.01]))), Do::Show([0.03, 0.01]));
        let half = Beat::default().next(now + ms(8), ms(5), stands(Some([0.0; 2])), coming(16), false, ms(3), Some((0.5, [0.03, 0.0])));
        assert!(matches!(half, Do::Show([by, _]) if (by - 0.04).abs() < 1e-9), "{half:?}");
        assert_eq!(Beat::default().next(now + ms(14), ms(5), stands(Some([0.0; 2])), coming(16), false, ms(3), None), Do::Wait(ms(5)));
    }

    /// A camera that stands: each picture once, at its time.
    #[test]
    fn a_camera_that_stands_has_no_beat() {
        let out = shown(Duration::from_millis(5), 0.0, |_| false);
        assert!(out.iter().all(|o| o.2 && o.1 == 0.0) && (59..=61).contains(&out.len()));
        assert!(out.iter().enumerate().all(|(k, o)| (o.0 - k as f64 / 60.0).abs() < 1.2e-4));
    }

    /// Nothing known of the next picture: the one that stands is shown once more at the most, and never turned back.
    #[test]
    fn without_a_next_picture_it_rests() {
        let (now, mut beat) = (Instant::now(), Beat::default());
        let ms = Duration::from_millis;
        let stands = |shown| Stands { look: [0.0; 2], at: now, shown };
        assert_eq!(beat.next(now, ms(5), stands(None), Some((now + ms(16), [0.1, 0.0])), false, Duration::ZERO, None), Do::Show([0.0; 2]));
        let by = [0.03, 0.0];
        assert_eq!(beat.next(now + ms(5), ms(5), stands(Some(by)), None, false, Duration::ZERO, None), Do::Rest);
    }

    /// What is far away goes across the picture as the camera turns, and what the camera goes round does not.
    #[test]
    fn a_picture_turns_about_what_the_camera_goes_round() {
        let (sx, sy, near) = (1.19f64, 2.12f64, 0.1f64);
        let to_clip: M4 = [[sx, 0.0, 0.0, 0.0], [0.0, sy, 0.0, 0.0], [0.0, 0.0, 0.0, -1.0], [0.0, 0.0, near, 0.0]];
        let from_clip: M4 = [[1.0 / sx, 0.0, 0.0, 0.0], [0.0, 1.0 / sy, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0 / near], [0.0, 0.0, -1.0, 0.0]];
        let around = [-0.4, 0.2, -3.0];
        let views = Views { looks: vec![[1.0, 0.3]], lacks: vec![], around, to_clip, from_clip, planes: [0.1, 1e7], depth_inverted: true };
        let turn = views.turn(0, [0.01, 0.0], [2560, 1440]).unwrap();
        let goes = |v: [f64; 3]| {
            let clip = [sx * v[0], sy * v[1], near, -v[2]].map(|c| (c / -v[2]) as f32);
            let c = turn.to.map(|m| (0..4).map(|i| m[i] * clip[i]).sum::<f32>());
            [(c[0] / c[2] - clip[0]) * 1280.0, (c[1] / c[2] - clip[1]) * 720.0]
        };
        let stands = goes(around);
        assert!(stands[0].abs() < 0.05 && stands[1].abs() < 0.05, "{stands:?}");
        // (To the left: the world goes to the right, by 0.01 of a radian less what the look up takes.)
        let far = goes([0.0, 0.0, -1000.0]);
        assert!((12.0..16.0).contains(&far[0]), "{far:?}");
    }
}
