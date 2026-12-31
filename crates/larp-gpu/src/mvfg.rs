//! The layer's own frame generation from the title's motion vectors and depth: the third of [`crate::dlssfg`]'s
//! generators, beside NVIDIA's and AMD's. It needs neither vendor's runtime, so it runs on any card, and it generates
//! one to three frames to each of the title's (2x to 4x).
//!
//! From Larp-Navi (kazin1898/Larp-Navi, GPL-3.0-or-later), where Yve added it (8f9b63f). B's texels are carried to the time being generated (the nearest
//! wins a place), the gaps that leaves get their motion from a pyramid fill checked against A's own motion, and each
//! pixel of the generated frame is taken from A and B where both see it, from the one that does where only one does,
//! and from the same place in both where the title's motion does not describe what is shown (shading that stays in
//! place on screen, text outside the interface plane).
//!
//! It is given what FSR's generation is given ([`Frame`]) and keeps the rest itself: the frame before's picture,
//! depth and motion vectors, copied at the end of each generation into textures of its own. The first frame after it
//! is made, or after a reset, has no frame before: the generated frames are the title's picture.
//!
//! The passes are recorded on [`crate::dlssfg`]'s list, with a root signature, pipelines and a shader-visible heap of
//! their own; the shaders are compiled by `D3DCompile` when the first context is made (`crate::host::compile`,
//! cs_5_1). A failure there makes no context, and [`crate::dlssfg`] says why. That took 5 to 40 s the
//! first time, inside the title's present: they are made at the start where MVFG is the player's choice ([`warm`]), and
//! on a thread of ours else ([`ready`]; `LARP_MVFG_MAKE_ASIDE=0`: in that present).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::host::transition;

const SOURCE: &str = include_str!("mvfg.hlsl");

/// The most frames generated to one of the title's.
pub(crate) const MOST: u32 = 3;

/// Pyramid levels below the render size (7 textures in all).
const LEVELS: usize = 6;

/// Descriptors in one generated frame's table: t0-t6, then u0 (dilated motion), u1 (keys), u2-u8 (the levels),
/// u9 (the output).
const TABLE: u32 = 17;
const SRVS: u32 = 7;

/// Tables in our heap, used as a ring: each lasts until its list has run.
const TABLES: u32 = 96;

/// Whether the camera (`to_earlier`, [`packed`]) turned by more than a tenth of the picture since the frame before,
/// about something close and without going far: only then may the vectors be lost. Driving on, the car would split.
fn turned(to_earlier: &[[f32; 4]; 3], render: [u32; 2], planes: [f32; 2], depth_inverted: bool, around: f32) -> bool {
    let [x, y, w] = to_earlier;
    let far = if depth_inverted { 0.0 } else { 1.0 };
    let of = |row: &[f32; 4]| row[2] * far + row[3];
    let near = planes[0].min(planes[1]);
    // (As the shader has it: by what is known of it, before what this one frame says.)
    let close = if around > 0.0 { around < 4.0 } else { x[2].hypot(y[2]) * near < 4.0 * x[3].hypot(y[3]) };
    // (The middle of the picture, and half of it is one in clip space. Turned right round, it is behind the camera.)
    let turn = (of(x) / of(w) * render[0] as f32).hypot(of(y) / of(w) * render[1] as f32) / 2.0;
    (of(w) < 1e-4 || turn > 0.1 * render[0] as f32) && close && w[2].abs() * near < 3.0
}

/// The constants' 32-bit values (`Constants` in the shader).
const CONSTANTS: u32 = 61;
/// What the keys' buffer holds behind the keys: whether the camera is told, B's and A's way to the time generated, and
/// two words each for 8 x 8 blocks of A's texels, and 8 x 8 (twice) and 16 x 16 ones of the picture (`a_used` and on in
/// the shader).
fn keys_more(render: [u32; 2], size: [u32; 2]) -> u32 {
    let blocks = |s: [u32; 2], of: u32| s[0].max(1).div_ceil(of) * s[1].max(1).div_ceil(of);
    1 + 24 + 2 * (2 * blocks(render, 8) + 2 * blocks(size, 8) + blocks(size, 16)) + blocks(render, 2) + 1 + 4 * blocks(size, 8) + 1 + 5 + 12 + 2
}

/// The passes, by the shader's PASS number.
const CLEAR: usize = 0;
const PREP: usize = 1;
const KEYS: usize = 2;
const SCATTER: usize = 3;
const DOWN: usize = 4;
const UP: usize = 5;
/// Most pixels of the generated frame, those that need more work, and before them, once, where text may stand and does.
const RESOLVE: usize = 6;
const REST: usize = 7;
const STANDING: usize = 8;
const TEXT: usize = 9;
/// And how bright the world is, coarsely.
const LIGHT: usize = 10;
/// And by how much what comes from either frame is brighter at the time generated.
const GAIN: usize = 11;
/// And the player over the picture, in a flick of the camera alone.
const PLAYER: usize = 12;
/// And, last, what there is spread to the edges that a camera turned on uncovers ([`uncovered`]).
const SPREAD: usize = 13;
/// How deep each made picture is ([`Frame::depths`]).
const DEPTHS: usize = 14;
const PASSES: usize = 15;
/// Before all others where the view is narrow: whether it is one through a scope, and how much larger that shows it.
const LENS: usize = 15;
/// And before that: where the scope's cross is in both frames, and each without it.
const CROSS: usize = 16;
const CLEAN: usize = 17;

// The shader's flags.
const F_DEPTH_INVERTED: u32 = 1;
const F_SHOW_B: u32 = 4;
const F_BARE: u32 = 512;
const F_CAMERA: u32 = 1024;
const F_OLDER: u32 = 16384;
const F_CURVE: u32 = 65536;
const F_CROSS: u32 = 131_072;
const F_PANES: u32 = 524_288;
const F_ROAD: u32 = 2_097_152;
const F_LATE: u32 = 8_388_608;

/// The rules turned off for comparing, as the shader's flag bits: `LARP_MVFG_OFF`, names separated by commas
/// (nogap, noedge, noshade, nocore, noboth, nofringe, nopath, nostill, nosharp, noexact, noflick, nowide, nowheel, and nocamera, [`camera_on`]), and `mvflip` for vectors that point the other way.
fn switches() -> u32 {
    static FLAGS: OnceLock<u32> = OnceLock::new();
    *FLAGS.get_or_init(|| {
        let Ok(list) = std::env::var("LARP_MVFG_OFF") else { return 0 };
        let mut flags = 0;
        for name in list.split(',').map(str::trim) {
            flags |= match name {
                "nogap" => 8,
                "noedge" => 16,
                "noshade" => 32,
                "nocore" => 64,
                "noboth" => 128,
                "mvflip" => 256,
                "nopath" => 2048,
                "nostill" => 4096,
                "nosharp" => 8192,
                "noexact" => 32768,
                "nofringe" => 0x8000_0000,
                "noflick" => 0x4_0000,
                "nowide" => 0x10_0000,
                "nowheel" => 0x40_0000,
                // ([`lens_on`])
                "nolens" => 0,
                _ => 0,
            };
        }
        if flags != 0 {
            tracing::info!(flags = format_args!("{flags:#x}"), "MVFG frame generation: rules off by LARP_MVFG_OFF={list}");
        }
        flags
    })
}

/// The rules with a switch of their own, as the shader's flag bits: what lies on a window moves with the glass
/// (`LARP_MVFG_PANES`), and light and shadow on the road go by its look about a place (`LARP_MVFG_ROAD`). On; `0`: not.
fn panes_and_road() -> u32 {
    static PANES: OnceLock<bool> = OnceLock::new();
    static ROAD: OnceLock<bool> = OnceLock::new();
    let panes = crate::perf_flags::env_bool(&PANES, "LARP_MVFG_PANES", "MVFG frame generation: dirt on a window moves with the glass");
    let road = crate::perf_flags::env_bool(&ROAD, "LARP_MVFG_ROAD", "MVFG frame generation: light on the road by its look about a place");
    (if panes { F_PANES } else { 0 }) | (if road { F_ROAD } else { 0 })
}

/// Whether the generation is given the title's camera (`LARP_MVFG_OFF=nocamera`: not).
pub(crate) fn camera_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !std::env::var("LARP_MVFG_OFF").is_ok_and(|list| list.split(',').any(|name| name.trim() == "nocamera")))
}

/// Whether a view through a scope is looked for (`LARP_MVFG_OFF=nolens`: not). Not where no pictures are made in one
/// ([`crate::fgscope`]): what is narrow there is a close-up.
fn lens_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    !crate::fgscope::told() && *ON.get_or_init(|| !std::env::var("LARP_MVFG_OFF").is_ok_and(|list| list.split(',').any(|name| name.trim() == "nolens")))
}

/// Whether a view of the vertical angle `fov` (radians) is as narrow as only scopes and close-ups have it: under 40
/// degrees across (that through a sniper rifle's scope has 32, the narrowest seen elsewhere in play 51).
pub(crate) fn narrow(fov: f32, size: [u32; 2]) -> bool {
    let across = (fov / 2.0).tan() * size[0] as f32 / size[1].max(1) as f32;
    fov > 0.0 && across > 0.0 && across < 20f32.to_radians().tan()
}

/// `Constants` in the shader.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Constants {
    rsz: [u32; 2],
    rsz_a: [u32; 2],
    osz: [u32; 2],
    vscale: [f32; 2],
    vscale_a: [f32; 2],
    t: f32,
    level: u32,
    flags: u32,
    near: f32,
    far: f32,
    of_a: u32,
    vsz: [u32; 2],
    vsz_a: [u32; 2],
    jitter: [f32; 2],
    jitter_a: [f32; 2],
    camera: Packed,
    camera_at: Packed,
    camera_older: Packed,
    /// The rows of the title's bars, of the picture before in the low half and of this one.
    bars: u32,
}
/// Of a matrix for row vectors the columns of x, y and w (z is not used; the root signature has room for just this).
type Packed = [[f32; 4]; 3];
fn packed(m: &[[f32; 4]; 4]) -> Packed {
    [0, 1, 3].map(|c| [0, 1, 2, 3].map(|r| m[r][c]))
}

