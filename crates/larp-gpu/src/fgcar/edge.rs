//! The picture's edges in a fast drive (`edge.hlsl`). What stands beside the road leaves the picture between two
//! frames, and FSR's vectors, which start at the later one, do not know of it: poles went missing and barriers were
//! drawn twice there. After its passes the pixels only the frame before shows are carried on by the camera, as MVFG
//! does it.
//!
//! Only for pictures of any moment, and only while the camera goes ahead fast: in any other frame nothing is recorded
//! and nothing kept.

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::mask::{REST, Shared, Table, texture};
use super::turn::{Matrix, columns};
use crate::host::transition;

const SOURCE: &str = include_str!("edge.hlsl");
const PASSES: usize = 3;
const PLACE: usize = 1;

/// Metres between two frames: from where on a frame is kept, and from where to where the edges are made (more is no
/// drive but a cut the title did not tell of).
const KEPT_FROM: f32 = 0.4;
const TRAVEL: std::ops::Range<f32> = 0.6..12.0;
/// The most render pixels a key has room for; with more the edges stay FSR's.
const MOST: u32 = (1 << 21) - 2;

/// t0-t6: the frame before's depth, picture and vectors; this one's depth and vectors, the car's field, its picture.
/// u0-u1: the keys and the picture made.
const SRVS: u32 = 7;
const TABLE: u32 = 9;

#[repr(C)]
#[derive(Clone, Copy)]
struct Settings {
    to_now: [[f32; 4]; 3],
    to_before: [[f32; 4]; 3],
    before_to_its_before: [[f32; 4]; 3],
    moment: f32,
    masked: u32,
    travel: f32,
    unit: f32,
    render: [u32; 2],
    size: [u32; 2],
    vectors_size: [u32; 2],
    vectors_scale: [f32; 2],
}
const SETTINGS: u32 = (size_of::<Settings>() / 4) as u32;
const _: () = assert!(SETTINGS == 48);

/// One frame: its inputs in [`REST`], and the pictures FSR made in unordered access.
pub(crate) struct Inputs<'a> {
    pub depth: &'a ID3D12Resource,
    pub vectors: &'a ID3D12Resource,
    pub picture: &'a ID3D12Resource,
    pub outputs: &'a [ID3D12Resource],
    /// The moment of each output.
    pub phases: &'a [f32],
    /// The car's field ([`super::mask`]).
    pub field: Option<&'a ID3D12Resource>,
    pub size: [u32; 2],
    pub render: [u32; 2],
    pub vectors_size: [u32; 2],
    pub vectors_scale: [f32; 2],
    pub planes: [f32; 2],
    pub depth_inverted: bool,
    pub reset: bool,
    /// From this frame's clip space to the frame's before, and back.
    pub camera: [Matrix; 2],
}

/// How far the camera went ahead since the frame before (`to_now`: from its clip space), in metres: the depth is
/// inverted, so what is one near plane off has a depth of one. None where it turned by more than some 20 degrees.
fn travel(to_now: &Matrix, near: f32) -> Option<f32> {
    let ahead = -to_now[2][3] * near;
    (to_now[3][3] >= 0.94 && ahead.is_finite()).then_some(ahead)
}

static SHARED: std::sync::OnceLock<Result<Shared, String>> = std::sync::OnceLock::new();

/// Whether its programs are made, or could not be.
pub(super) fn settled() -> bool {
    SHARED.get().is_some()
}

pub(super) fn shared(device: &ID3D12Device) -> Result<&'static Shared, String> {
    SHARED
        .get_or_init(|| {
            let sources: Vec<String> = (0..PASSES).map(source).collect();
            Shared::with(device, SETTINGS, &sources, SRVS, TABLE)
        })
        .as_ref()
        .map_err(Clone::clone)
}

fn source(pass: usize) -> String {
    format!("#define PASS {pass}\n{SOURCE}")
}

