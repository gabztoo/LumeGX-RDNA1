//! `LARP_SIMPLE_FLAT=1`, with the simple light: a flat fill. Outdoors a probe has the sky cube's light by direction, as in an
//! open street everywhere; in a room one even light of a fixed level, the same every way (`screenprobes_flat.hlsl`). The sun, the
//! lamps and the contact shade are the title's own, as ever.
//!
//! It hangs on nothing about the camera: no light is kept, by place or from frame to frame, the picture is not read, and how open a
//! place is, or whether a door is, is not measured. (Both were, in the occupancy grid about the camera: shades came, went and
//! moved as it did.) So neither that grid nor the title's openings are read or filled with it. What the simple light keeps, its filter, the picture's copy and the fill of the resolve's history are not made or run.
//!
//! `LARP_SIMPLE_FLAT_LEVELS=<room>,<day>,<street>`: a room's own light (the scene's units), the part a room has of the ground's
//! light outside, and the street's own light.

use super::super::*;

const SOURCE: &str = include_str!("../../screenprobes_flat.hlsl");
/// The levels where none are set.
const LEVELS: [f32; 3] = [0.03, 0.05, 0.015];

fn wanted(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}
/// Whether the simple light, where it is drawn, is the flat fill.
pub(crate) fn asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| wanted(std::env::var("LARP_SIMPLE_FLAT").ok().as_deref()))
}
/// Whether it is what is drawn now.
pub(crate) fn on() -> bool {
    asked() && super::on()
}

fn levels(value: Option<&str>) -> [f32; 3] {
    let Some(value) = value else { return LEVELS };
    let mut given = value.split(',').map(|v| v.trim().parse::<f32>().ok().filter(|v| v.is_finite() && *v >= 0.0));
    LEVELS.map(|own| given.next().flatten().unwrap_or(own))
}
fn text_of([room, day, street]: [f32; 3]) -> String {
    format!("#define FLAT_ROOM {room:?}\r\n#define FLAT_ROOM_DAY {day:?}\r\n#define FLAT_STREET {street:?}\r\n{}\r\n{SOURCE}", source())
}
pub(super) fn text() -> String {
    text_of(levels(std::env::var("LARP_SIMPLE_FLAT_LEVELS").ok().as_deref()))
}

/// Its program; none where it is not asked for or could not be made.
pub(in crate::screenprobes) fn pipe(device: &ID3D12Device, pass: &Pass) -> Option<&'static ID3D12PipelineState> {
    static PIPE: OnceLock<Option<ID3D12PipelineState>> = OnceLock::new();
    if !on() {
        return None;
    }
    PIPE.get_or_init(|| {
        let levels = levels(std::env::var("LARP_SIMPLE_FLAT_LEVELS").ok().as_deref());
        tracing::info!(?levels, "screen probes: the simple light is a flat fill (LARP_SIMPLE_FLAT, LARP_SIMPLE_FLAT_LEVELS)");
        crate::ours::codes(&text(), &[windows::core::s!("flat_probes")], windows::core::s!("cs_5_1"))
            .and_then(|c| crate::pipeline::ours_compute(device, &pass.root, &pass.root_bytes, &c[0]))
            .map_err(|e| tracing::error!("screen probes: the flat fill's program could not be made ({e})"))
            .ok()
    })
    .as_ref()
}