type M4 = [[f64; 4]; 4];
const ONE: M4 = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
pub(crate) fn mul(a: &M4, b: &M4) -> M4 {
    [0, 1, 2, 3].map(|r| [0, 1, 2, 3].map(|c| (0..4).map(|k| a[r][k] * b[k][c]).sum()))
}
pub(crate) fn inverse(m: &M4) -> Option<M4> {
    let mut a = *m;
    let mut out = ONE;
    for i in 0..4 {
        let pivot = (i..4).max_by(|&x, &y| a[x][i].abs().total_cmp(&a[y][i].abs()))?;
        a.swap(i, pivot);
        out.swap(i, pivot);
        let d = a[i][i];
        if !d.is_finite() || d.abs() < 1e-14 {
            return None;
        }
        for c in 0..4 {
            a[i][c] /= d;
            out[i][c] /= d;
        }
        for r in (0..4).filter(|&r| r != i) {
            let f = a[r][i];
            for c in 0..4 {
                a[r][c] -= f * a[i][c];
                out[r][c] -= f * out[i][c];
            }
        }
    }
    Some(out)
}
/// The way from one frame's camera to another's: the matrix's logarithm, a power of the matrix being the camera on its way
/// there, turning evenly about what it turns about. None: it has no such way.
#[derive(Clone, Copy)]
struct Way(M4);
/// From the clip space of the camera at `t` of the way between two frames to that of the later, of the way from the earlier one's.
pub(crate) fn to_its_end(way: &[[f32; 4]; 4], t: f64) -> Option<M4> {
    Some(Way::new(way)?.at((1.0 - t) as f32, &[[0.0; 4]; 4]))
}
/// How often [`Way`] takes the root of a matrix before what is left is as good as straight.
const ROOTS: i32 = 14;
impl Way {
    fn new(m: &[[f32; 4]; 4]) -> Option<Way> {
        let mut whole = m.map(|r| r.map(f64::from));
        for _ in 0..ROOTS {
            // (Denman and Beavers' iteration.)
            let (mut y, mut z) = (whole, ONE);
            for _ in 0..12 {
                let (iy, iz) = (inverse(&y)?, inverse(&z)?);
                let mean = |a: &M4, b: &M4| [0, 1, 2, 3].map(|r| [0, 1, 2, 3].map(|c| (a[r][c] + b[r][c]) * 0.5));
                (y, z) = (mean(&y, &iz), mean(&z, &iy));
            }
            let (back, most) = (mul(&y, &y), whole.as_flattened().iter().fold(0.0f64, |a, v| a.max(v.abs())));
            let near = |(a, b): (&f64, &f64)| (a - b).abs() < 1e-4 * most;
            if !back.as_flattened().iter().zip(whole.as_flattened()).all(near) {
                return None;
            }
            whole = y;
        }
        let little = add(&whole, &ONE, -1.0);
        Some(Way(add(&little, &mul(&little, &little), -0.5).map(|r| r.map(|v| v * 2f64.powi(ROOTS)))))
    }
    /// The camera at `t`, 0 to 1, of the way, `bend` ([`bend`]) added.
    fn at(&self, t: f32, bend: &M4) -> M4 {
        let t = f64::from(t).clamp(0.0, 1.0);
        let part = 2f64.powi(-ROOTS);
        let little = add(&[[0.0; 4]; 4], &self.0, t * part);
        let little = add(&little, bend, t * (t - 1.0) * 0.5 * part);
        let mut m = add(&add(&ONE, &little, 1.0), &mul(&little, &little), 0.5);
        for _ in 0..ROOTS {
            m = mul(&m, &m);
        }
        m
    }
    /// Where it moves some points of the picture, near and far, each at first.
    fn moves(m: &M4, planes: [f32; 2], inverted: bool) -> [f64; 36] {
        let near = f64::from(planes[0].min(planes[1]));
        std::array::from_fn(|i| {
            let (x, y) = ([-0.7, 0.0, 0.7][i / 2 % 3], [-0.7, 0.7][i / 6 % 2]);
            let rz = [near / 6.0, near / 20.0, 0.0][i / 12];
            let p = [x, y, if inverted { rz } else { 1.0 - rz }, 1.0];
            let to = |c: usize| (0..4).map(|r| p[r] * m[r][c]).sum::<f64>();
            // (Its w is 1 on the far side of the projection's matrix, whatever its distance.)
            if i % 2 == 0 { to(0) - x * to(3) } else { to(1) - y * to(3) }
        })
    }
}
fn add(a: &M4, b: &M4, by: f64) -> M4 {
    [0, 1, 2, 3].map(|r| [0, 1, 2, 3].map(|c| a[r][c] + b[r][c] * by))
}
/// The way before, and what [`bend`] found of it: how it bent, and how much faster it was than the one before that.
#[derive(Clone, Copy)]
struct Before {
    way: Way,
    bends: M4,
    faster: f64,
}
/// How the camera's way bends: what this way has that the one before had not. A camera that shakes bends back at once: only
/// as far as it went on bending as before. Likewise what it is faster or slower (the frames' times say little of that alone).
/// And what the next is to know, and whether the way is a curve, and goes on as one.
fn bend(way: &Way, before: &Before, planes: [f32; 2], inverted: bool) -> (M4, Before, bool) {
    let dot = |a: &[f64; 36], b: &[f64; 36]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
    let seen = |m: &M4| Way::moves(m, planes, inverted);
    let (now, then) = (seen(&way.0), seen(&before.way.0));
    let faster = dot(&now, &then) / dot(&then, &then);
    let nothing = [[0.0; 4]; 4];
    if !(faster > 0.4 && faster < 2.5) {
        return (nothing, Before { way: *way, bends: nothing, faster: 1.0 }, false);
    }
    let bends = add(&way.0, &before.way.0, -faster);
    let (new, old) = (seen(&bends), seen(&before.bends));
    let share = dot(&new, &old) / dot(&new, &new);
    let share = if share.is_finite() { share.clamp(0.0, 1.0) } else { 0.0 };
    // (Not of a flick: there one frame says nothing of the next.)
    let (a, b) = (faster - 1.0, before.faster - 1.0);
    let sure = ((0.5 - a.abs()) / 0.2).clamp(0.0, 1.0);
    let bent = add(&nothing, &bends, share * sure);
    let quicker = if a * b > 0.0 { sure * a.signum() * a.abs().min(b.abs()) } else { 0.0 };
    // (Of the picture's half: a bend to be seen at all.)
    let much = dot(&new, &new) > 36.0 * 0.002 * 0.002;
    (add(&bent, &before.way.0, quicker), Before { way: *way, bends, faster }, much && share > 0.5)
}
const _: () = assert!(size_of::<Constants>() == CONSTANTS as usize * 4);

/// What one generation is given.
pub(crate) struct Frame<'a> {
    /// Our copies of the frame's depth and motion vectors, in the state of a shader's read outside the pixel stage.
    pub depth: &'a ID3D12Resource,
    pub vectors: &'a ID3D12Resource,
    /// The title's picture, in the same state; and the generated ones' textures, in the state of unordered access.
    /// Each is left as it was.
    pub picture: &'a ID3D12Resource,
    /// The picture without the title's interface, where that is drawn into it ([`crate::hudless`]), in the same state:
    /// the frames are generated from it, and the interface goes over them where it is in `picture`.
    pub hudless: Option<&'a ID3D12Resource>,
    pub outputs: &'a [ID3D12Resource],
    /// Their moments, 0 the picture before and 1 this one; `None`: at even steps.
    pub phases: Option<&'a [f32]>,
    /// The rows a black bar of the title's covers at the top of `picture`, and as many at the bottom ([`crate::fgbars`]);
    /// 0: none.
    pub bars: u32,
    pub size: [u32; 2],
    pub format: DXGI_FORMAT,
    /// The part of the depth and motion vectors in use, and the vectors' scale to its pixels.
    pub render: [u32; 2],
    pub vectors_size: [u32; 2],
    pub vectors_scale: [f32; 2],
    /// The two plane distances, in the title's order.
    pub planes: [f32; 2],
    pub depth_inverted: bool,
    /// The jitter the depth and motion vectors were drawn with, as the upscaler is given it, in render pixels.
    pub jitter: [f32; 2],
    /// The title's camera: this frame's clip space without jitter to that of the frame before, and back (a row vector
    /// times the matrix).
    pub camera: Option<[[[f32; 4]; 4]; 2]>,
    /// For each of `outputs`, from the clip space of the camera at its moment to that of the one it is to be seen from
    /// ([`crate::latecam`]); none: from the camera at its moment.
    pub turns: &'a [[[f64; 4]; 4]],
    /// What fills them where neither frame shows what is there, if something does: only with `depths`.
    pub fill: Option<&'a dyn Fill>,
    /// For each of `outputs` a texture that is left with how deep it is ([`crate::betweens`]), in the state of unordered
    /// access; or none.
    pub depths: &'a [ID3D12Resource],
    /// How far off what the title's camera goes round is, metres, where that is known ([`crate::latecam`]); else 0.
    pub around: f32,
    /// The view is a narrow one ([`narrow`]): it may be one through a scope.
    pub narrow: bool,
    pub reset: bool,
}

/// The root signature, the pipelines and the heap, made once for the run.
struct Shared {
    root: ID3D12RootSignature,
    pipelines: Vec<ID3D12PipelineState>,
    /// The passes from [`RESOLVE`] on for a linear HDR picture, made for the first context of one.
    hdr: OnceLock<Result<Vec<ID3D12PipelineState>, String>>,
    /// All passes and [`LENS`] for a narrow view, for a picture that is a linear HDR one or not; made on a thread of their own.
    lens: [OnceLock<Result<Vec<ID3D12PipelineState>, String>>; 2],
    lens_asked: [AtomicBool; 2],
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    next: AtomicU32,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Shared {}
// SAFETY: as above.
unsafe impl Sync for Shared {}

static SHARED: OnceLock<Result<Shared, String>> = OnceLock::new();

fn shared(device: &ID3D12Device) -> Result<&'static Shared, String> {
    SHARED.get_or_init(|| caught(|| Shared::new(device))).as_ref().map_err(Clone::clone)
}

/// What `make` gives; a panic in it is a failure like another, kept, not tried again in a present, and no crash of the game's.
fn caught<T>(make: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    larp_core::caught::run(make).unwrap_or_else(|said| Err(format!("a panic as its passes were made: {said}")))
}

/// The passes for a picture that is a linear HDR one or not, made where they are not there yet.
fn passes(device: &ID3D12Device, hdr: bool) -> Result<&'static Shared, String> {
    let shared = shared(device)?;
    if hdr {
        let make = || (RESOLVE..PASSES).map(|pass| pipeline(device, &shared.root, pass, true, false)).collect();
        shared.hdr.get_or_init(|| caught(make)).as_ref().map_err(Clone::clone)?;
    }
    Ok(shared)
}

/// Whether [`passes`] has nothing left to compile.
fn settled(shared: Option<&Result<Shared, String>>, hdr: bool) -> bool {
    match shared {
        Some(Ok(shared)) => !hdr || shared.hdr.get().is_some(),
        Some(Err(_)) => true,
        None => false,
    }
}

/// Makes the passes at the start where the player has chosen MVFG by name (`crate::ours::warm`): whether it did. Those of an
/// HDR picture are left to its first context, as no picture is there yet to say so.
pub(crate) fn warm(device: &ID3D12Device) -> bool {
    crate::dlssfg::named_mvfg() && passes(device, false).is_ok()
}

/// Whether the passes are made on a thread of ours (`LARP_MVFG_MAKE_ASIDE`, `0`: in the present that first needs them).
pub(crate) fn aside_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "LARP_MVFG_MAKE_ASIDE", "MVFG frame generation's passes made on a thread of their own")
}

/// Whether [`Context::make`] for pictures of `format` has nothing left to compile. If not, a thread of ours is at it,
/// and this is asked again at the next present. The thread only compiles and makes pipelines: it touches no list and no
/// queue. Where it could not run or did not come through, the answer is yes: [`Context::make`] does it, as without it.
pub(crate) fn ready(format: DXGI_FORMAT) -> bool {
    static ASIDE: crate::fgaside::Aside<bool, ()> = crate::fgaside::Aside::new();
    let hdr = is_hdr(format);
    settled(SHARED.get(), hdr)
        || made_aside(&ASIDE, hdr, move || {
            // Below the title's threads, as `crate::ours::warm`.
            // SAFETY: a plain call on our own thread.
            unsafe {
                use windows::Win32::System::Threading::*;
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            }
            // (A failure is kept, and told by `Context::make`.)
            crate::host::host().map(|host| drop(passes(&host.device, hdr)))
        })
}

/// Whether `make` has run on its thread, or could not; begun by the first call.
fn made_aside(aside: &'static crate::fgaside::Aside<bool, ()>, hdr: bool, make: impl FnOnce() -> Option<()> + Send + 'static) -> bool {
    matches!(aside.ask(hdr, make), crate::fgaside::Asked::Done(_))
}

fn pipeline(device: &ID3D12Device, root: &ID3D12RootSignature, pass: usize, hdr: bool, lens: bool) -> Result<ID3D12PipelineState, String> {
    let (number, rest) = match pass {
        LENS => (11, ""),
        CROSS => (12, ""),
        CLEAN => (13, ""),
        SPREAD => (14, ""),
        DEPTHS => (15, ""),
        REST => (RESOLVE, "#define REST\n"),
        PLAYER => (RESOLVE, "#define PLAYER\n"),
        STANDING => (7, ""),
        TEXT => (8, ""),
        LIGHT => (9, ""),
        GAIN => (10, ""),
        _ => (pass, ""),
    };
    let lens = if lens { "#define LENS\n" } else { "" };
    let source = format!("#define PASS {number}\n#define HDR {hdr}\n{lens}{rest}{SOURCE}");
    let code = crate::host::compile(&source, windows::core::s!("main"), windows::core::s!("cs_5_1"))
        .map_err(|e| format!("its pass {pass} did not compile ({e})"))?;
    // SAFETY: the description points at the live code and root signature through the call.
    unsafe {
        device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
            ..Default::default()
        })
    }
    .map_err(|e| format!("its pass {pass}'s pipeline ({e})"))
}

/// Whether a picture of `format` is a linear HDR one.
fn is_hdr(format: DXGI_FORMAT) -> bool {
    read_format(format) == DXGI_FORMAT_R16G16B16A16_FLOAT
}

impl Shared {
    /// The pipeline of `pass` for a picture that is a linear HDR one or not.
    fn pipeline(&self, pass: usize, hdr: bool) -> &ID3D12PipelineState {
        match self.hdr.get() {
            Some(Ok(own)) if hdr && pass >= RESOLVE => &own[pass - RESOLVE],
            _ => &self.pipelines[pass],
        }
    }

