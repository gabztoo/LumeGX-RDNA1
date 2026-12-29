//! In a fast flick of the camera the title's motion vectors may be for another view than its pictures, and a
//! generator that follows them tears the whole picture. MVFG finds that out and goes by the camera instead
//! (`mvfg.hlsl`, PASS 1); this does it for FSR, before it is given the vectors: AMD's passes stay as they are.
//!
//! The player, whom the camera goes round, keeps their place in the picture. Only for pictures of any moment: at 2x
//! AMD's passes take such a flick for a cut and show the frame itself.
//!
//! Whether the camera turned hard at all is known here: in any other frame the card only keeps the depth at 144
//! places, and FSR gets the title's own vectors.

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::mask::{REST, Shared, Table, texture};
use crate::host::transition;

const SOURCE: &str = include_str!("turn.hlsl");
const LOOK: usize = 0;
const WRITE: usize = 1;

/// t0-t1: the depth and the vectors; u0-u1: the depth kept and the vectors made. (No slot is left empty: a card of a
/// lower binding tier must not have one.)
const SRVS: u32 = 2;
const TABLE: u32 = 4;

pub(super) type Matrix = [[f32; 4]; 4];

#[repr(C)]
#[derive(Clone, Copy)]
struct Settings {
    to_earlier: [[f32; 4]; 3],
    from_earlier: [[f32; 4]; 3],
    render: [u32; 2],
    vectors_size: [u32; 2],
    vectors_scale: [f32; 2],
    jitter: [f32; 2],
    jitter_before: [f32; 2],
    planes: [f32; 2],
    depth_inverted: u32,
    turning: u32,
}
const SETTINGS: u32 = (size_of::<Settings>() / 4) as u32;
const _: () = assert!(SETTINGS == 38);

/// One frame's inputs, in [`REST`].
pub(crate) struct Inputs<'a> {
    pub depth: &'a ID3D12Resource,
    pub vectors: &'a ID3D12Resource,
    pub render: [u32; 2],
    pub vectors_size: [u32; 2],
    pub vectors_scale: [f32; 2],
    pub jitter: [f32; 2],
    pub planes: [f32; 2],
    pub depth_inverted: bool,
    pub reset: bool,
    /// From this frame's clip space to the frame's before, and back.
    pub camera: [Matrix; 2],
}

/// What each of x, y and w takes of a row vector.
pub(super) fn columns(m: &Matrix) -> [[f32; 4]; 3] {
    [0, 1, 3].map(|c| [0, 1, 2, 3].map(|r| m[r][c]))
}

/// Whether the camera (`to_earlier`, [`columns`], as `crate::mvfg`'s) turned by more than a tenth of the picture since the frame before,
/// about something close and without going far: only then may the vectors be lost. Driving on, the car would split.
pub(crate) fn turned(to_earlier: &[[f32; 4]; 3], render: [u32; 2], planes: [f32; 2], depth_inverted: bool) -> bool {
    let [x, y, w] = to_earlier;
    let far = if depth_inverted { 0.0 } else { 1.0 };
    let of = |row: &[f32; 4]| row[2] * far + row[3];
    let near = planes[0].min(planes[1]);
    // (The middle of the picture, and half of it is one in clip space. Turned right round, it is behind the camera.)
    let turn = (of(x) / of(w) * render[0] as f32).hypot(of(y) / of(w) * render[1] as f32) / 2.0;
    (of(w) < 1e-4 || turn > 0.1 * render[0] as f32) && x[2].hypot(y[2]) * near < 4.0 * x[3].hypot(y[3]) && w[2].abs() * near < 3.0
}

static SHARED: std::sync::OnceLock<Result<Shared, String>> = std::sync::OnceLock::new();

/// Whether its programs are made, or could not be.
pub(super) fn settled() -> bool {
    SHARED.get().is_some()
}

pub(super) fn shared(device: &ID3D12Device) -> Result<&'static Shared, String> {
    SHARED.get_or_init(|| Shared::with(device, SETTINGS, &[source(LOOK), source(WRITE)], SRVS, TABLE)).as_ref().map_err(Clone::clone)
}

fn source(pass: usize) -> String {
    format!("#define PASS {pass}\n{SOURCE}")
}

/// What is kept from frame to frame, and the vectors made.
pub(crate) struct Turn {
    vectors_size: [u32; 2],
    /// Rests in unordered access.
    kept: ID3D12Resource,
    vectors: ID3D12Resource,
    /// The jitter and the render size of the frame whose depth is kept.
    before: Option<([f32; 2], [u32; 2])>,
}

// SAFETY: D3D12 resources are free-threaded.
unsafe impl Send for Turn {}

/// The small texture of every [`Turn`], made once and never let go, as the mask's ([`super::mask`]). Each list leaves in
/// it what the next one reads, and all run on one queue; what a [`Turn`] before left is not read (`before`).
fn kept() -> Result<ID3D12Resource, String> {
    static KEPT: std::sync::Mutex<Option<ID3D12Resource>> = std::sync::Mutex::new(None);
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(kept) = &*kept {
        return Ok(kept.clone());
    }
    let made = texture([16, 10], DXGI_FORMAT_R32_FLOAT, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, "the depth kept")?;
    Ok(kept.insert(made).clone())
}

