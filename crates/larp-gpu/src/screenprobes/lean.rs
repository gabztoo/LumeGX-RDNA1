//! Passes that give what others of the lighting give with less work (`screenprobes_lean.hlsli`), each behind a switch of its
//! own, on or off where nothing is set as its default below says (`0` leaves it out):
//!
//! - `LARP_LIGHT_EXITS`: the mirror rays' exits march only the rays whose way over the picture meets sky or a surface
//!   outside; the others have no exit. The words the reflections read are the same.
//! - `LARP_LIGHT_STORE`: the light store holds the one term its readers take, 16 bytes a cell in place of 64, from the
//!   probes' means in place of their texels.
//! - `LARP_LAMP_REST`: the lamps' mean level reads no probe at full night, when nothing takes it (`lamp_level`, a `#define` of the
//!   pass's text).
//!
//! The first two's text goes behind the pass's for these programs alone: the others' text is as without them.

use super::*;
use windows::core::s;

const PART: &str = include_str!("../screenprobes_lean.hlsli");

/// What holds where `LARP_LIGHT_EXITS` is not set.
const EXITS_DEFAULT: bool = true;
/// What holds where `LARP_LIGHT_STORE` is not set.
const STORE_DEFAULT: bool = true;
/// What holds where `LARP_LAMP_REST` is not set.
const REST_DEFAULT: bool = true;

/// Whether the switch `name` is on (`default` where it is not set), said once; `why_not`: what it cannot go with, where
/// that is so.
fn asked(name: &str, default: bool, what: &str, why_not: Option<&str>) -> bool {
    let asked = larp_core::switch::on_or(name, default);
    match why_not {
        _ if !asked => {}
        Some(_) if !larp_core::switch::is_set(name) => {}
        Some(why) => tracing::warn!("screen probes: {name}=1 has no effect with {why}"),
        None => tracing::info!("screen probes: {what} ({name}=1)"),
    }
    asked && why_not.is_none()
}

pub(crate) fn exits_asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| asked("LARP_LIGHT_EXITS", EXITS_DEFAULT, "only the mirror rays whose way over the picture meets the outside are marched", None))
}
/// Whether the light store holds one term. Both lights share the store, and the trace reads it as it was where it does not
/// keep light by place.
pub(crate) fn small_store() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        // (Asked of the normal light: the simple one always keeps it.)
        let _light = crate::lighting::hold_to(crate::lighting::Light::Normal);
        let why = (!kept::on()).then_some("LARP_PROBE_KEPT_LIGHT=0 or LARP_LIGHT_SET=0");
        asked("LARP_LIGHT_STORE", STORE_DEFAULT, "the light store holds one term a cell, 16 bytes", why)
    })
}

/// Whether the lamps' level rests at full night: where the light kept by place serves in its stead, and no vehicle's shade reads it.
pub(crate) fn lamps_rest() -> bool {
    static ON: PerLight<bool> = PerLight::new();
    *ON.get_or_init(|| {
        let why = if !kept::on() { Some("LARP_PROBE_KEPT_LIGHT=0 or LARP_LIGHT_SET=0") } else { carshade::on().then_some("LARP_PROBE_CAR_SHADE=1") };
        asked("LARP_LAMP_REST", REST_DEFAULT, "the lamps' mean level rests at full night", why)
    })
}

fn text() -> String {
    format!("{}{PART}", source())
}

/// What the store's text says of a slot of 64 bytes, and of one of 16.
const SLOTS_OF: [(&str, &str); 2] = [("static const uint WC_SLOT = 64;", "static const uint WC_SLOT = 16;"), ("b.Load2(slot * WC_SLOT + 56)", "b.Load2(slot * WC_SLOT + 8)")];

/// `text` with the light store of one term, and its fill (`cache_fill_mean`) behind; none if it is not the text known.
pub(super) fn small_text(text: &str) -> Option<String> {
    let mut out = format!("#define WC_SMALL 1\r\n{text}{PART}");
    for (from, to) in SLOTS_OF {
        if out.matches(from).count() != 1 {
            return None;
        }
        out = out.replacen(from, to, 1);
    }
    Some(out)
}

/// The store's programs' text and its fill's entry, with [`small_store`].
pub(super) fn store_text() -> windows::core::Result<(String, windows::core::PCSTR)> {
    let text = small_text(source()).ok_or_else(|| windows::core::Error::new(windows::Win32::Foundation::E_UNEXPECTED, "the light store's text is not the one LARP_LIGHT_STORE knows"))?;
    Ok((text, s!("cache_fill_mean")))
}

const EXITS: [windows::core::PCSTR; 3] = [s!("view_rows"), s!("rows_table"), s!("exits_near")];