    /// Those for a narrow view, once they are there; the first call has them made.
    fn lens(&'static self, device: &ID3D12Device, hdr: bool) -> Option<&'static [ID3D12PipelineState]> {
        let which = usize::from(hdr);
        if !self.lens_asked[which].swap(true, Relaxed) {
            let device = device.clone();
            let made = std::thread::Builder::new().name("mvfg scope".to_owned()).spawn(move || {
                // Below the title's threads, as [`ready`].
                // SAFETY: a plain call on our own thread.
                unsafe {
                    use windows::Win32::System::Threading::*;
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
                }
                let started = std::time::Instant::now();
                let all = caught(|| (0..=CLEAN).map(|pass| pipeline(&device, &self.root, pass, hdr, true)).collect::<Result<Vec<_>, _>>());
                match &all {
                    Ok(_) => tracing::info!(ms = started.elapsed().as_millis() as u64, "MVFG frame generation: the passes for a view through a scope compiled"),
                    Err(e) => tracing::warn!("MVFG frame generation: a view through a scope is taken as any other: {e}"),
                }
                let _ = self.lens[which].set(all);
            });
            if let Err(e) = made {
                tracing::warn!("MVFG frame generation: a view through a scope is taken as any other: no thread ({e})");
            }
        }
        self.lens[which].get()?.as_ref().ok().map(Vec::as_slice)
    }

    fn new(device: &ID3D12Device) -> Result<Shared, String> {
        let range = |kind, count, at| D3D12_DESCRIPTOR_RANGE {
            RangeType: kind,
            NumDescriptors: count,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: at,
        };
        let ranges = [
            range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, SRVS, 0),
            range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, TABLE - SRVS, SRVS),
        ];
        let params = [
            crate::host::root_param_constants(0, CONSTANTS),
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                        NumDescriptorRanges: ranges.len() as u32,
                        pDescriptorRanges: ranges.as_ptr(),
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            },
        ];
        let sampler = D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
            MaxLOD: f32::MAX,
            ShaderRegister: 0,
            RegisterSpace: 0,
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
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
        // SAFETY: the description points at the live parameters, ranges and sampler; the blob's bytes are used
        // before it is dropped; plain heap creation and queries.
        let (root, views) = unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)
                .map_err(|e| format!("its root signature ({e})"))?;
            let blob = blob.ok_or("its root signature (no blob)")?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            let root: ID3D12RootSignature =
                device.CreateRootSignature(0, bytes).map_err(|e| format!("its root signature ({e})"))?;
            let views: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: kind,
                    NumDescriptors: TABLE * TABLES,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .map_err(|e| format!("its heap ({e})"))?;
            (root, views)
        };
        let started = std::time::Instant::now();
        let mut pipelines = Vec::with_capacity(PASSES);
        for pass in 0..PASSES {
            pipelines.push(pipeline(device, &root, pass, false, false)?);
        }
        tracing::info!(ms = started.elapsed().as_millis() as u64, "MVFG frame generation: {PASSES} passes compiled");
        // SAFETY: plain queries of a live heap and device.
        unsafe {
            Ok(Shared {
                cpu: views.GetCPUDescriptorHandleForHeapStart().ptr,
                gpu: views.GetGPUDescriptorHandleForHeapStart().ptr,
                step: device.GetDescriptorHandleIncrementSize(kind),
                views,
                root,
                pipelines,
                hdr: OnceLock::new(),
                lens: Default::default(),
                lens_asked: Default::default(),
                next: AtomicU32::new(0),
            })
        }
    }
}

/// What has more of the world than the two frames a picture is made of ([`Frame::fill`]).
pub(crate) trait Fill {
    /// The ways from its frames' clip spaces to that of picture `k`.
    fn ways(&self, k: usize) -> Vec<M4>;
    /// Records what fills picture `k`, which is, as its depth, open for unordered access before and after.
    /// `ends`: how far in from its edges the two frames have it ([`uncovered`]).
    fn record(&self, list: &ID3D12GraphicsCommandList, k: usize, ends: &[[f64; 2]; 4]);
}

/// The frame before: our copies of its picture, depth and motion vectors, the part of the latter in use and their
/// scale; `valid` once a generation has copied them.
struct History {
    picture: ID3D12Resource,
    depth: Option<ID3D12Resource>,
    vectors: Option<ID3D12Resource>,
    render: [u32; 2],
    vectors_size: [u32; 2],
    depth_inverted: bool,
    vectors_scale: [f32; 2],
    jitter: [f32; 2],
    /// Its camera, as [`Frame::camera`]'s first: its clip space to that of the frame before it.
    camera: Option<[[f32; 4]; 4]>,
    /// The way there from the one before it.
    way: Option<Before>,
    /// Its picture is the one without the interface.
    bare: bool,
    /// The rows of its bars.
    bars: u32,
    /// It and the one after it without the scope's cross, made at the first look through one; `Some(None)`: could not be.
    clean: Option<Option<[ID3D12Resource; 2]>>,
    /// A generated picture as [`SPREAD`] reads it, made at the first that needs it; `Some(None)`: could not be.
    spread: Option<Option<ID3D12Resource>>,
    /// By how much the last picture was spread.
    ends: Ends,
    /// It was made with the passes for a narrow view.
    lens: bool,
    valid: bool,
}

/// A frame generation context: for pictures of one size and format, and inputs of one render size at most.
pub(crate) struct Context {
    size: [u32; 2],
    format: DXGI_FORMAT,
    render: [u32; 2],
    dilated: ID3D12Resource,
    keys: ID3D12Resource,
    levels: Vec<ID3D12Resource>,
    level_size: Vec<[u32; 2]>,
    history: Mutex<History>,
    /// The card memory it took, in bytes.
    pub(crate) memory: u64,
}

// SAFETY: D3D12 objects are free-threaded; the history is behind its lock.
unsafe impl Send for Context {}
// SAFETY: as above.
unsafe impl Sync for Context {}

fn heap_default() -> D3D12_HEAP_PROPERTIES {
    D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() }
}

fn make_resource(desc: &D3D12_RESOURCE_DESC, state: D3D12_RESOURCE_STATES, what: &str) -> Result<ID3D12Resource, String> {
    let host = crate::host::host().ok_or("no host device")?;
    let heap = heap_default();
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation of a resource.
    unsafe { host.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, desc, state, None, &mut made) }
        .map_err(|e| format!("{what} could not be made ({e})"))?;
    let made = made.ok_or_else(|| format!("{what} could not be made"))?;
    crate::hostmem::committed(crate::hostmem::Pool::FrameGen, &heap, &made);
    Ok(made)
}

fn texture_desc(size: [u32; 2], format: DXGI_FORMAT, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size[0].max(1)),
        Height: size[1].max(1),
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: flags,
        ..Default::default()
    }
}

/// The state our history copies rest in: a shader's read outside the pixel stage, as the inputs.
const HISTORY_REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;

/// A format a shader can read a texture of `format` through: depth formats and typeless ones by their data.
pub(crate) fn read_format(format: DXGI_FORMAT) -> DXGI_FORMAT {
    match format {
        DXGI_FORMAT_D32_FLOAT | DXGI_FORMAT_R32_TYPELESS => DXGI_FORMAT_R32_FLOAT,
        DXGI_FORMAT_D32_FLOAT_S8X24_UINT | DXGI_FORMAT_R32G8X24_TYPELESS => DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS,
        DXGI_FORMAT_D24_UNORM_S8_UINT | DXGI_FORMAT_R24G8_TYPELESS => DXGI_FORMAT_R24_UNORM_X8_TYPELESS,
        DXGI_FORMAT_D16_UNORM | DXGI_FORMAT_R16_TYPELESS => DXGI_FORMAT_R16_UNORM,
        DXGI_FORMAT_R16G16_TYPELESS => DXGI_FORMAT_R16G16_FLOAT,
        DXGI_FORMAT_R32G32_TYPELESS => DXGI_FORMAT_R32G32_FLOAT,
        DXGI_FORMAT_R16G16B16A16_TYPELESS => DXGI_FORMAT_R16G16B16A16_FLOAT,
        DXGI_FORMAT_R8G8B8A8_TYPELESS => DXGI_FORMAT_R8G8B8A8_UNORM,
        DXGI_FORMAT_B8G8R8A8_TYPELESS => DXGI_FORMAT_B8G8R8A8_UNORM,
        DXGI_FORMAT_R10G10B10A2_TYPELESS => DXGI_FORMAT_R10G10B10A2_UNORM,
        other => other,
    }
}

/// A format the generated pictures can be written through (no sRGB storage).
pub(crate) fn write_format(format: DXGI_FORMAT) -> DXGI_FORMAT {
    match read_format(format) {
        DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => DXGI_FORMAT_R8G8B8A8_UNORM,
        DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => DXGI_FORMAT_B8G8R8A8_UNORM,
        other => other,
    }
}

pub(crate) fn render_motion_scale(scale: [f32; 2], render: [u32; 2], vectors: [u32; 2]) -> [f32; 2] {
    [0, 1].map(|i| {
        let v = if scale[i] == 0.0 { 1.0 } else { scale[i] };
        v * (render[i] as f32 / vectors[i].max(1) as f32)
    })
}

#[test]
fn motion_scale_is_in_depth_grid_pixels() {
    assert_eq!(render_motion_scale([1920.0, -1080.0], [960, 540], [1920, 1080]), [960.0, -540.0]);
    assert_eq!(render_motion_scale([960.0, -540.0], [960, 540], [960, 540]), [960.0, -540.0]);
    assert_eq!(render_motion_scale([0.0, 0.0], [960, 540], [960, 540]), [1.0, 1.0]);
}