/// Whether the card reads what it writes in `format`, which not every one does.
fn blends(device: &ID3D12Device, format: DXGI_FORMAT) -> bool {
    let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT { Format: format, ..Default::default() };
    // SAFETY: a plain question, answered into `support`.
    let answered = unsafe {
        device.CheckFeatureSupport(D3D12_FEATURE_FORMAT_SUPPORT, (&raw mut support).cast(), size_of_val(&support) as u32)
    };
    let both = D3D12_FORMAT_SUPPORT2_UAV_TYPED_LOAD | D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE;
    answered.is_ok() && support.Support2 & both == both
}

/// The textures of one frame, by size and format.
type Kind = [(u64, u32, i32); 3];

fn kind(f: &Inputs) -> Kind {
    [f.depth, f.vectors, f.picture].map(|t| {
        // SAFETY: a live resource.
        let desc = unsafe { t.GetDesc() };
        (desc.Width, desc.Height, desc.Format.0)
    })
}

/// The frame before, and the keys.
pub(crate) struct Edge {
    kind: Kind,
    /// Its depth, vectors and picture, resting in [`REST`].
    kept: [ID3D12Resource; 3],
    /// Rests in unordered access.
    keys: ID3D12Resource,
    /// Of the frame kept, if one is: the camera's way to the frame before it, and its render size.
    before: Option<(Matrix, [u32; 2])>,
}

// SAFETY: D3D12 resources are free-threaded.
unsafe impl Send for Edge {}

/// What a list may name and [`Edge`] does not hold any more: to be kept until it has run.
#[derive(Default)]
pub(crate) struct Old {
    edge: Option<Edge>,
    tables: Vec<Table>,
}

/// Records the edges of `f`'s outputs into `list`, and keeps `f` for the next frame.
pub(crate) fn record(edge: &mut Option<Edge>, old: &mut Old, list: &ID3D12GraphicsCommandList, f: &Inputs) -> Result<(), String> {
    let near = f.planes[0].min(f.planes[1]);
    let gone = travel(&f.camera[1], near).filter(|_| f.depth_inverted && !f.reset);
    let Some(gone) = gone.filter(|m| (KEPT_FROM..TRAVEL.end).contains(m) && f.render[0] * f.render[1] <= MOST) else {
        if let Some(edge) = edge {
            edge.before = None;
        }
        return Ok(());
    };
    let device = &crate::host::host().ok_or("no host device")?.device;
    let shared = shared(device)?;
    let kind = kind(f);
    // SAFETY: a live resource.
    let picture = crate::mvfg::read_format(unsafe { f.picture.GetDesc() }.Format);
    if !blends(device, picture) {
        return Err(format!("the card does not read pictures of format {} it writes", picture.0));
    }
    if edge.as_ref().is_some_and(|e| e.kind != kind) {
        old.edge = edge.take();
    }
    let edge = match edge {
        Some(edge) => edge,
        None => edge.insert(Edge::new(f, kind)?),
    };
    let made = match edge.before {
        Some((before, render)) if render == f.render && TRAVEL.contains(&gone) => {
            edge.make(list, f, &before, (gone, near), (device, shared), &mut old.tables)
        }
        _ => Ok(()),
    };
    edge.keep(list, f);
    made
}

impl Edge {
    fn new(f: &Inputs, kind: Kind) -> Result<Edge, String> {
        let like = |t: &ID3D12Resource| {
            // SAFETY: a live resource.
            let mut desc = unsafe { t.GetDesc() };
            desc.Alignment = 0;
            desc.Flags &= D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
            crate::dlssfg::texture(&desc, REST).ok_or("the frame before could not be kept")
        };
        Ok(Edge {
            kind,
            kept: [like(f.depth)?, like(f.vectors)?, like(f.picture)?],
            keys: texture(f.size, DXGI_FORMAT_R32_UINT, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, "the keys")?,
            before: None,
        })
    }