impl Turn {
    pub(crate) fn new(vectors_size: [u32; 2]) -> Result<Turn, String> {
        Ok(Turn {
            vectors_size,
            kept: kept()?,
            // (At 16 bits a vector in parts of the picture is a tenth of a pixel off at the most.)
            vectors: texture(vectors_size, DXGI_FORMAT_R16G16_FLOAT, REST, "the vectors")?,
            before: None,
        })
    }

    pub(crate) fn vectors_size(&self) -> [u32; 2] {
        self.vectors_size
    }

    /// Records this frame into `list`. The vectors to go by where the camera turned hard, left in [`REST`] (else the
    /// title's own are), and the table the list names, to be kept until the list has run.
    pub(crate) fn record(&mut self, list: &ID3D12GraphicsCommandList, f: &Inputs) -> Result<(Option<&ID3D12Resource>, Table), String> {
        let device = &crate::host::host().ok_or("no host device")?.device;
        let shared = shared(device)?;
        // SAFETY: live resources.
        let (depth, vectors) = unsafe { (f.depth.GetDesc().Format, f.vectors.GetDesc().Format) };
        let before = self.before.filter(|b| !f.reset && b.1 == f.render);
        let to_earlier = columns(&f.camera[0]);
        let turning = before.is_some() && turned(&to_earlier, f.render, f.planes, f.depth_inverted);
        let settings = Settings {
            to_earlier,
            from_earlier: columns(&f.camera[1]),
            render: f.render,
            vectors_size: f.vectors_size,
            vectors_scale: crate::mvfg::render_motion_scale(f.vectors_scale, f.render, f.vectors_size),
            jitter: f.jitter,
            jitter_before: before.map_or([0.0; 2], |b| b.0),
            planes: f.planes,
            depth_inverted: u32::from(f.depth_inverted),
            turning: u32::from(turning),
        };
        let table = shared.table()?;
        let set = shared.views(device, &table);
        set.srv(f.depth, crate::mvfg::read_format(depth), 0, 0);
        set.srv(f.vectors, crate::mvfg::read_format(vectors), 0, 1);
        set.uav(&self.kept, DXGI_FORMAT_R32_FLOAT, 2);
        set.uav(&self.vectors, DXGI_FORMAT_R16G16_FLOAT, 3);
        let write = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        let done = D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() };
        // SAFETY: an open list; every resource is in its resting state, left there, and kept by the caller until the
        // list has run.
        unsafe {
            shared.begin(list, &table, SETTINGS, (&raw const settings).cast());
            list.SetPipelineState(&shared.pipelines[LOOK]);
            list.Dispatch(1, 1, 1);
            list.ResourceBarrier(std::slice::from_ref(&done));
            if turning {
                list.ResourceBarrier(&[transition(&self.vectors, REST, write)]);
                list.SetPipelineState(&shared.pipelines[WRITE]);
                list.Dispatch(f.vectors_size[0].div_ceil(8), f.vectors_size[1].div_ceil(8), 1);
                list.ResourceBarrier(&[transition(&self.vectors, write, REST)]);
            }
        }
        self.before = Some((f.jitter, f.render));
        Ok((turning.then_some(&self.vectors), table))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A camera turned by `angle` to the side and moved by `by` along its look, near plane 0.05, depth inverted.
    fn camera(angle: f32, aside: f32, ahead: f32) -> [[f32; 4]; 3] {
        let (s, c) = angle.sin_cos();
        // View space looks down -z; clip: x, y scaled, z the near plane, w = -z.
        let (near, half) = (0.05, [1.0, 16.0 / 9.0]);
        let from_clip = [[1.0 / half[0], 0.0, 0.0, 0.0], [0.0, 1.0 / half[1], 0.0, 0.0], [0.0, 0.0, 0.0, 1.0 / near], [0.0, 0.0, -1.0, 0.0]];
        let moved = [[c, 0.0, s, 0.0], [0.0, 1.0, 0.0, 0.0], [-s, 0.0, c, 0.0], [aside, 0.0, ahead, 1.0]];
        let to_clip = [[half[0], 0.0, 0.0, 0.0], [0.0, half[1], 0.0, 0.0], [0.0, 0.0, 0.0, -1.0], [0.0, 0.0, near, 0.0]];
        let mul = |a: &Matrix, b: &Matrix| -> Matrix {
            std::array::from_fn(|i| std::array::from_fn(|j| (0..4).map(|k| a[i][k] * b[k][j]).sum()))
        };
        columns(&mul(&mul(&from_clip, &moved), &to_clip))
    }

    #[test]
    fn only_a_hard_turn_about_something_close_is_looked_at() {
        let hard = |angle, aside, ahead| turned(&camera(angle, aside, ahead), [1920, 1080], [10000.0, 0.05], true);
        assert!(!hard(0.0, 0.0, 0.0), "standing still");
        assert!(!hard(0.05, 0.1, 0.0), "a slow turn");
        assert!(hard(0.5, 0.8, 0.2), "a flick");
        assert!(hard(-0.5, -0.8, 0.2), "and the other way");
        assert!(hard(2.5, 1.0, 1.0), "right round");
        assert!(!hard(0.5, 0.8, 5.0), "going far, as in a car");
        assert!(!hard(0.5, 6.0, 0.0), "going far to the side");
    }

    /// D3DCompile needs no device, so this runs without a card.
    #[test]
    fn both_passes_compile() {
        for pass in [LOOK, WRITE] {
            crate::host::compile(&source(pass), windows::core::s!("main"), windows::core::s!("cs_5_1"))
                .unwrap_or_else(|e| panic!("pass {pass} did not compile: {e}"));
        }
    }
}