impl Context {
    /// A context for pictures of `size` and `format`, from inputs of `render` at most.
    pub(crate) fn make(size: [u32; 2], format: DXGI_FORMAT, render: [u32; 2]) -> Result<Context, String> {
        let host = crate::host::host().ok_or("no host device")?;
        passes(&host.device, is_hdr(format))?;
        let uav = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        let state = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        let dilated = make_resource(&texture_desc(render, DXGI_FORMAT_R16G16B16A16_FLOAT, uav), state, "the dilated motion")?;
        let elements = u64::from(render[0].max(1)) * u64::from(render[1].max(1));
        let keys_desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: (elements + u64::from(keys_more(render, size))) * 4,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_UNKNOWN,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: uav,
            ..Default::default()
        };
        let keys = make_resource(&keys_desc, state, "the scatter keys")?;
        let mut levels = Vec::with_capacity(LEVELS + 1);
        let mut level_size = Vec::with_capacity(LEVELS + 1);
        let mut s = render;
        for l in 0..=LEVELS {
            if l > 0 {
                s = [s[0].div_ceil(2).max(1), s[1].div_ceil(2).max(1)];
            }
            levels.push(make_resource(&texture_desc(s, DXGI_FORMAT_R16G16B16A16_FLOAT, uav), state, "a motion level")?);
            level_size.push(s);
        }
        let picture = make_resource(&texture_desc(size, format, D3D12_RESOURCE_FLAG_NONE), HISTORY_REST, "the picture before")?;
        let memory = 8 * u64::from(render[0]) * u64::from(render[1]) * 2 + elements * 4 + 4 * u64::from(size[0]) * u64::from(size[1]);
        Ok(Context {
            size,
            format,
            render,
            dilated,
            keys,
            levels,
            level_size,
            history: Mutex::new(History {
                picture,
                depth: None,
                vectors: None,
                render: [0, 0],
                vectors_size: [0, 0],
                depth_inverted: false,
                vectors_scale: [0.0, 0.0],
                jitter: [0.0, 0.0],
                camera: None,
                way: None,
                bare: false,
                bars: 0,
                clean: None,
                spread: None,
                ends: Ends::default(),
                lens: false,
                valid: false,
            }),
            memory,
        })
    }

    /// Records the generation of `f.outputs.len()` frames between the frame before and `f`'s picture on `list`,
    /// at even steps; Err: what failed.
    pub(crate) fn generate(&self, list: &ID3D12GraphicsCommandList, f: &Frame, retired: &mut Vec<ID3D12Resource>) -> Result<(), String> {
        let host = crate::host::host().ok_or("no host device")?;
        let device = &host.device;
        let shared = shared(device)?;
        if f.size != self.size || f.format != self.format || f.render[0] > self.render[0] || f.render[1] > self.render[1] {
            return Err(format!(
                "the frame ({}x{} format {}, render {}x{}) does not fit the context",
                f.size[0], f.size[1], f.format.0, f.render[0], f.render[1]
            ));
        }
        // (None: the frame is only kept for the next one's.)
        let count = f.outputs.len().min(crate::fgrate::MOST);
        let mut history = self.history.lock().unwrap_or_else(|e| e.into_inner());
        // Our copies of the frame's depth and motion vectors for the next generation: like the inputs, made again
        // when theirs change.
        let like = |r: &ID3D12Resource| {
            // SAFETY: a live resource.
            let mut d = unsafe { r.GetDesc() };
            d.Alignment = 0;
            d.Flags &= D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
            d
        };
        let fits = |ours: &Option<ID3D12Resource>, theirs: &ID3D12Resource| {
            ours.as_ref().is_some_and(|o| {
                // SAFETY: live resources.
                let (a, b) = unsafe { (o.GetDesc(), theirs.GetDesc()) };
                (a.Width, a.Height, a.Format) == (b.Width, b.Height, b.Format)
            })
        };
        if !fits(&history.depth, f.depth) || !fits(&history.vectors, f.vectors) {
            let new_depth = make_resource(&like(f.depth), HISTORY_REST, "the depth before")?;
            let new_vectors = make_resource(&like(f.vectors), HISTORY_REST, "the motion vectors before")?;
            retired.extend(history.depth.replace(new_depth));
            retired.extend(history.vectors.replace(new_vectors));
            history.valid = false;
        }
        let (Some(depth_a), Some(vectors_a)) = (history.depth.clone(), history.vectors.clone()) else {
            return Err("no copies of the frame before".to_owned());
        };
        // The picture generated from: without the interface where there is one of the picture's kind.
        let hudless = f.hudless.filter(|h| {
            // SAFETY: a live resource.
            let d = unsafe { h.GetDesc() };
            (d.Width, d.Height, read_format(d.Format)) == (u64::from(f.size[0]), f.size[1], read_format(f.format))
        });
        let source = hudless.unwrap_or(f.picture);
        // (Between a picture with the interface and one without it that would move with the scene.)
        let show_b = !history.valid || f.reset || history.render != f.render || history.bare != hudless.is_some()
            || history.vectors_size != f.vectors_size || history.depth_inverted != f.depth_inverted;
        let mut flags = switches() | panes_and_road();
        if !f.turns.is_empty() {
            flags |= F_LATE;
        }
        if f.depth_inverted {
            flags |= F_DEPTH_INVERTED;
        }
        if show_b {
            flags |= F_SHOW_B;
        }
        if hudless.is_some() {
            flags |= F_BARE;
        }
        // Its way from each frame to the other.
        let way = f.camera.and_then(|c| Way::new(&c[1]));
        let camera = f.camera.filter(|_| way.is_some());
        let (bent, before, curve) = way.as_ref().zip(history.way.as_ref())
            .map_or(([[0.0; 4]; 4], way.map(|way| Before { way, bends: [[0.0; 4]; 4], faster: 1.0 }), false), |(way, before)| {
                let (bent, next, curve) = bend(way, before, f.planes, f.depth_inverted);
                (bent, Some(next), curve)
            });
        if camera.is_some() {
            flags |= F_CAMERA;
            if history.camera.is_some() {
                flags |= F_OLDER;
                if curve {
                    flags |= F_CURVE;
                }
            }
        }
        let bars = f.bars.min(f.size[1] / 4);
        let hdr = is_hdr(f.format);
        // (Asked for at the first narrow view, not before: they take longer to make than all others, and most players never
        // need them. Until they are there it is taken as any other.)
        let lens = if f.narrow && lens_on() { shared.lens(device, hdr) } else { None }.filter(|_| !show_b);
        // The scope's cross moves by itself: both frames are taken without it, and it is laid over what is made.
        let clean = if lens.is_some() && hudless.is_none() && !hdr && count != 0 {
            // (No room for them: the cross is left in the picture, and it is not tried again.)
            let clean = history.clean.get_or_insert_with(|| {
                let desc = texture_desc(f.size, write_format(f.format), D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
                let one = || make_resource(&desc, HISTORY_REST, "a picture without the scope's cross");
                one().and_then(|a| Ok([a, one()?])).inspect_err(|e| tracing::warn!("MVFG frame generation: a scope's cross moves with the scene: {e}")).ok()
            }).clone();
            if clean.is_some() {
                flags |= F_CROSS;
            }
            clean
        } else {
            None
        };
        let a_render = if show_b { f.render } else { history.render };
        let a_vectors_size = if show_b { f.vectors_size } else { history.vectors_size };
        let b_scale = render_motion_scale(f.vectors_scale, f.render, f.vectors_size);
        let a_scale = if show_b { b_scale } else { history.vectors_scale };
        let base = Constants {
            rsz: [f.render[0].max(1), f.render[1].max(1)],
            rsz_a: [a_render[0].max(1), a_render[1].max(1)],
            osz: f.size,
            vscale: b_scale,
            vscale_a: a_scale,
            t: 0.5,
            level: 0,
            flags,
            near: f.planes[0],
            far: f.planes[1],
            of_a: 0,
            vsz: f.vectors_size,
            vsz_a: a_vectors_size,
            jitter: f.jitter,
            jitter_a: if show_b { f.jitter } else { history.jitter },
            camera: camera.map_or_else(Default::default, |c| packed(&c[1])),
            camera_at: Default::default(),
            camera_older: history.camera.map_or_else(Default::default, |c| packed(&c)),
            bars: (if show_b { bars } else { history.bars }) | bars << 16,
        };

        // The tables: one per generated frame, alike but for the output.
        let first = shared.next.fetch_add(count as u32 + if clean.is_some() { 2 } else { 0 }, Relaxed);
        let srv = |resource: &ID3D12Resource, format: DXGI_FORMAT, at: D3D12_CPU_DESCRIPTOR_HANDLE| {
            let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: read_format(format),
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, ..Default::default() },
                },
            };
            // SAFETY: a live resource and a slot of our heap.
            unsafe { device.CreateShaderResourceView(resource, Some(&desc), at) };
        };
        let uav_tex = |resource: &ID3D12Resource, format: DXGI_FORMAT, at: D3D12_CPU_DESCRIPTOR_HANDLE| {
            let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 } },
            };
            // SAFETY: a live resource and a slot of our heap.
            unsafe { device.CreateUnorderedAccessView(resource, None::<&ID3D12Resource>, Some(&desc), at) };
        };
        let format_of = |r: &ID3D12Resource| {
            // SAFETY: a live resource.
            unsafe { r.GetDesc() }.Format
        };
        // (Behind those, two that make the frames without the scope's cross.)
        // (And of the made ones as [`SPREAD`] reads them. Not with the title's interface laid over them: it would go along.)
        let spread = if count == 0 || f.turns.is_empty() || show_b || hudless.is_some() || way.is_none() {
            None
        } else {
            history.spread.get_or_insert_with(|| {
                let desc = texture_desc(f.size, write_format(f.format), D3D12_RESOURCE_FLAG_NONE);
                make_resource(&desc, HISTORY_REST, "a picture to spread")
                    .inspect_err(|e| tracing::warn!("MVFG frame generation: what a turn uncovers at the edges is mirrored: {e}")).ok()
            }).clone()
        };
        let mut tables = Vec::with_capacity(count + 2);
        for k in 0..count + if clean.is_some() { 2 } else { 0 } {
            let slot = (first + k as u32) % TABLES * TABLE;
            let cpu = |at: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: shared.cpu + ((slot + at) * shared.step) as usize };
            let [a, b] = clean.as_ref().filter(|_| k < count).map_or([&history.picture, source], |[a, b]| [a, b]);
            srv(a, f.format, cpu(0));
            srv(b, f.format, cpu(1));
            srv(f.depth, format_of(f.depth), cpu(2));
            srv(f.vectors, format_of(f.vectors), cpu(3));
            srv(&depth_a, format_of(&depth_a), cpu(4));
            srv(&vectors_a, format_of(&vectors_a), cpu(5));
            srv(f.picture, f.format, cpu(6));
            uav_tex(&self.dilated, DXGI_FORMAT_R16G16B16A16_FLOAT, cpu(SRVS));
            let keys = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_R32_UINT,
                ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_UAV {
                        FirstElement: 0,
                        NumElements: self.render[0].max(1) * self.render[1].max(1) + keys_more(self.render, self.size),
                        ..Default::default()
                    },
                },
            };
            // SAFETY: a live buffer and a slot of our heap.
            unsafe { device.CreateUnorderedAccessView(&self.keys, None::<&ID3D12Resource>, Some(&keys), cpu(SRVS + 1)) };
            for (l, level) in self.levels.iter().enumerate() {
                uav_tex(level, DXGI_FORMAT_R16G16B16A16_FLOAT, cpu(SRVS + 2 + l as u32));
            }
            let to = clean.as_ref().filter(|_| k >= count).map_or_else(|| &f.outputs[k], |own| &own[k - count]);
            uav_tex(to, write_format(f.format), cpu(TABLE - 1));
            tables.push(D3D12_GPU_DESCRIPTOR_HANDLE { ptr: shared.gpu + u64::from(slot * shared.step) });
        }
        let cleans = tables.split_off(count);
        let first = if spread.is_some() { shared.next.fetch_add(count as u32, Relaxed) } else { 0 };
        let spreads: Vec<_> = spread.iter().flat_map(|of| (0..count).map(move |k| (of, k))).map(|(of, k)| {
            let slot = (first + k as u32) % TABLES * TABLE;
            let cpu = |at: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: shared.cpu + ((slot + at) * shared.step) as usize };
            // SAFETY: slots of our heap: this one's, and the same view as the frame's own table has.
            unsafe {
                let own = cpu;
                for at in 1..SRVS {
                    srv(of, write_format(f.format), own(at));
                }
                uav_tex(&self.dilated, DXGI_FORMAT_R16G16B16A16_FLOAT, own(SRVS));
                let keys = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: DXGI_FORMAT_R32_UINT,
                    ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                    Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Buffer: D3D12_BUFFER_UAV { NumElements: 1, ..Default::default() } },
                };
                device.CreateUnorderedAccessView(&self.keys, None::<&ID3D12Resource>, Some(&keys), own(SRVS + 1));
            }
            for (l, level) in self.levels.iter().enumerate() {
                uav_tex(level, DXGI_FORMAT_R16G16B16A16_FLOAT, cpu(SRVS + 2 + l as u32));
            }
            srv(of, write_format(f.format), cpu(0));
            uav_tex(&f.outputs[k], write_format(f.format), cpu(TABLE - 1));
            D3D12_GPU_DESCRIPTOR_HANDLE { ptr: shared.gpu + u64::from(slot * shared.step) }
        }).collect();

        // (And those that write how deep each is.)
        let deep = f.depths.len().min(count);
        let first = if deep != 0 { shared.next.fetch_add(deep as u32, Relaxed) } else { 0 };
        let deeps: Vec<_> = (0..deep).map(|k| {
            let slot = (first + k as u32) % TABLES * TABLE;
            let cpu = |at: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: shared.cpu + ((slot + at) * shared.step) as usize };
            for at in 0..SRVS {
                srv(f.picture, f.format, cpu(at));
            }
            uav_tex(&self.dilated, DXGI_FORMAT_R16G16B16A16_FLOAT, cpu(SRVS));
            let keys = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_R32_UINT,
                ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Buffer: D3D12_BUFFER_UAV { NumElements: self.render[0].max(1) * self.render[1].max(1) + keys_more(self.render, self.size), ..Default::default() } },
            };
            // SAFETY: a live buffer and a slot of our heap.
            unsafe { device.CreateUnorderedAccessView(&self.keys, None::<&ID3D12Resource>, Some(&keys), cpu(SRVS + 1)) };
            for (l, level) in self.levels.iter().enumerate() {
                uav_tex(level, DXGI_FORMAT_R16G16B16A16_FLOAT, cpu(SRVS + 2 + l as u32));
            }
            uav_tex(&f.depths[k], DXGI_FORMAT_R16_FLOAT, cpu(TABLE - 1));
            D3D12_GPU_DESCRIPTOR_HANDLE { ptr: shared.gpu + u64::from(slot * shared.step) }
        }).collect();

        let groups = |s: [u32; 2]| (s[0].div_ceil(8), s[1].div_ceil(8));
        let all_uav = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::ManuallyDrop::new(None) }),
            },
        };
        // SAFETY: an open list; our heap, root signature and pipelines, live for the run; tables written above;
        // resources that live at least as long as the list (the context's, kept by the caller until its lists have
        // run; the caller's inputs and pictures, likewise).
        unsafe {
            let dispatch = |pass: usize, table: D3D12_GPU_DESCRIPTOR_HANDLE, c: &Constants, size: [u32; 2]| {
                list.SetPipelineState(lens.map_or_else(|| shared.pipeline(pass, hdr), |own| &own[pass]));
                list.SetComputeRoot32BitConstants(0, CONSTANTS, (c as *const Constants).cast(), 0);
                list.SetComputeRootDescriptorTable(1, table);
                let (x, y) = groups(size);
                list.Dispatch(x, y, 1);
                list.ResourceBarrier(std::slice::from_ref(&all_uav));
            };
            list.SetDescriptorHeaps(&[Some(shared.views.clone())]);
            list.SetComputeRootSignature(&shared.root);
            // (Only then may the shader find the title's vectors lost.)
            let flick = camera.is_some_and(|c| turned(&packed(&c[0]), f.render, f.planes, f.depth_inverted, f.around));
            if !show_b && let Some(&table) = tables.first() {
                let camera = camera.map_or_else(Default::default, |c| packed(&c[0]));
                if let (Some([a, b]), [to_a, to_b]) = (&clean, &cleans[..]) {
                    let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
                    list.ResourceBarrier(&[transition(a, HISTORY_REST, uav), transition(b, HISTORY_REST, uav)]);
                    dispatch(CROSS, *to_a, &base, [8, 8]);
                    // (`near` under 0: the view was not narrow before.)
                    let near = if history.lens { base.near } else { -1.0 };
                    dispatch(CLEAN, *to_a, &Constants { level: 0, near, ..base }, f.size);
                    dispatch(CLEAN, *to_b, &Constants { level: 1, near, ..base }, f.size);
                    list.ResourceBarrier(&[transition(a, uav, HISTORY_REST), transition(b, uav, HISTORY_REST)]);
                }
                if lens.is_some() {
                    dispatch(LENS, table, &Constants { level: u32::from(!history.lens), ..base }, [8, 8]);
                }
                let known = [[f.around, 0.0, 0.0, 0.0], [0.0; 4], [0.0; 4]];
                dispatch(PREP, table, &Constants { camera, camera_at: known, ..base }, f.render);
                // (Blocks of 16.)
                dispatch(STANDING, table, &base, f.size.map(|s| s.div_ceil(2)));
                dispatch(TEXT, table, &base, f.size);
                dispatch(LIGHT, table, &base, f.size.map(|s| s.div_ceil(8)));
            }
            let time = |k: usize| match f.phases {
                Some(phases) => phases.get(k).copied().unwrap_or(1.0),
                None => (k + 1) as f32 / (count + 1) as f32,
            };
            // The camera of each picture, from A and from B.
            let seen = |k: usize| {
                let from_a = way.as_ref().map(|w| w.at(time(k), &bent)).map(|m| f.turns.get(k).map_or(m, |turn| mul(&m, turn)));
                (from_a, f.camera.zip(from_a).map(|(c, m)| mul(&c[0].map(|r| r.map(f64::from)), &m)))
            };
            let ends_of = |k: usize| match seen(k) {
                (Some(a), Some(b)) => {
                    let kept = f.fill.filter(|_| k < deeps.len()).map_or_else(Vec::new, |fill| fill.ways(k));
                    uncovered(&[vec![a, b], kept].concat(), f.size, f.depth_inverted)
                }
                _ => [[0.0; 2]; 4],
            };
            // (Within a frame of the title's more and more is uncovered, and with the next one little again: spread by that, the
            // picture's sides would go in and out with every frame. So evenly from what the last frame's last picture had.)
            let first_ends = history.ends.by;
            if spread.is_some() {
                history.ends.next(&ends_of(count - 1), f.size);
            } else {
                history.ends = Ends::default();
            }
            let last_ends = history.ends.by;
            for (k, &table) in tables.iter().enumerate() {
                let mut c = base;
                c.t = time(k);
                // The camera at the time generated: from A, from B, and back to each.
                let told = |m: Option<M4>| m.map_or_else(Default::default, |m| packed(&m.map(|r| r.map(|v| v as f32))));
                let (from_a, from_b) = seen(k);
                if !show_b {
                    c.camera_at = told(from_b);
                    // (A's texels, where the camera can place them, beside B's.)
                    let of_a = Constants { of_a: 1, camera_at: told(from_a), ..c };
                    // (B's own moving texels need both ways.)
                    c.camera = of_a.camera_at;
                    dispatch(CLEAR, table, &c, f.render);
                    for pass in [KEYS, SCATTER] {
                        dispatch(pass, table, &c, f.render);
                        if camera.is_some() {
                            dispatch(pass, table, &of_a, a_render);
                        }
                    }
                    for l in 0..LEVELS {
                        c.level = l as u32;
                        dispatch(DOWN, table, &c, self.level_size[l + 1]);
                    }
                    for l in (0..LEVELS).rev() {
                        c.level = l as u32;
                        dispatch(UP, table, &c, self.level_size[l]);
                    }
                    c.level = 0;
                }
                if let Some(&table) = deeps.get(k) {
                    dispatch(DEPTHS, table, &c, f.size.map(|s| s.div_ceil(crate::betweens::DEPTHS_PART)));
                }
                (c.camera, c.camera_at) = (told(from_a.and_then(|m| inverse(&m))), told(from_b.and_then(|m| inverse(&m))));
                if !show_b {
                    dispatch(GAIN, table, &c, f.size.map(|s| s.div_ceil(8)));
                }
                dispatch(RESOLVE, table, &c, f.size);
                if !show_b {
                    dispatch(REST, table, &c, f.size);
                    if flick {
                        dispatch(PLAYER, table, &c, f.size);
                    }
                    if let Some(fill) = f.fill.filter(|_| k < deeps.len()) {
                        let ends = match (from_a, from_b) {
                            (Some(a), Some(b)) => uncovered(&[a, b], f.size, f.depth_inverted),
                            _ => [[0.0; 2]; 4],
                        };
                        fill.record(list, k, &ends);
                        list.SetDescriptorHeaps(&[Some(shared.views.clone())]);
                        list.SetComputeRootSignature(&shared.root);
                    }
                    if let (Some(of), Some(&table)) = (&spread, spreads.get(k))
                        && let Some(ends) = spread_by(&first_ends, &last_ends, &ends_of(k), f64::from(time(k) / time(count - 1).max(1e-3)), f.size)
                    {
                        let (made, uav, from, to) = (&f.outputs[k], D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST);
                        list.ResourceBarrier(&[transition(made, uav, from), transition(of, HISTORY_REST, to)]);
                        list.CopyResource(of, made);
                        list.ResourceBarrier(&[transition(made, from, uav), transition(of, to, HISTORY_REST)]);
                        dispatch(SPREAD, table, &Constants { camera: ends, ..c }, f.size);
                    }
                }
            }
            // This frame becomes the frame before.
            let copy = |from: &ID3D12Resource, to: &ID3D12Resource| {
                list.ResourceBarrier(&[
                    transition(from, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_COPY_SOURCE),
                    transition(to, HISTORY_REST, D3D12_RESOURCE_STATE_COPY_DEST),
                ]);
                list.CopyResource(to, from);
                list.ResourceBarrier(&[
                    transition(from, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE),
                    transition(to, D3D12_RESOURCE_STATE_COPY_DEST, HISTORY_REST),
                ]);
            };
            copy(source, &history.picture);
            copy(f.depth, &depth_a);
            copy(f.vectors, &vectors_a);
        }
        history.render = f.render;
        history.vectors_size = f.vectors_size;
        history.depth_inverted = f.depth_inverted;
        history.vectors_scale = b_scale;
        history.jitter = f.jitter;
        history.camera = f.camera.filter(|_| !f.reset).map(|c| c[0]);
        history.way = before.filter(|_| !f.reset);
        history.bare = hudless.is_some();
        history.bars = bars;
        // (With no picture to make the pass that looks for a scope did not run: what an earlier scope left must
        // not count as found in this view. Nor where the frame before does not count: another scene may be as narrow.)
        history.lens = lens.is_some() && count != 0 || history.lens && f.narrow && !show_b;
        history.valid = true;
        Ok(())
    }
}