struct Programs {
    exits: Option<[ID3D12PipelineState; 3]>,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Programs {}
// SAFETY: as above.
unsafe impl Sync for Programs {}

/// The programs of the light held, those asked for; one that cannot be made leaves the way without it.
fn programs(device: &ID3D12Device, pass: &Pass) -> &'static Programs {
    static MADE: PerLight<Programs> = PerLight::new();
    MADE.get_or_init(|| {
        let made = |entries: &[windows::core::PCSTR]| -> windows::core::Result<Vec<ID3D12PipelineState>> {
            crate::ours::codes(&text(), entries, s!("cs_5_1"))?.iter().map(|code| crate::pipeline::ours_compute(device, &pass.root, &pass.root_bytes, code)).collect()
        };
        let made = |entries: &[windows::core::PCSTR]| made(entries).map_err(|e| tracing::error!("screen probes: a pass of less work could not be made ({e}); the one before runs")).ok();
        Programs {
            exits: (exits_asked() && miss_exits() && !simple::on()).then(|| made(&EXITS)).flatten().and_then(|p| p.try_into().ok()),
        }
    })
}

/// Makes them ahead (`super::warm`, `super::make`).
pub(super) fn warm(device: &ID3D12Device, pass: &Pass) {
    if exits_asked() {
        programs(device, pass);
    }
}

/// The exits' programs where asked for and the stencil is there, the last in `reflect_exits`' place behind [`rows`]. None:
/// `keep_view` and `reflect_exits` run.
pub(super) fn exits(device: &ID3D12Device, pass: &Pass, stencil: bool) -> Option<&'static [ID3D12PipelineState; 3]> {
    if !exits_asked() || !miss_exits() || simple::on() || !stencil {
        return None;
    }
    let pipes = programs(device, pass).exits.as_ref()?;
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| tracing::info!("reflections' exits: the rays that meet no outside in the picture are not marched (LARP_LIGHT_EXITS)"));
    Some(pipes)
}