    fn make(
        &self,
        list: &ID3D12GraphicsCommandList,
        f: &Inputs,
        before: &Matrix,
        (travel, near): (f32, f32),
        (device, shared): (&ID3D12Device, &'static Shared),
        tables: &mut Vec<Table>,
    ) -> Result<(), String> {
        let read = crate::mvfg::read_format;
        // SAFETY: live resources.
        let [depth, vectors, picture] = [f.depth, f.vectors, f.picture].map(|t| read(unsafe { t.GetDesc() }.Format));
        let done = D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() };
        for (output, &moment) in f.outputs.iter().zip(f.phases) {
            let settings = Settings {
                to_now: columns(&f.camera[1]),
                to_before: columns(&f.camera[0]),
                before_to_its_before: columns(before),
                moment,
                masked: u32::from(f.field.is_some()),
                travel,
                unit: near / 0.05,
                render: f.render,
                size: f.size,
                vectors_size: f.vectors_size,
                vectors_scale: crate::mvfg::render_motion_scale(f.vectors_scale, f.render, f.vectors_size),
            };
            let table = shared.table()?;
            let set = shared.views(device, &table);
            set.srv(&self.kept[0], depth, 0, 0);
            set.srv(&self.kept[2], picture, 0, 1);
            set.srv(&self.kept[1], vectors, 0, 2);
            set.srv(f.depth, depth, 0, 3);
            set.srv(f.vectors, vectors, 0, 4);
            // (Without a field the slot is not read.)
            match f.field {
                Some(field) => set.srv(field, DXGI_FORMAT_R16G16_FLOAT, 0, 5),
                None => set.srv(f.vectors, vectors, 0, 5),
            }
            set.srv(f.picture, picture, 0, 6);
            set.uav(&self.keys, DXGI_FORMAT_R32_UINT, 7);
            set.uav(output, picture, 8);
            // SAFETY: an open list; every resource is in the state [`Inputs`] and [`Edge`] name, left there, and kept
            // by the caller until the list has run.
            unsafe {
                shared.begin(list, &table, SETTINGS, (&raw const settings).cast());
                for (pass, pipeline) in shared.pipelines.iter().enumerate() {
                    let over = if pass == PLACE { f.render } else { f.size };
                    list.ResourceBarrier(std::slice::from_ref(&done));
                    list.SetPipelineState(pipeline);
                    list.Dispatch(over[0].div_ceil(8), over[1].div_ceil(8), 1);
                }
                list.ResourceBarrier(std::slice::from_ref(&done));
            }
            tables.push(table);
        }
        Ok(())
    }

    fn keep(&mut self, list: &ID3D12GraphicsCommandList, f: &Inputs) {
        let (from, to) = (D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST);
        for (ours, theirs) in self.kept.iter().zip([f.depth, f.vectors, f.picture]) {
            // SAFETY: an open list and live textures of one kind, in [`REST`] and left there.
            unsafe {
                list.ResourceBarrier(&[transition(theirs, REST, from), transition(ours, REST, to)]);
                list.CopyResource(ours, theirs);
                list.ResourceBarrier(&[transition(theirs, from, REST), transition(ours, to, REST)]);
            }
        }
        self.before = Some((f.camera[0], f.render));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D3DCompile needs no device, so this runs without a card.
    #[test]
    fn every_pass_compiles() {
        for pass in 0..PASSES {
            crate::host::compile(&source(pass), windows::core::s!("main"), windows::core::s!("cs_5_1"))
                .unwrap_or_else(|e| panic!("pass {pass} did not compile: {e}"));
        }
    }

    #[test]
    fn the_way_ahead_is_in_metres() {
        // Inverted depth, the near plane at 0.05: w is the way ahead, z the near plane.
        let ahead = |metres: f32| {
            let mut m: Matrix = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
            m[2][3] = -metres / 0.05;
            m
        };
        assert!((travel(&ahead(1.5), 0.05).unwrap() - 1.5).abs() < 1e-5);
        assert!(travel(&ahead(-1.5), 0.05).unwrap() < 0.0, "backwards");
        let mut turned = ahead(1.5);
        turned[3][3] = 0.9;
        assert_eq!(travel(&turned, 0.05), None, "a hard turn");
    }

    #[test]
    fn the_shader_starts_where_the_frames_do() {
        let from = format!("#define FROM {:?}", TRAVEL.start);
        assert!(SOURCE.lines().any(|line| line == from));
        assert!(KEPT_FROM < TRAVEL.start);
    }
}