/// How far in from its edges a picture of `size` seen from another camera has what some frames show, by the matrices from
/// their clip space to its, for what is far away: at the left, the right, the top and the bottom each a line along that
/// edge (its start and its slope, in pixels); 0 where they show it all.
pub(crate) fn uncovered(from: &[M4], size: [u32; 2], depth_inverted: bool) -> [[f64; 2]; 4] {
    let far = if depth_inverted { 0.0 } else { 1.0 };
    let size = size.map(f64::from);
    // Where a corner of a frame lies in the picture, pixels.
    let at = |m: &M4, x: f64, y: f64| {
        let v = [0, 1, 3].map(|c| x * m[0][c] + y * m[1][c] + far * m[2][c] + m[3][c]);
        (v[2] > 1e-3).then(|| [(v[0] / v[2] + 1.0) * 0.5 * size[0], (1.0 - v[1] / v[2]) * 0.5 * size[1]])
    };
    // For each edge, by the frame that shows more of it: how far in it ends along the picture.
    let ends = |axis: usize, high: bool| {
        let along = 1 - axis;
        let of = |m: &M4, high: bool| {
            let side = if high { 1.0 } else { -1.0 };
            let [p, q] = if axis == 0 { [at(m, side, 1.0)?, at(m, side, -1.0)?] } else { [at(m, -1.0, -side)?, at(m, 1.0, -side)?] };
            let run = q[along] - p[along];
            if run.abs() < 0.25 * size[along] {
                return None;
            }
            let slope = (q[axis] - p[axis]) / run;
            let start = p[axis] - slope * p[along];
            Some(if high { [size[axis] - start, -slope] } else { [start, slope] })
        };
        let middle = |line: &[f64; 2]| line[0] + line[1] * 0.5 * size[along];
        // (A frame turned that far off shows nothing there.)
        // (Nor does one that ends before the picture's other side say anything of this one.)
        let least = from.iter().filter(|m| of(m, !high).is_none_or(|line| middle(&line) < 0.9 * size[axis])).filter_map(|m| of(m, high))
            .min_by(|a, b| middle(a).total_cmp(&middle(b)));
        least.filter(|line| line[0].max(line[0] + line[1] * size[along]) > 0.0).unwrap_or([0.0; 2])
    };
    [ends(0, false), ends(0, true), ends(1, false), ends(1, true)]
}

/// By how much the pictures are spread to their edges, frame by frame, as [`uncovered`] has it. What a turn uncovers is a
/// little more in one frame and a little less in the next, as the title's frames take their time: in a slow turn the
/// picture's sides were seen to swim. So by as much as was needed lately, and less again only slowly. But of what a sharp turn
/// needed next to nothing is kept: at fifteen frames a second the sides stayed drawn out for a second after it, by a sixth
/// of the picture, the camera long on its way back.
#[derive(Clone, Copy, Default)]
struct Ends {
    by: [[f64; 2]; 4],
    /// Frames since each last needed so much.
    held: [u32; 4],
}

impl Ends {
    fn next(&mut self, needed: &[[f64; 2]; 4], size: [u32; 2]) {
        const HELD: u32 = 4;
        for i in 0..4 {
            let along = 0.5 * f64::from(size[usize::from(i < 2)]);
            let middle = |line: &[f64; 2]| line[0] + line[1] * along;
            let to = needed[i].map(|v| v * 1.15);
            // (A slow turn's: 0.03 of the picture, and a bit more than now.)
            let most = (0.03 * f64::from(size[usize::from(i >= 2)])).max(1.5 * middle(&needed[i]));
            if middle(&self.by[i]) > most {
                let by = most / middle(&self.by[i]);
                self.by[i] = self.by[i].map(|v| v * by);
            }
            let share = if middle(&needed[i]) > middle(&self.by[i]) {
                self.held[i] = 0;
                1.0
            } else if middle(&to) >= middle(&self.by[i]) {
                self.held[i] = 0;
                0.0
            } else {
                self.held[i] += 1;
                if self.held[i] > HELD { 0.3 } else { 0.0 }
            };
            self.by[i] = [0, 1].map(|k| self.by[i][k] + (to[k] - self.by[i][k]) * share);
        }
    }
}

/// By what a picture is spread `t` of the way from the last one before (`first`) to the last of this frame's (`last`), and
/// no less than it has to be (`own`), for the shader's [`SPREAD`]. `None`: not at all.
fn spread_by(first: &[[f64; 2]; 4], last: &[[f64; 2]; 4], own: &[[f64; 2]; 4], t: f64, size: [u32; 2]) -> Option<[[f32; 4]; 3]> {
    let long = |i: usize| f64::from(size[usize::from(i < 2)]);
    let middle = |i: usize, line: &[f64; 2]| line[0] + line[1] * 0.5 * long(i);
    let lines = [0, 1, 2, 3].map(|i| {
        let even = [0, 1].map(|k| first[i][k] + (last[i][k] - first[i][k]) * t.clamp(0.0, 1.0));
        if middle(i, &even) >= middle(i, &own[i]) { even } else { own[i] }
    });
    if (0..4).all(|i| lines[i][0].max(lines[i][0] + lines[i][1] * long(i)) < 1.0) {
        return None;
    }
    let row = |a: [f64; 2], b: [f64; 2]| [a[0] as f32, a[1] as f32, b[0] as f32, b[1] as f32];
    Some([row(lines[0], lines[1]), row(lines[2], lines[3]), [0.0; 4]])
}

#[cfg(test)]
mod scatter {
    use super::*;