/// In `keep_view`'s place, behind the trace: the rows of the picture that show the outside, and the view kept with `keep`.
/// `constants`: the trace's, which are bound, as are its views. It waits before and behind.
///
/// # Safety
/// An open list with the trace's views bound.
pub(super) unsafe fn rows(l: &ID3D12GraphicsCommandList, list7: &ID3D12GraphicsCommandList7, pipes: &[ID3D12PipelineState; 3], constants: &[u32; CONSTANTS as usize], keep: bool) {
    let wait = || barrier(list7, D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_BARRIER_SYNC_COMPUTE_SHADING);
    wait();
    // SAFETY: as the function's.
    unsafe {
        // (No history's size: the view is not kept.)
        if !keep {
            l.SetComputeRoot32BitConstants(P_CONSTANTS, 2, [0u32; 2].as_ptr().cast(), 10);
        }
        l.SetPipelineState(&pipes[0]);
        l.Dispatch(constants[2].div_ceil(16), constants[3].div_ceil(16), 1);
        if !keep {
            l.SetComputeRoot32BitConstants(P_CONSTANTS, 2, constants[10..12].as_ptr().cast(), 10);
        }
        wait();
        l.SetPipelineState(&pipes[1]);
        l.Dispatch(1, 1, 1);
    }
    wait();
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::worldcache::tests::{Card, bytes32};
    use super::*;

    const NEAR: f32 = 0.1;

    /// The part's programs compile behind either light's text, and the text of the others holds none of it.
    #[test]
    fn the_programs_compile() {
        assert!(!source().contains("exits_near") && !source().contains("cache_fill_mean"));
        for set in [&["WORLD_CACHE", "KEPT_LIGHT", "STREET_LIGHT", "OCC_OWN"][..], &[]] {
            crate::ours::codes(&format!("{}{PART}", source_with(true, false, set)), &EXITS, s!("cs_5_1")).expect("they compile");
        }
        let small = small_text(source()).expect("the store's text is the one known");
        crate::ours::codes(&small, &[s!("cache_room"), s!("cache_fill_mean"), s!("cache_emitters")], s!("cs_5_1")).expect("the small store's compile");
        assert!(small_text("").is_none() && small_text(&small).is_none());
    }

    /// A room 6 m wide and 7 m deep as the eye at 1.5 m sees it: a window of sky in the far wall (`open`) and a door in the
    /// right one that shows ground outside. A pixel's depth and its stencil.
    fn seen(x: f32, y: f32, open: bool) -> (f32, u32) {
        let way = [0.9 * x, 1.0, 0.5 * y];
        let (mut z, mut wall) = (7.0f32, 0);
        for (k, t) in [(1, 3.0 / way[0].abs()), (2, 1.5 / (-way[2]).max(1e-6)), (3, 1.2 / way[2].max(1e-6))] {
            if t < z {
                (z, wall) = (t, k);
            }
        }
        let p = way.map(|w| w * z);
        if open && wall == 0 && p[0].abs() < 1.1 && p[2] > -0.6 && p[2] < 0.7 {
            (0.0, 0)
        } else if open && wall == 1 && p[0] > 0.0 && p[1] > 4.0 && p[1] < 5.2 && p[2] < 0.6 {
            (z * 2.5, 0)
        } else {
            (z, INTERIOR_BITS)
        }
    }

    /// Every word is the one `reflect_exits` gives, over frames with and without an opening in view, and the view is kept with
    /// `keep` alone. On the software device.
    #[test]
    fn the_exits_left_out_are_none() {
        const W: u32 = 320;
        const H: u32 = 184;
        let card = Card::software();
        let whole = source_with(true, false, &["WORLD_CACHE", "KEPT_LIGHT", "OCC_OWN"]);
        let text = format!("{whole}{PART}");
        let pipes = EXITS.map(|e| card.pso(&text, e));
        let marched = card.pso(&whole, s!("reflect_exits"));
        let cells = (W / 2, H / 2);
        let mut camera = vec![0u32; 72];
        camera[2] = NEAR.to_bits();
        for (i, v) in [0.9f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.5, 0.0].iter().enumerate() {
            camera[4 + i] = v.to_bits();
        }
        camera[17] = (W as f32).to_bits();
        camera[18] = (H as f32).to_bits();
        let camera = card.input(&bytes32(&camera));
        let globals = card.input(&[0u8; 1024]);
        let sky = card.buffer(&vec![0u8; SKY_BYTES as usize]);
        // (Not zero: every word is to be written.)
        let fresh = || card.buffer(&vec![7u8; (cells.0 * cells.1 * 4) as usize]);
        let kept = card.texture(cells.0, cells.1, DXGI_FORMAT_R16G16B16A16_FLOAT, 8, &vec![0u8; (cells.0 * cells.1 * 8) as usize], true);
        // SAFETY: live buffers.
        let gpu = |r: &ID3D12Resource| unsafe { r.GetGPUVirtualAddress() };
        let mut found = Vec::new();
        for (open, keep) in [(true, false), (false, true), (true, true), (true, true)] {
            let picture: Vec<_> = (0..W * H).map(|i| seen(2.0 * ((i % W) as f32 + 0.5) / W as f32 - 1.0, 1.0 - 2.0 * ((i / W) as f32 + 0.5) / H as f32, open)).collect();
            let depth: Vec<u32> = picture.iter().map(|(z, _)| if *z > 0.0 { (1.0 - NEAR / z).to_bits() } else { 0 }).collect();
            let depth = card.texture(W, H, DXGI_FORMAT_R32_FLOAT, 4, &bytes32(&depth), false);
            let stencil = card.texture(W, H, DXGI_FORMAT_R32G32_UINT, 8, &bytes32(&picture.iter().flat_map(|(_, s)| [0, *s]).collect::<Vec<_>>()), false);
            let (cpu, table) = card.pass.table(&card.device);
            let at = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + (k * card.pass.step) as usize };
            // SAFETY: slots of our heap; live textures.
            unsafe {
                card.device.CreateShaderResourceView(&depth, Some(&srv(DXGI_FORMAT_R32_FLOAT, 0)), at(0));
                card.device.CreateShaderResourceView(&stencil, Some(&srv(DXGI_FORMAT_R32G32_UINT, 0)), at(1));
                card.device.CreateUnorderedAccessView(&kept, None::<&ID3D12Resource>, Some(&uav(DXGI_FORMAT_R16G16B16A16_FLOAT)), at(4));
            }
            let mut c = [0u32; CONSTANTS as usize];
            (c[2], c[3], c[7], c[10], c[11], c[12]) = (W, H, 1, cells.0, cells.1, INTERIOR_BITS);
            let (one, two) = (fresh(), fresh());
            let views = |words| [(P_WORDS, words), (P_CAMERA, gpu(&camera)), (P_SKY, gpu(&sky)), (P_GLOBALS, gpu(&globals))];
            let list7 = card.list.cast::<ID3D12GraphicsCommandList7>().expect("a list of today");
            // SAFETY: an open list; live buffers and textures; our heap and root signature.
            unsafe {
                bind(&card.list, &card.pass, table, &views(gpu(&one)));
                card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, c.as_ptr().cast(), 0);
                card.list.SetPipelineState(&marched);
                card.list.Dispatch(cells.0.div_ceil(8), cells.1.div_ceil(8), 1);
                bind(&card.list, &card.pass, table, &views(gpu(&two)));
                card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, c.as_ptr().cast(), 0);
                rows(&card.list, &list7, &pipes, &c, keep);
                card.list.SetPipelineState(&pipes[2]);
                card.list.Dispatch(cells.0.div_ceil(8), cells.1.div_ceil(8), 1);
            }
            card.uav_barrier();
            card.run();
            let n = u64::from(cells.0 * cells.1) * 4;
            let (one, two) = (card.read(&one, 0, n), card.read(&two, 0, n));
            let leave = one.chunks_exact(4).filter(|w| w[0] != 0).count();
            assert_eq!(one.chunks_exact(4).zip(two.chunks_exact(4)).filter(|(a, b)| a != b).count(), 0, "open {open}, keep {keep}: of {leave} that leave");
            found.push((open, leave, card.read(&sky, 128 + 56, 4)[0]));
        }
        println!("open, cells that leave, the view kept: {found:?}");
        assert!(found.iter().all(|f| if f.0 { f.1 > 50 } else { f.1 == 0 }));
        assert_eq!(found.iter().map(|f| f.2).collect::<Vec<_>>(), [0, 1, 1, 1], "the view is kept only where it is asked for");
    }

    /// The pass that looks for the mirror rays' ways out, recorded over a picture of `w` by `h` with its openings, everything it is
    /// bound with left bound, and what must live until the list has run.
    pub(in crate::screenprobes) fn exits_recorded(card: &Card, w: u32, h: u32) -> Vec<ID3D12Resource> {
        let text = format!("{}{PART}", source_with(true, false, &["WORLD_CACHE", "KEPT_LIGHT", "OCC_OWN"]));
        let pipes = EXITS.map(|e| card.pso(&text, e));
        let cells = (w / 2, h / 2);
        let mut camera = vec![0u32; 72];
        camera[2] = NEAR.to_bits();
        for (i, v) in [0.9f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.5, 0.0].iter().enumerate() {
            camera[4 + i] = v.to_bits();
        }
        (camera[17], camera[18]) = ((w as f32).to_bits(), (h as f32).to_bits());
        let (camera, globals, sky) = (card.input(&bytes32(&camera)), card.input(&[0u8; 1024]), card.buffer(&vec![0u8; SKY_BYTES as usize]));
        let words = card.buffer(&vec![0u8; (cells.0 * cells.1 * 4) as usize]);
        let kept = card.texture(cells.0, cells.1, DXGI_FORMAT_R16G16B16A16_FLOAT, 8, &vec![0u8; (cells.0 * cells.1 * 8) as usize], true);
        let picture: Vec<_> = (0..w * h).map(|i| seen(2.0 * ((i % w) as f32 + 0.5) / w as f32 - 1.0, 1.0 - 2.0 * ((i / w) as f32 + 0.5) / h as f32, true)).collect();
        let depth: Vec<u32> = picture.iter().map(|(z, _)| if *z > 0.0 { (1.0 - NEAR / z).to_bits() } else { 0 }).collect();
        let depth = card.texture(w, h, DXGI_FORMAT_R32_FLOAT, 4, &bytes32(&depth), false);
        let stencil = card.texture(w, h, DXGI_FORMAT_R32G32_UINT, 8, &bytes32(&picture.iter().flat_map(|(_, s)| [0, *s]).collect::<Vec<_>>()), false);
        let (cpu, table) = card.pass.table(&card.device);
        let at = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + (k * card.pass.step) as usize };
        let mut c = [0u32; CONSTANTS as usize];
        (c[2], c[3], c[7], c[10], c[11], c[12]) = (w, h, 1, cells.0, cells.1, INTERIOR_BITS);
        // SAFETY: slots of our heap; live textures and buffers; an open list; our heap and root signature.
        unsafe {
            let gpu = |r: &ID3D12Resource| r.GetGPUVirtualAddress();
            card.device.CreateShaderResourceView(&depth, Some(&srv(DXGI_FORMAT_R32_FLOAT, 0)), at(0));
            card.device.CreateShaderResourceView(&stencil, Some(&srv(DXGI_FORMAT_R32G32_UINT, 0)), at(1));
            card.device.CreateUnorderedAccessView(&kept, None::<&ID3D12Resource>, Some(&uav(DXGI_FORMAT_R16G16B16A16_FLOAT)), at(4));
            bind(&card.list, &card.pass, table, &[(P_WORDS, gpu(&words)), (P_CAMERA, gpu(&camera)), (P_SKY, gpu(&sky)), (P_GLOBALS, gpu(&globals))]);
            card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, c.as_ptr().cast(), 0);
            rows(&card.list, &card.list.cast().expect("a list of today"), &pipes, &c, false);
            card.list.SetPipelineState(&pipes[2]);
            card.list.Dispatch(cells.0.div_ceil(8), cells.1.div_ceil(8), 1);
        }
        std::mem::forget(pipes);
        vec![camera, globals, sky, words, kept, depth, stencil]
    }
}