/// The placement and the probes' light, in the trace's place.
#[allow(clippy::too_many_arguments)]
pub(in crate::screenprobes) fn record(list: &HostList, device: &ID3D12Device, pass: &Pass, pipe: &ID3D12PipelineState, list7: &ID3D12GraphicsCommandList7, t: &Trace, probes: u64, table: u64, at: impl Fn(u32) -> D3D12_CPU_DESCRIPTOR_HANDLE) {
    // SAFETY: a live resource.
    let d = unsafe { t.depth_copy.texture.GetDesc() };
    let Some((depth_format, stencil_format)) = depth_views(d.Format) else { return };
    let (width, height) = (d.Width as u32, d.Height);
    switch::began();
    let cube = sky_cube_held();
    let (tile, sets) = t.grid;
    let mut constants = [0u32; CONSTANTS as usize];
    constants[0] = crate::frame::current() as u32;
    (constants[2], constants[3], constants[4], constants[5]) = (width, height, probes as u32, (probes / u64::from(sets)) as u32);
    (constants[7], constants[12], constants[16], constants[23]) = (u32::from(stencil_format.is_some()), INTERIOR_BITS, tile, sets);
    let g4 = sky::cube_alone(cube.is_some());
    let views = [
        (P_CAMERA, t.camera.gpu()),
        (P_K_NOW, t.k_now.gpu()),
        (P_K_BEFORE, t.k_before.gpu()),
        (P_RECORDS, t.records.gpu()),
        (P_MEANS, t.means.gpu()),
        (P_FLAGS, t.flags.gpu()),
    ];
    sky::note_depth(&t.depth_copy);
    t.records.shadow.gpu_writes(list, t.records.address, t.records.len);
    let l = &list.list();
    let wait = || barrier(list7, D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_BARRIER_SYNC_COMPUTE_SHADING);
    // SAFETY: an open list; slots of our heap; live buffers and textures the list holds; our heap, root signature and pipelines.
    unsafe {
        device.CreateShaderResourceView(&t.depth_copy.texture, Some(&srv(depth_format, 0)), at(0));
        if let Some(stencil) = stencil_format {
            device.CreateShaderResourceView(&t.depth_copy.texture, Some(&srv(stencil, 1)), at(1));
        }
        if let Some(cube) = &cube {
            crate::list::reads_kept(list, cube);
            device.CreateShaderResourceView(&cube.texture, Some(&srv_faces(DXGI_FORMAT_R11G11B10_FLOAT)), at(7));
            list.keep(&cube.texture);
        }
        bind(l, pass, table, &views);
        l.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, constants.as_ptr().cast(), 0);
        l.SetComputeRoot32BitConstants(P_G4, G4_CONSTANTS, g4.as_ptr().cast(), 0);
        crate::cardzones::own(list, "layer: screen probes, placement");
        l.SetPipelineState(&pass.place);
        l.Dispatch(constants[5].div_ceil(64), 1, 1);
        wait();
        crate::cardzones::own(list, "layer: screen probes, flat fill");
        l.SetPipelineState(pipe);
        let (x, y) = probe_groups(probes);
        l.Dispatch(x, y, 1);
    }
    for w in [&t.camera, &t.k_now, &t.k_before, &t.records, &t.means, &t.flags] {
        list.hold_copy(&w.shadow);
    }
    list.keep(&t.depth_copy.texture);
    buffers::traced(width, height, probes);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_asked_for_and_its_levels_are_read_one_by_one() {
        assert!(wanted(Some(" 1 ")) && !wanted(None) && !wanted(Some("0")));
        assert_eq!(levels(None), LEVELS);
        assert_eq!(levels(Some("0.1,,x")), [0.1, LEVELS[1], LEVELS[2]]);
        assert_eq!(levels(Some("1, 0,-2,9")), [1.0, 0.0, LEVELS[2]]);
    }

    /// It compiles, and reads neither the picture, the camera, the grid about it nor anything kept.
    #[test]
    fn its_program_compiles_and_keeps_nothing() {
        crate::host::compile(&text_of(LEVELS), windows::core::s!("flat_probes"), windows::core::s!("cs_5_1")).unwrap_or_else(|e| panic!("{e}"));
        let code: String = SOURCE.lines().map(|l| l.split("//").next().unwrap_or("")).collect::<Vec<_>>().join("\n");
        for word in ["history", "occ", "portal", "camera.", "basis", "eye()", "globals", "sky.Load", "sky.Store", "k_before", "resolved", "ray_offset"] {
            assert!(!code.contains(word), "{word}");
        }
    }
}