    /// A camera turned to one side by `angle` uncovers that side alone, as far as the turn goes on the screen; and in an even
    /// turn the pictures are spread by the same all the way, though each frame of the title's shows more again.
    #[test]
    fn a_turn_uncovers_one_side() {
        let (half, size) = (0.84f64, [2560u32, 1440]);
        let turned = |a: f64| -> M4 {
            let (s, c) = a.sin_cos();
            let from: M4 = [[half, 0.0, 0.0, 0.0], [0.0, half * 0.5625, 0.0, 0.0], [0.0, 0.0, 0.0, 10.0], [0.0, 0.0, -1.0, 0.0]];
            let by: M4 = [[c, 0.0, s, 0.0], [0.0, 1.0, 0.0, 0.0], [-s, 0.0, c, 0.0], [0.0, 0.0, 0.0, 1.0]];
            let to: M4 = [[1.0 / half, 0.0, 0.0, 0.0], [0.0, 1.0 / (half * 0.5625), 0.0, 0.0], [0.0, 0.0, 0.0, -1.0], [0.0, 0.0, 0.1, 0.0]];
            mul(&mul(&from, &by), &to)
        };
        let middle = |line: [f64; 2]| line[0] + line[1] * 720.0;
        for (angle, side) in [(0.1f64, 0), (0.1, 1)] {
            let angle = if middle(uncovered(&[turned(angle), turned(angle)], size, true)[side]) > 0.0 { angle } else { -angle };
            let got = uncovered(&[turned(3.0 * angle), turned(angle)], size, true);
            let want = (half - (half.atan() - 0.1).tan()) / half * 1280.0;
            assert!((middle(got[side]) - want).abs() < 1.0 && middle(got[1 - side]) == 0.0, "{got:?} {want}");
        }
        assert_eq!(uncovered(&[turned(0.0), turned(0.0)], size, true), [[0.0; 2]; 4]);
        let ends = |a: f64| uncovered(&[turned(a - 0.08), turned(a)], size, true);
        let (last, by) = (ends(0.12), |t: f64| spread_by(&ends(0.12), &ends(0.12), &ends(0.12 - 0.08 * (1.0 - t)), t, size).unwrap());
        assert_eq!((by(0.3), by(0.7)), (by(1.0), by(1.0)));
        // A slow turn that uncovers now more, now less: spread by the same all along, by enough, and after it by nothing.
        let (mut kept, mut all) = (Ends::default(), Vec::new());
        for n in 0..60 {
            let needed = [60.0, 44.0, 71.0, 52.0, 66.0][n % 5];
            kept.next(&[[needed, 0.0], [0.0; 2], [0.0; 2], [0.0; 2]], size);
            all.push(kept.by[0][0]);
            assert!(kept.by[0][0] >= needed);
        }
        let (least, most) = all[20..].iter().fold((f64::MAX, 0.0f64), |(a, b), &v| (a.min(v), b.max(v)));
        assert!(most - least < 3.0, "{least} {most}");
        (0..40).for_each(|_| kept.next(&[[0.0; 2]; 4], size));
        assert!(kept.by[0][0] < 0.5);
        assert!(last.iter().any(|l| l[0] > 50.0) && spread_by(&[[0.0; 2]; 4], &[[0.0; 2]; 4], &[[0.0; 2]; 4], 0.5, size).is_none());
    }
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
    use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};

    /// Frames go on while the passes are made, and `Context::make` is let through once they are, could not be, or their
    /// thread did not come through.
    #[test]
    fn frames_go_on_while_the_passes_are_made() {
        use std::time::{Duration, Instant};
        let new = || -> &'static crate::fgaside::Aside<bool, ()> { Box::leak(Box::new(crate::fgaside::Aside::new())) };
        let until = |aside| {
            let start = Instant::now();
            while !made_aside(aside, false, || panic!("begun again")) {
                assert!(start.elapsed() < Duration::from_secs(20));
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let aside = new();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        assert!(!made_aside(aside, false, move || wait.recv().ok()));
        assert!(!made_aside(aside, false, || panic!("begun again")));
        go.send(()).unwrap();
        until(aside);
        let failing: [fn() -> Option<()>; 2] = [|| None, || panic!("in make")];
        for fails in failing {
            let aside = new();
            assert!(!made_aside(aside, false, fails));
            until(aside);
        }
        assert!(!settled(None, false) && !settled(None, true), "nothing made yet");
        assert!(settled(Some(&Err(String::new())), true), "a failure is not tried again");
        assert!(caught(|| -> Result<(), String> { panic!("in make") }).is_err());
        assert_eq!(caught(|| Ok(7)), Ok(7));
    }

    /// A camera turned by `angle` to the side and moved by `by` along its look, near plane 0.05, depth inverted.
    fn camera(angle: f32, aside: f32, ahead: f32) -> [[f32; 4]; 3] {
        let (s, c) = angle.sin_cos();
        // View space looks down -z; clip: x, y scaled, z the near plane, w = -z.
        let (near, half) = (0.05, [1.0, 16.0 / 9.0]);
        let from_clip = [[1.0 / half[0], 0.0, 0.0, 0.0], [0.0, 1.0 / half[1], 0.0, 0.0], [0.0, 0.0, 0.0, 1.0 / near], [0.0, 0.0, -1.0, 0.0]];
        let moved = [[c, 0.0, s, 0.0], [0.0, 1.0, 0.0, 0.0], [-s, 0.0, c, 0.0], [aside, 0.0, ahead, 1.0]];
        let to_clip = [[half[0], 0.0, 0.0, 0.0], [0.0, half[1], 0.0, 0.0], [0.0, 0.0, 0.0, -1.0], [0.0, 0.0, near, 0.0]];
        let mul = |a: &[[f32; 4]; 4], b: &[[f32; 4]; 4]| -> [[f32; 4]; 4] {
            std::array::from_fn(|i| std::array::from_fn(|j| (0..4).map(|k| a[i][k] * b[k][j]).sum()))
        };
        packed(&mul(&mul(&from_clip, &moved), &to_clip))
    }

    #[test]
    fn only_a_hard_turn_about_something_close_is_looked_at() {
        let hard = |angle, aside, ahead| turned(&camera(angle, aside, ahead), [1920, 1080], [10000.0, 0.05], true, 0.0);
        assert!(!hard(0.0, 0.0, 0.0), "standing still");
        assert!(!hard(0.05, 0.1, 0.0), "a slow turn");
        assert!(hard(0.5, 0.8, 0.2), "a flick");
        assert!(hard(-0.5, -0.8, 0.2), "and the other way");
        assert!(hard(2.5, 1.0, 1.0), "right round");
        assert!(!hard(0.5, 0.8, 5.0), "going far, as in a car");
        assert!(!hard(0.5, 6.0, 0.0), "going far to the side");
    }

    /// A turn about something in front of the camera, halfway: half the turn, on the arc. And what no camera makes is refused.
    #[test]
    fn the_way_between_two_cameras_is_an_arc() {
        // (A row vector times it: a turn by `a` about the vertical axis through z = 4.)
        let turn = |a: f32| {
            let (s, c) = a.sin_cos();
            [[c, 0.0, -s, 0.0], [0.0, 1.0, 0.0, 0.0], [s, 0.0, c, 0.0], [-4.0 * s, 0.0, 4.0 - 4.0 * c, 1.0]]
        };
        let way = Way::new(&turn(0.4)).expect("a way");
        for t in [0.0f32, 0.25, 0.5, 0.8, 1.0] {
            let (got, want) = (way.at(t, &[[0.0; 4]; 4]), turn(0.4 * t));
            for (g, w) in got.as_flattened().iter().zip(want.as_flattened()) {
                assert!((g - f64::from(*w)).abs() < 1e-3, "at {t}: {got:?}, not {want:?}");
            }
        }
        assert!(Way::new(&[[f32::NAN; 4]; 4]).is_none());
        assert!(Way::new(&[[0.0; 4]; 4]).is_none());
    }

    /// A camera that turns while it goes straight on, as beside a car: the way it bent before says where it is halfway. One that
    /// shakes goes the even way.
    #[test]
    fn the_way_bends_on_as_before() {
        // (From its space at the moment `a` to that at `b`: a turn of 0.2 a frame, 2 to the side and 1 on.)
        let at = |k: f64| {
            let (s, c) = (0.2 * k).sin_cos();
            [[c, 0.0, -s, 0.0], [0.0, 1.0, 0.0, 0.0], [s, 0.0, c, 0.0], [2.0 * k, 0.0, k, 1.0]]
        };
        // (Clip space: as wide as deep, and depth 0.1 over the distance.)
        let lens = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.1, 0.0]];
        let between = |a: f64, b: f64| {
            let to = |k: f64| mul(&inverse(&lens).expect("an inverse"), &at(k));
            mul(&to(a), &inverse(&to(b)).expect("an inverse"))
        };
        let way = |a: f64| Way::new(&between(a, a + 1.0).map(|r| r.map(|v| v as f32))).expect("a way");
        let nothing = [[0.0; 4]; 4];
        let first = Before { way: way(0.0), bends: nothing, faster: 1.0 };
        let (_, before, _) = bend(&way(1.0), &first, [0.1, 1000.0], true);
        let (bent, _, curve) = bend(&way(2.0), &before, [0.1, 1000.0], true);
        assert!(curve);
        let off = |bend: &M4| {
            let (got, want) = (way(2.0).at(0.5, bend), between(2.0, 2.5));
            got.as_flattened().iter().zip(want.as_flattened()).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max)
        };
        assert!(off(&bent) < 0.3 * off(&nothing), "{} of {}", off(&bent), off(&nothing));
        let shaken = Before { bends: add(&nothing, &before.bends, -1.0), faster: 2.0 - before.faster, ..before };
        let (bent, _, curve) = bend(&way(2.0), &shaken, [0.1, 1000.0], true);
        assert!(!curve && off(&bent) == off(&nothing));
    }

    const W: usize = 512; // eight bytes a texel: rows aligned as copies need, and wider than the key's low bits of x
    const H: usize = 270;

    /// The shader's `key_of`.
    fn key_of(o: [usize; 2], z: f32, speed: f32) -> u32 {
        let place = ((o[1] as u32 & 255) << 8) | (o[0] as u32 & 255);
        if z <= 0.0 {
            return (1 << 24) | place;
        }
        let q = (((z.log2() + 40.0) * 3.8018).floor() as i32 + 2).clamp(2, 255) as u32;
        (q << 24) | ((255 - (speed as u32).min(255)) << 16) | place
    }

    #[test]
    fn a_key_is_never_a_hole_and_depth_goes_before_speed_and_place() {
        for o in [[0, 0], [256, 512], [255, 255], [3839, 2159]] {
            for speed in [0.0, 3.0, 1e6] {
                assert!(key_of(o, 0.0, speed) > 0);
                // The farthest thing that is no sky wins over the sky, the nearest does not run over.
                assert!(key_of([0, 0], f32::MIN_POSITIVE, 1e6) > key_of(o, 0.0, speed));
                assert!(key_of([0, 0], 1.0, 1e6) > key_of(o, 0.5, speed));
            }
            assert_eq!(key_of(o, 0.0, 0.0), key_of(o, 0.0, 200.0));
            assert!(key_of([0, 0], 0.1, 4.0) > key_of(o, 0.1, 5.0));
        }
    }

    /// Texels of one depth step and one speed that land on one another, moving each its own way (a crowd of ties, and
    /// sky among them): on Windows' software adapter each place holds the motion of the texel with the greatest key,
    /// in each of several runs.
    #[test]
    fn of_texels_alike_the_same_one_always_wins() {
        let _one = crate::softdevice::one();
        // SAFETY: plain creation of a software device.
        let device = unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory1().expect("a factory");
            let adapter: IDXGIAdapter = factory.EnumWarpAdapter().expect("the software adapter");
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device");
            device.expect("a device")
        };
        winners(&device);
    }

    /// The same on the graphics card.
    #[test]
    #[ignore = "makes a device"]
    fn of_texels_alike_the_same_one_always_wins_on_the_card() {
        let host = crate::host::host().expect("a device");
        winners(&host.device);
    }

    fn winners(device: &ID3D12Device) {
        // Halves and what they are: motions of a length from 5 to under 6, two depths of one step.
        let half = |v: f32| match v {
            0.0 => 0u16,
            0.1 => 0x2E66,
            0.105 => 0x2EB8,
            1.0 => 0x3C00,
            3.5 => 0x4300,
            3.75 => 0x4380,
            -4.0 => 0xC400,
            4.25 => 0x4440,
            5.5 => 0x4580,
            -5.5 => 0xC580,
            _ => unreachable!(),
        };
        let ways = [[5.5f32, 0.0], [0.0, -5.5], [3.5, 4.25], [-4.0, 3.75], [-5.5, 0.0], [0.0, 5.5]];
        let texel = |x: usize, y: usize| {
            let n = (x.wrapping_mul(7919) ^ y.wrapping_mul(104_729)).wrapping_mul(2_654_435_761) >> 7;
            let [mx, my] = ways[n % ways.len()];
            let z = if y / 32 % 4 == 3 { 0.0 } else if n / 8 % 2 == 0 { 0.1 } else { 0.105 };
            [mx, my, z, 1.0f32]
        };
        let bytes = |v: [f32; 4]| v.map(half).into_iter().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        // What is to come out: the greatest key's texel at each place, for t = 0.5.
        let mut best = vec![(0u32, [0.0f32; 4]); W * H];
        let mut ties = 0;
        for y in 0..H {
            for x in 0..W {
                let v = texel(x, y);
                let key = key_of([x, y], v[2], v[0].hypot(v[1]));
                let to = [x as f32 + 0.5 * v[0], y as f32 + 0.5 * v[1]];
                let at = to.map(|c| c.floor() as i32);
                for j in 0..4 {
                    let (qx, qy) = (at[0] + (j & 1), at[1] + (j >> 1));
                    // (The shader leaves out the places a texel barely touches.)
                    if (to[0] - qx as f32).abs() > 0.75 || (to[1] - qy as f32).abs() > 0.75 {
                        continue;
                    }
                    if qx < 0 || qy < 0 || qx >= W as i32 || qy >= H as i32 {
                        continue;
                    }
                    let place = &mut best[qy as usize * W + qx as usize];
                    ties += usize::from(place.0 >> 16 == key >> 16);
                    assert_ne!(place.0, key, "two texels with one key");
                    if key > place.0 {
                        *place = (key, v);
                    }
                }
            }
        }
        assert!(ties > W * H * 3 / 4, "{ties} ties");

        let shared = Shared::new(device).expect("the passes");
        let pitch = W * 8;
        let resource = |kind, desc: &D3D12_RESOURCE_DESC, state| {
            let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: plain creation.
            unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, desc, state, None, &mut made) }.unwrap();
            made.unwrap()
        };
        let buffer = |size: usize, flags| D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: size as u64,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: flags,
            ..Default::default()
        };
        let format = DXGI_FORMAT_R16G16B16A16_FLOAT;
        let (uav, none) = (D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAG_NONE);
        let (written, dest, source) =
            (D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE);
        let image = texture_desc([W as u32, H as u32], format, uav);
        let dilated = resource(D3D12_HEAP_TYPE_DEFAULT, &image, dest);
        let level = resource(D3D12_HEAP_TYPE_DEFAULT, &image, written);
        let keys = resource(D3D12_HEAP_TYPE_DEFAULT, &buffer(W * H * 4, uav), D3D12_RESOURCE_STATE_COMMON);
        let up = resource(D3D12_HEAP_TYPE_UPLOAD, &buffer(pitch * H, none), D3D12_RESOURCE_STATE_GENERIC_READ);
        let back = resource(D3D12_HEAP_TYPE_READBACK, &buffer(pitch * H, none), dest);
        // SAFETY: an upload buffer of H rows of `pitch` bytes.
        unsafe {
            let mut p = std::ptr::null_mut();
            up.Map(0, None, Some(&mut p)).unwrap();
            let out = std::slice::from_raw_parts_mut(p.cast::<u8>(), pitch * H);
            for (i, out) in out.chunks_exact_mut(8).enumerate() {
                out.copy_from_slice(&bytes(texel(i % W, i / W)));
            }
            up.Unmap(0, None);
        }
        // u0 the dilated motion, u1 the keys, u2 level 0; the others are not touched by these passes.
        let slot = |at: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: shared.cpu + (at * shared.step) as usize };
        let texture_view = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: format,
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        let keys_view = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_R32_UINT,
            ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_UAV { NumElements: (W * H) as u32, ..Default::default() },
            },
        };
        let empty = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: format,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } },
        };
        // SAFETY: live resources and slots of the heap.
        unsafe {
            for at in 0..SRVS {
                device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&empty), slot(at));
            }
            for at in SRVS..TABLE {
                let of = if at == SRVS { &dilated } else { &level };
                device.CreateUnorderedAccessView(of, None::<&ID3D12Resource>, Some(&texture_view), slot(at));
            }
            device.CreateUnorderedAccessView(&keys, None::<&ID3D12Resource>, Some(&keys_view), slot(SRVS + 1));
        }
        let c = Constants { rsz: [W as u32, H as u32], osz: [W as u32, H as u32], t: 0.5, ..Default::default() };
        let copy = |list: &ID3D12GraphicsCommandList, texture: &ID3D12Resource, rows: &ID3D12Resource, up: bool| {
            let mut t = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(Some(texture.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let mut b = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(Some(rows.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: format,
                            Width: W as u32,
                            Height: H as u32,
                            Depth: 1,
                            RowPitch: pitch as u32,
                        },
                    },
                },
            };
            // SAFETY: live resources in copy states; the references cloned above are let go once.
            unsafe {
                if up { list.CopyTextureRegion(&t, 0, 0, 0, &b, None) } else { list.CopyTextureRegion(&b, 0, 0, 0, &t, None) }
                std::mem::ManuallyDrop::drop(&mut t.pResource);
                std::mem::ManuallyDrop::drop(&mut b.pResource);
            }
        };
        let want: Vec<u8> = best.iter().flat_map(|(_, v)| bytes(*v)).collect();
        for run in 0..6u64 {
            // SAFETY: a list recorded, closed, run and waited for before anything of it is let go; a readback buffer
            // of H rows, read once its copy is done.
            unsafe {
                let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
                let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).unwrap();
                let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
                let event = CreateEventW(None, false, false, None).unwrap();
                let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind).unwrap();
                let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, kind, &allocator, None).unwrap();
                if run == 0 {
                    copy(&list, &dilated, &up, true);
                    list.ResourceBarrier(&[transition(&dilated, dest, written)]);
                }
                list.SetDescriptorHeaps(&[Some(shared.views.clone())]);
                list.SetComputeRootSignature(&shared.root);
                list.SetComputeRoot32BitConstants(0, CONSTANTS, (&raw const c).cast(), 0);
                list.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: shared.gpu });
                let mut all = D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() };
                all.Anonymous.UAV =
                    std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::ManuallyDrop::new(None) });
                for pass in [CLEAR, KEYS, SCATTER] {
                    list.SetPipelineState(&shared.pipelines[pass]);
                    list.Dispatch(W.div_ceil(8) as u32, H.div_ceil(8) as u32, 1);
                    list.ResourceBarrier(std::slice::from_ref(&all));
                }
                list.ResourceBarrier(&[transition(&level, written, source)]);
                copy(&list, &level, &back, false);
                list.ResourceBarrier(&[transition(&level, source, written)]);
                list.Close().unwrap();
                queue.ExecuteCommandLists(&[Some(windows::core::Interface::cast(&list).unwrap())]);
                queue.Signal(&fence, 1).unwrap();
                fence.SetEventOnCompletion(1, event).unwrap();
                WaitForSingleObject(event, INFINITE);
                device.GetDeviceRemovedReason().unwrap();
                let _ = windows::Win32::Foundation::CloseHandle(event);
                let mut p = std::ptr::null_mut();
                back.Map(0, None, Some(&mut p)).unwrap();
                let got = std::slice::from_raw_parts(p.cast::<u8>(), pitch * H);
                let other = got.chunks_exact(8).zip(want.chunks_exact(8)).filter(|(a, b)| a != b).count();
                back.Unmap(0, None);
                assert_eq!(other, 0, "run {run}: places with another texel's motion, of {}", W * H);
            }
        }
    }
}

#[cfg(test)]
mod card {
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    use windows::Win32::Graphics::Direct3D12::{D3D12CreateDevice, ID3D12Device};

    /// The root signature and every pass's pipeline, on a device: the shader compiles and binds as declared.
    #[test]
    #[ignore = "makes a device"]
    fn passes_make_pipelines() {
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain device creation on the default adapter.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.expect("a device");
        let device = device.expect("a device");
        let shared = super::Shared::new(&device).expect("the passes");
        // And those of a linear HDR picture.
        for pass in super::RESOLVE..super::PASSES {
            super::pipeline(&device, &shared.root, pass, true, false).expect("the pass");
        }
        // And those for a view through a scope.
        for pass in 0..=super::CLEAN {
            for hdr in [false, true] {
                super::pipeline(&device, &shared.root, pass, hdr, true).expect("the pass");
            }
        }
    }

    #[test]
    fn a_view_through_a_scope_is_a_narrow_one() {
        // Across: 31.8 degrees (a sniper rifle's scope), 51.5 (aiming), 78.7 (on foot), in a picture of 16:9.
        let up = |across: f32| 2.0 * ((across.to_radians() / 2.0).tan() * 9.0 / 16.0).atan();
        assert!(super::narrow(up(31.8), [1920, 1080]));
        for across in [51.5, 78.7, 94.0] {
            assert!(!super::narrow(up(across), [1920, 1080]), "{across}");
        }
        for none in [0.0, -1.0, f32::NAN] {
            assert!(!super::narrow(none, [1920, 1080]));
        }
    }

    /// A picture that moves 16 pixels between two frames, generated at 2x, 3x and 4x: each generated frame holds
    /// the bar at its own even step of the way, neither of the two real pictures again.
    #[test]
    #[ignore = "requires D3D12, no title"]
    fn each_multiplier_generates_its_steps() {
        use super::*;
        use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
        const W: u32 = 256;
        const H: u32 = 144;
        const PITCH: usize = 1024; // 256 texels of four bytes: aligned as copies need.
        let host = crate::host::host().expect("a device");
        let device = &host.device;
        let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        let buffer = |kind, state| {
            let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: (PITCH * H as usize) as u64,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: plain creation.
            unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made) }.unwrap();
            made.unwrap()
        };
        let texture = |format, flags, state| make_resource(&texture_desc([W, H], format, flags), state, "a test texture").unwrap();
        let copy = |list: &ID3D12GraphicsCommandList, tex: &ID3D12Resource, buf: &ID3D12Resource, format, up: bool| {
            let mut t = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(Some(tex.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let mut b = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(Some(buf.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: W, Height: H, Depth: 1, RowPitch: PITCH as u32 },
                    },
                },
            };
            // SAFETY: live resources in copy states; the references cloned above are let go once.
            unsafe {
                if up { list.CopyTextureRegion(&t, 0, 0, 0, &b, None) } else { list.CopyTextureRegion(&b, 0, 0, 0, &t, None) }
                std::mem::ManuallyDrop::drop(&mut t.pResource);
                std::mem::ManuallyDrop::drop(&mut b.pResource);
            }
        };
        let fill = |buf: &ID3D12Resource, texel: &dyn Fn(u32) -> [u8; 4]| {
            let mut p = std::ptr::null_mut();
            // SAFETY: an upload buffer of H rows of PITCH bytes.
            unsafe {
                buf.Map(0, None, Some(&mut p)).unwrap();
                let bytes = std::slice::from_raw_parts_mut(p.cast::<u8>(), PITCH * H as usize);
                for (i, out) in bytes.chunks_exact_mut(4).enumerate() {
                    out.copy_from_slice(&texel(i as u32 % W));
                }
                buf.Unmap(0, None);
            }
        };
        // SAFETY: plain creation of a queue, its fence and event.
        let (queue, fence, event) = unsafe {
            (
                device.CreateCommandQueue::<ID3D12CommandQueue>(&D3D12_COMMAND_QUEUE_DESC::default()).unwrap(),
                device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE).unwrap(),
                CreateEventW(None, false, false, None).unwrap(),
            )
        };
        let turn = std::cell::Cell::new(0u64);
        let run = |record: &mut dyn FnMut(&ID3D12GraphicsCommandList)| {
            turn.set(turn.get() + 1);
            // SAFETY: a list recorded, closed, run and waited for before anything of it is let go.
            unsafe {
                let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
                let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind).unwrap();
                let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, kind, &allocator, None).unwrap();
                record(&list);
                list.Close().unwrap();
                queue.ExecuteCommandLists(&[Some(windows::core::Interface::cast(&list).unwrap())]);
                queue.Signal(&fence, turn.get()).unwrap();
                fence.SetEventOnCompletion(turn.get(), event).unwrap();
                WaitForSingleObject(event, INFINITE);
                device.GetDeviceRemovedReason().unwrap();
            }
        };
        let (color, deep, motion) = (DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_R16G16_FLOAT);
        let none = D3D12_RESOURCE_FLAG_NONE;
        // The title's interface in its picture: a mark beside the bar and a line in front of it.
        let interface = |x: u32| match x {
            40..50 => Some([128, 128, 128, 255]),
            112..116 => Some([90, 90, 90, 255]),
            _ => None,
        };
        #[derive(Clone, Copy, PartialEq, Debug)]
        enum Given {
            /// The title's picture has no interface.
            Plain,
            /// It has, and both frames come with the picture without it.
            Bare,
            /// Only the second does.
            BareFromTheSecond,
        }
        // The multipliers' even steps, then moments of their own (`crate::fgrate`).
        let rates: [&[f32]; 4] = [&[0.2, 0.7], &[0.0625], &[0.9375], &[0.1, 0.35, 0.6, 0.85]];
        let all = (1..=MOST as usize).map(|n| (n, None)).chain(rates.map(|r| (r.len(), Some(r))));
        // The title's camera: not known, the one that moves the picture so (the steps are the same), and one that has
        // nothing to do with it (which must not be believed).
        let sideways = |by: f32| [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [by, 0.0, 0.0, 1.0]];
        let cameras = [None, Some([sideways(-0.125), sideways(0.125)]), Some([[[0.7, -3.0, 0.2, 0.9]; 4]; 2])];
        let given = [Given::Plain, Given::Bare, Given::BareFromTheSecond];
        let all = all.flat_map(|n| given.map(|g| (n, g))).flat_map(|n| cameras.map(|c| (n, c)));
        for (((count, phases), given), camera) in all {
            let context = Context::make([W, H], color, [W, H]).unwrap();
            let outputs: Vec<_> = (0..count)
                .map(|_| texture(color, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_UNORDERED_ACCESS))
                .collect();
            let back: Vec<_> = (0..count).map(|_| buffer(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST)).collect();
            for bar in [100u32, 116] {
                let made = [color, deep, motion, color].map(|f| (texture(f, none, D3D12_RESOURCE_STATE_COPY_DEST), f));
                let ups = [0; 4].map(|_| buffer(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ));
                let scene = |x: u32| if (bar..bar + 32).contains(&x) { [255; 4] } else { [0, 0, 0, 255] };
                fill(&ups[0], &|x| interface(x).filter(|_| given != Given::Plain).unwrap_or_else(|| scene(x)));
                fill(&ups[3], &scene);
                fill(&ups[1], &|_| 0.1f32.to_le_bytes());
                // 16 pixels back to the frame before, across: -16 as a half, and 0.
                fill(&ups[2], &|_| [0x00, 0xCC, 0, 0]);
                let mut retired = Vec::new();
                run(&mut |list| {
                    for ((tex, format), up) in made.iter().zip(&ups) {
                        copy(list, tex, up, *format, true);
                        // SAFETY: an open list.
                        unsafe { list.ResourceBarrier(&[transition(tex, D3D12_RESOURCE_STATE_COPY_DEST, read)]) };
                    }
                    let frame = Frame {
                        depth: &made[1].0,
                        vectors: &made[2].0,
                        picture: &made[0].0,
                        hudless: match given {
                            Given::Plain => None,
                            Given::Bare => Some(&made[3].0),
                            Given::BareFromTheSecond => (bar == 116).then_some(&made[3].0),
                        },
                        // (The first frame may have none: only kept.)
                        outputs: if phases.is_some() && bar == 100 { &[] } else { &outputs },
                        phases,
                        bars: 0,
                        size: [W, H],
                        format: color,
                        render: [W, H],
                        vectors_size: [W, H],
                        vectors_scale: [1.0, 1.0],
                        planes: [0.1, 1000.0],
                        depth_inverted: true,
                        jitter: [0.0, 0.0],
                        camera,
                        turns: &[],
                        depths: &[],
                        around: 0.0,
                        narrow: false,
                        fill: None,
                        reset: false,
                    };
                    context.generate(list, &frame, &mut retired).unwrap();
                    for (tex, buf) in outputs.iter().zip(&back) {
                        let (uav, source) = (D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE);
                        // SAFETY: an open list.
                        unsafe { list.ResourceBarrier(&[transition(tex, uav, source)]) };
                        copy(list, tex, buf, color, false);
                        // SAFETY: as above.
                        unsafe { list.ResourceBarrier(&[transition(tex, source, uav)]) };
                    }
                });
            }
            for (k, buf) in back.iter().enumerate() {
                let mut p = std::ptr::null_mut();
                // SAFETY: a readback buffer of H rows, its copy done.
                let row: Vec<f32> = unsafe {
                    buf.Map(0, None, Some(&mut p)).unwrap();
                    let bytes = std::slice::from_raw_parts(p.cast::<u8>().add(PITCH * (H as usize / 2)), PITCH);
                    bytes.chunks_exact(4).map(|t| f32::from(t[0]) / 255.0).collect()
                };
                let want = 100.0 + 16.0 * phases.map_or((k + 1) as f32 / (count + 1) as f32, |p| p[k]);
                if given != Given::Plain {
                    // The interface stands where it is, to the last step; the scene behind it moved, or, where the frame
                    // before had the interface in it, the title's picture is shown.
                    let bar = if given == Given::Bare { want } else { 116.0 };
                    for (x, v) in row.iter().enumerate() {
                        let near_an_edge = [bar, bar + 32.0].iter().any(|e| (x as f32 + 0.5 - e).abs() < 1.5);
                        match interface(x as u32) {
                            Some(of) => assert_eq!((v * 255.0).round() as u8, of[0], "{given:?} {count} {k}: {x}"),
                            None if near_an_edge && given == Given::Bare => {}
                            None => {
                                let of = if (bar..bar + 32.0).contains(&(x as f32 + 0.5)) { 1.0 } else { 0.0 };
                                assert!((v - of).abs() < 0.01, "{given:?} {count} {k}: {v} at {x}, bar at {bar}");
                            }
                        }
                    }
                    continue;
                }
                let width: f32 = row.iter().sum();
                let start = row.iter().enumerate().map(|(x, v)| x as f32 * v).sum::<f32>() / width - 15.5;
                println!("{}x, picture {}: bar at {start:.2} (wanted {want:.2}), {width:.1} wide", count + 1, k + 1);
                assert!((start - want).abs() < 1.0 && (width - 32.0).abs() < 2.0, "{}x, picture {}", count + 1, k + 1);
            }
        }
    }

    /// A scene that goes up or down behind the title's bars, which stand, slide in, slide out or are not there: what is
    /// generated has no piece of a bar in the scene, the right scene beside them, and the bars of the newer picture. Where
    /// the generator is not told of the bars it brings pieces of them (as before, and as this shows).
    #[test]
    #[ignore = "requires D3D12, no title (LARP_WARP=1: the software device)"]
    fn no_piece_of_a_bar_comes_into_the_scene() {
        use super::*;
        use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
        const W: u32 = 256;
        const H: u32 = 288;
        const PITCH: usize = 1024;
        let host = crate::host::host().expect("a device");
        let device = &host.device;
        let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        let (color, deep, motion) = (DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_R16G16_FLOAT);
        let buffer = |kind, state| {
            let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: (PITCH * H as usize) as u64,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: plain creation.
            unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made) }.unwrap();
            made.unwrap()
        };
        let texture = |format, flags, state| make_resource(&texture_desc([W, H], format, flags), state, "a test texture").unwrap();
        let copy = |list: &ID3D12GraphicsCommandList, tex: &ID3D12Resource, buf: &ID3D12Resource, format, up: bool| {
            // SAFETY: borrowed pointers, which the locations never release; live resources in copy states.
            unsafe {
                let t = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(tex),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                };
                let b = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(buf),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: 0,
                            Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: W, Height: H, Depth: 1, RowPitch: PITCH as u32 },
                        },
                    },
                };
                if up { list.CopyTextureRegion(&t, 0, 0, 0, &b, None) } else { list.CopyTextureRegion(&b, 0, 0, 0, &t, None) }
            }
        };
        // SAFETY: plain creation of a queue, its fence and event.
        let (queue, fence, event) = unsafe {
            (
                device.CreateCommandQueue::<ID3D12CommandQueue>(&D3D12_COMMAND_QUEUE_DESC::default()).unwrap(),
                device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE).unwrap(),
                CreateEventW(None, false, false, None).unwrap(),
            )
        };
        let turn = std::cell::Cell::new(0u64);
        let run = |record: &mut dyn FnMut(&ID3D12GraphicsCommandList)| {
            turn.set(turn.get() + 1);
            // SAFETY: a list recorded, closed, run and waited for before anything of it is let go.
            unsafe {
                let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
                let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind).unwrap();
                let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, kind, &allocator, None).unwrap();
                record(&list);
                list.Close().unwrap();
                queue.ExecuteCommandLists(&[Some(windows::core::Interface::cast(&list).unwrap())]);
                queue.Signal(&fence, turn.get()).unwrap();
                fence.SetEventOnCompletion(turn.get(), event).unwrap();
                WaitForSingleObject(event, INFINITE);
                device.GetDeviceRemovedReason().unwrap();
            }
        };
        // The scene at a row of the world: smooth, nowhere near black.
        let scene = |x: u32, row: f32| 140.0 + 50.0 * (row * 0.11).sin() + 25.0 * (x as f32 * 0.09).cos();
        // A picture whose first row is the world's `from`, with bars of `bar` rows; in these the last bit is noise.
        let pixel = |x: u32, y: u32, from: f32, bar: u32| {
            if y < bar || y >= H - bar { u8::from((x * 7 + y * 13) % 4 == 0) } else { scene(x, from + y as f32).round() as u8 }
        };
        let down = |by: f32| [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, by, 0.0, 1.0]];
        let (mut digest, mut pieces, mut strips, mut fast) = (0u64, 0, 0, [0; 3]);
        let (mut without, mut untold) = (std::collections::HashMap::new(), std::collections::HashMap::new());
        for (was, is) in [(0u32, 0u32), (40, 40), (24, 40), (40, 24), (0, 20), (20, 0)] {
            for (way, half) in [(40.0f32, [0x00u8, 0x51]), (-40.0, [0x00, 0xD1]), (120.0, [0x80, 0x57]), (-120.0, [0x80, 0xD7])] {
                // A(p + m) = B(p): with m down the picture, what B shows A has further down.
                let across = -2.0 * way / H as f32;
                for camera in [None, Some([down(across), down(-across)])] {
                    for (told, at) in [false, true].into_iter().flat_map(|told| [0.25f32, 0.5, 0.75].map(|at| (told, at))) {
                        let context = Context::make([W, H], color, [W, H]).unwrap();
                        let output = texture(color, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
                        let back = buffer(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
                        for (from, bar) in [(200.0f32, was), (200.0 + way, is)] {
                            let made = [color, deep, motion].map(|f| (texture(f, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST), f));
                            let ups = [0; 3].map(|_| buffer(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ));
                            let fill = |buf: &ID3D12Resource, texel: &dyn Fn(u32, u32) -> [u8; 4]| {
                                let mut p = std::ptr::null_mut();
                                // SAFETY: an upload buffer of H rows of PITCH bytes.
                                unsafe {
                                    buf.Map(0, None, Some(&mut p)).unwrap();
                                    let bytes = std::slice::from_raw_parts_mut(p.cast::<u8>(), PITCH * H as usize);
                                    for (i, out) in bytes.chunks_exact_mut(4).enumerate() {
                                        out.copy_from_slice(&texel(i as u32 % W, i as u32 / W));
                                    }
                                    buf.Unmap(0, None);
                                }
                            };
                            fill(&ups[0], &|x, y| { let v = pixel(x, y, from, bar); [v, v, v, 255] });
                            fill(&ups[1], &|_, _| 0.1f32.to_le_bytes());
                            fill(&ups[2], &|_, _| [0, 0, half[0], half[1]]);
                            let mut retired = Vec::new();
                            run(&mut |list| {
                                for ((tex, format), up) in made.iter().zip(&ups) {
                                    copy(list, tex, up, *format, true);
                                    // SAFETY: an open list.
                                    unsafe { list.ResourceBarrier(&[transition(tex, D3D12_RESOURCE_STATE_COPY_DEST, read)]) };
                                }
                                let frame = Frame {
                                    depth: &made[1].0,
                                    vectors: &made[2].0,
                                    picture: &made[0].0,
                                    hudless: None,
                                    outputs: std::slice::from_ref(&output),
                                    phases: Some(std::slice::from_ref(&at)),
                                    bars: if told { bar } else { 0 },
                                    size: [W, H],
                                    format: color,
                                    render: [W, H],
                                    vectors_size: [W, H],
                                    vectors_scale: [1.0, 1.0],
                                    planes: [0.1, 1000.0],
                                    depth_inverted: true,
                                    jitter: [0.0, 0.0],
                                    camera,
                                    turns: &[],
                                    depths: &[],
                        around: 0.0,
                        narrow: false,
                                    fill: None,
                                    reset: false,
                                };
                                context.generate(list, &frame, &mut retired).unwrap();
                                let (uav, source) = (D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE);
                                // SAFETY: an open list.
                                unsafe { list.ResourceBarrier(&[transition(&output, uav, source)]) };
                                copy(list, &output, &back, color, false);
                                // SAFETY: as above.
                                unsafe { list.ResourceBarrier(&[transition(&output, source, uav)]) };
                            });
                        }
                        let mut p = std::ptr::null_mut();
                        // SAFETY: a readback buffer of H rows, its copy done.
                        let out: Vec<u8> = unsafe {
                            back.Map(0, None, Some(&mut p)).unwrap();
                            std::slice::from_raw_parts(p.cast::<u8>(), PITCH * H as usize).iter().step_by(4).copied().collect()
                        };
                        if !told {
                            digest = out.iter().fold(digest, |h, &v| (h ^ u64::from(v)).wrapping_mul(0x100_0000_01b3));
                        }
                        let rows = is..H - is;
                        let black: Vec<u32> = rows.clone().filter(|&y| (0..W).any(|x| out[(y * W + x) as usize] < 30)).collect();
                        // (Where one of the two shows the place, and not within the 16 rows beside its edge or bar, that count less.)
                        let shows = |y: u32| {
                            let within = |y: f32, bar: u32| y > bar as f32 + 17.0 && y < (H - bar) as f32 - 17.0;
                            within(y as f32 + at * way, was) || within(y as f32 - (1.0 - at) * way, is)
                        };
                        let (all, wrong) = rows.clone().filter(|&y| shows(y)).flat_map(|y| (0..W).map(move |x| (x, y))).fold((0u32, 0u32), |n, (x, y)| {
                            let off = (f32::from(out[(y * W + x) as usize]) - scene(x, 200.0 + at * way + y as f32)).abs();
                            (n.0 + 1, n.1 + u32::from(off > 12.0))
                        });
                        let off = 100.0 * wrong as f32 / all.max(1) as f32;
                        println!(
                            "bars {was} to {is}, {way} rows, at {at}, camera {}, told {told}: {} rows with black in the scene{}, {off:.1} % of it wrong",
                            camera.is_some(), black.len(), black.first().zip(black.last()).map(|(a, b)| format!(" ({a} to {b})")).unwrap_or_default()
                        );
                        if !told {
                            untold.insert((way as i32, (at * 4.0) as u32, camera.is_some()), off);
                        }
                        if !told && (was, is) != (0, 0) {
                            pieces += usize::from(!black.is_empty());
                            // (Apart from both bars: a strip across the scene.)
                            strips += usize::from(black.first().is_some_and(|&y| y > is + 8) && black.last().is_some_and(|&y| y + 8 < H - is));
                        }
                        if told {
                            assert!(black.is_empty(), "black in the scene");
                            // As right as without bars. (Not asked at 120 rows, where it is wrong beside the picture's own edge
                            // too: there it is only counted where it is worse than without word of the bars.)
                            let case = (way as i32, (at * 4.0) as u32, camera.is_some());
                            let open = *without.entry(case).or_insert(off);
                            assert!(way.abs() > 100.0 || off < open + 1.0, "another scene than there is: {off:.1} % wrong, not {open:.1}");
                            let before: f32 = untold[&case];
                            fast[usize::from(off > before) + usize::from(off >= before)] += usize::from(way.abs() > 100.0 && (was, is) != (0, 0));
                            if off > before {
                                println!("  worse than without word of the bars: {off:.1} % for {before:.1}");
                            }
                            for y in (0..is).chain(H - is..H) {
                                for x in 0..W {
                                    assert_eq!(out[(y * W + x) as usize], pixel(x, y, 200.0 + way, is), "the bar at {x}, {y}");
                                }
                            }
                        }
                    }
                }
            }
        }
        println!("at 120 rows, with word of the bars: better, the same, worse in {fast:?}");
        println!("without word of the bars: {digest:016x}, black in {pieces}, a strip across the scene in {strips}");
        assert!(pieces > strips && strips > 0, "nothing black without word of the bars: this shows nothing");
    }
}
