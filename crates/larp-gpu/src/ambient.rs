//! What a host without ray tracing does to the light the title's missed rays leave: the reflections' colour and the
//! volume particles are lit by are held under the light of the surfaces around each place.
//!
//! The title's indirect light comes from rays. On a host without ray queries nothing builds a structure and every walk
//! is a walk of an empty one (`larp_shader` `empty_walks`): every ray misses, and a miss brings the sky's light, in a
//! room too. The diffuse light the probes' rays would bring is ours to trace (`crate::screenprobes`). What is left:
//!
//! - behind the pass that writes the lit scene's colour (`CS_ApplyCombinedDeferred`, [`COMBINE`]) the mean light of
//!   the surfaces in view, eased over some frames ([`AVERAGE`]), and the light around each place, a grid of cells over
//!   the screen ([`CELLS`]) spread to the cells near them ([`SPREAD`]);
//! - behind `CS_RayMiss` ([`RAY_MISS`]) the misses' reflection scaled down ([`miss_scale`]), filled with the probes'
//!   light by day (`crate::screenprobes::reflections_filled`) and held under that light ([`hold`]);
//! - behind the last pass over the particles' light ([`PARTICLE_LIGHT`]) that volume held likewise;
//! - behind the reflections' filter ([`SPATIAL_FILTER`]) their colour cleared for the next frame.
//!
//! The textures are known by the views those programs bind ([`seen`]) and held weakly (a frame reset makes them anew,
//! and the old ones must go with their pool, `crate::poolheap`). Root signature, pipelines and views are ours; the
//! title's next draw or dispatch sets its own again (`crate::draw::State::after_foreign`).
//!
//! `LARP_AMBIENT_FILL=0` leaves the means and the holds out.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, Weak};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use crate::descriptor::View;
use crate::host::HostList;
use crate::pipeline::host::HostPipeline;
use crate::resource::HostTexture;


/// A view a dispatch binds: the stage, the table's slot, the entry and the view (`crate::draw`).
type Bound = (&'static str, u8, u32, View);

/// `CS_ApplyCombinedDeferred_1e5750b4`: writes the lit scene's colour (its
/// unordered view of a 16-bit float RGBA texture). Its twin `CS_ApplyCombinedDeferredAddFogMod` binds the same.
const COMBINE: &str = "577248728544d74b";
const COMBINE_FOG_MOD: &str = "e9f044cc2135ac16";

/// Whether a use of program `hash` is looked at here, or followed by a pass of ours, with some setting.
pub(crate) fn touches(hash: &str) -> bool {
    combines(hash) || [GATHER, RAY_MISS, SPATIAL_FILTER, PARTICLE_LIGHT].contains(&hash) || PROBES.contains(&hash)
}

fn combines(hash: &str) -> bool {
    hash == COMBINE || hash == COMBINE_FOG_MOD
}
/// `CS_FinalGather_1_1_1_0_a1d0fa7d`: reads the G-buffer's colour (its one
/// view of an RGBA8 typeless texture; the RGBA8 unorm ones it reads are
/// normals and material values).
const GATHER: &str = "940c2635dc1312f4";
/// `CS_RayMiss_de6b91a6`: writes the colour of the opaque reflections (its
/// unordered view of an R11G11B10 texture), which the spatial filter reads.
const RAY_MISS: &str = "06bb6e728c7c99bf";
/// `CS_SpatialFilter_be0b86ce`: the last reader of that colour in a frame.
/// Behind it the colour is cleared on a host without ray queries
/// ([`reflections_cleared`]): with the hit shading left out
/// (`crate::pipeline::make` `rt_resolve_left_out`) what no pass writes in a
/// frame would otherwise keep what an earlier one left.
const SPATIAL_FILTER: &str = "ff6fdf23ce0b9048";

/// `CS_SpatialFilterAlpha_08e7839f`: the last pass over the volume of the
/// light transparent surfaces and particles are drawn with.
const PARTICLE_LIGHT: &str = "0b922bb75dab88ed";

/// The light around a place, from a grid of cells over the screen ([`CELLS`],
/// [`SPREAD`]), in place of one mean of the whole screen for the holds.
/// `LARP_AMBIENT_LOCAL=0` takes the whole screen's mean.
fn local_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !std::env::var("LARP_AMBIENT_LOCAL").is_ok_and(|v| v.trim() == "0"))
}

/// The holds where nothing asks for others ([`hold`]): particles, reflections;
/// 0 for none. With every ray missing, the light particles are drawn with is
/// the sky's in a room too: dust lit as by the open sky shone as white specks
/// across rooms at night, and the blue haze over rooms at night was that
/// volume too. Missed reflections are held at the light around them: each
/// reflected the sky, which a capture of a room at night showed as blocky
/// sky-coloured tiles under the white glints on tables and counters.
const DEFAULT_HOLDS: [f32; 2] = [2.0, 1.0];

/// What the misses' reflection keeps on a host without ray queries
/// ([`miss_scale`]): every reflected ray misses there, and a miss reflects
/// the sky, so eyes and glass in a room's shadow shone with the sky where on
/// the console they reflect the room. Behind `CS_RayMiss` (and ahead of the
/// screen-space pass, which writes its own hits at full strength) the colour
/// is scaled by this.
const DEFAULT_MISS_SCALE: f32 = 0.25;

/// How many times the screen's eased light a texel of the light grid counts for at most.
const MOST_TIMES: f32 = 4.0;

/// 8 by 8 pixels to a group.
const BLOCK: u32 = 8;
/// Views in our heap, used as a ring: a pass takes four (t0, t1, u0, t2).
const VIEWS: u32 = 512;
const SLOT_VIEWS: u32 = 4;

/// The first of the next pass's views in the ring.
fn next_slot() -> u32 {
    (PASSES.fetch_add(1, Relaxed) % u64::from(VIEWS / SLOT_VIEWS)) as u32 * SLOT_VIEWS
}

thread_local! {
    /// The program of the stage whose views are being bound now (`crate::draw`).
    static CURRENT: std::cell::Cell<u8> = const { std::cell::Cell::new(NONE) };
}
const NONE: u8 = 0;
const IS_COMBINE: u8 = 1;
const IS_GATHER: u8 = 2;
const IS_RAY_MISS: u8 = 3;

/// The screen probes' temporal resolves (`CS_ScreenProbes_TemporalResolve`,
/// its `_ReflectiveCaustics` and `_CB` forms, of both its source versions):
/// with empty walks every probe ray misses and brings the sky's light, also
/// the rough specular light rough floors indoors show (Old Wolf v0.3.3).
pub(crate) const PROBES: [&str; 6] = [
    "2fc5d11ece80c884",
    "34fb51b8a0312e82",
    "5053352ac4370ca1",
    "2bed88a03a2f5558",
    "cf76630573822d04",
    "3b4f6eb5edb79848",
];

/// The textures the passes work on: the scene's colour and the G-buffer's.
static SCENE: Mutex<Option<Weak<HostTexture>>> = Mutex::new(None);
static ALBEDO: Mutex<Option<Weak<HostTexture>>> = Mutex::new(None);
static REFLECTIONS: Mutex<Option<Weak<HostTexture>>> = Mutex::new(None);
thread_local! {
    /// The reflections' colour this thread bound last for `CS_RayMiss`. The title runs that
    /// pass twice a frame, on two lists recorded by two threads at once, each into its own
    /// texture: with the one slot above, a thread could scale and hold the other's texture
    /// and leave its own whole, the sky at full strength on skin, glass and paint for a frame.
    static BOUND_REFLECTIONS: std::cell::RefCell<Option<Weak<HostTexture>>> = const { std::cell::RefCell::new(None) };
}

/// The reflections' colour the last ray miss dispatch recorded on this thread writes.
fn bound_reflections() -> Option<std::sync::Arc<HostTexture>> {
    BOUND_REFLECTIONS.with(|b| b.borrow().as_ref().and_then(Weak::upgrade))
}
/// The textures `CS_RayMiss` wrote, each once ([`cleared_behind`]).
static MISSED: Mutex<Vec<Weak<HostTexture>>> = Mutex::new(Vec::new());

/// Which of `missed`, what the ray miss passes wrote, a filter that reads `read` is done with: its own alone.
/// The title records those passes and the filter on several threads, and what this thread's last ray miss wrote
/// can be another reflection (the water's), still to be read: cleared, it is black for a frame.
fn cleared_behind<T>(read: &[std::sync::Arc<T>], missed: &[Weak<T>]) -> Vec<std::sync::Arc<T>> {
    let mut out: Vec<std::sync::Arc<T>> = Vec::new();
    for r in read {
        if missed.iter().any(|m| m.as_ptr() == std::sync::Arc::as_ptr(r)) && !out.iter().any(|o| std::sync::Arc::ptr_eq(o, r)) {
            out.push(r.clone());
        }
    }
    out
}

/// Behind the reflections' filter `p`: the colour it read cleared for the next frame.
fn clear_filtered(list: &HostList, state: &mut crate::draw::State, p: &HostPipeline) {
    let read: Vec<_> = state
        .table_views(p, true)
        .iter()
        .filter(|(_, _, _, v)| matches!(v, View::Shader(..) | View::Placed(false, ..)))
        .filter_map(|(_, _, _, v)| crate::screenprobes::texture_of(v).map(|(_, t)| t))
        .collect();
    let own = cleared_behind(&read, &MISSED.lock().unwrap_or_else(|e| e.into_inner()));
    // How often this thread's last ray miss wrote another one, said at 1, 2, 4, 8...
    static SEEN: AtomicU64 = AtomicU64::new(0);
    static OTHER: AtomicU64 = AtomicU64::new(0);
    let seen = SEEN.fetch_add(1, Relaxed) + 1;
    let last = bound_reflections();
    let other = last.as_ref().is_some_and(|l| !own.iter().any(|o| std::sync::Arc::ptr_eq(o, l)));
    let others = OTHER.fetch_add(u64::from(other), Relaxed) + u64::from(other);
    if (other && others.is_power_of_two()) || seen.is_power_of_two() {
        tracing::info!(
            filters = seen,
            another = others,
            own = own.len(),
            read = read.len(),
            "light holds: the reflections' filter clears what it read; `another`: how often this thread's last ray miss wrote another"
        );
    }
    // Where its own is not known, this thread's last, as ever.
    for target in if own.is_empty() { last.as_slice() } else { &own } {
        scale_reflections(list, state, target, 0.0, &None);
    }
}
/// Passes recorded since the start.
static PASSES: AtomicU64 = AtomicU64::new(0);
static GIVEN_UP: OnceLock<String> = OnceLock::new();

fn give_up(why: String) {
    if GIVEN_UP.set(why.clone()).is_ok() {
        tracing::warn!("light holds: given up for the run: {why}");
    }
}

/// Whether the means are made and the light held: on a host whose walks are empty, unless
/// `LARP_AMBIENT_FILL=0`.
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        !larp_shader::emit::host_ray_queries() && !larp_shader::emit::lowered_walks()
            && !std::env::var("LARP_AMBIENT_FILL").is_ok_and(|v| v.trim().parse::<f32>().is_ok_and(|f| f <= 0.0))
    })
}

/// What a hold keeps under a multiple of the light of the surfaces around it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    Particles,
    Reflections,
}

/// The multiple of the light around a place that `what` is held under (0: not
/// held): `LARP_HOLD_PARTICLES`, `LARP_HOLD_REFLECTIONS`, or [`DEFAULT_HOLDS`].
/// Only where the means are made ([`on`]).
fn hold(what: Held) -> f32 {
    static ASKED: OnceLock<[f32; 2]> = OnceLock::new();
    ASKED.get_or_init(|| {
        let read = |name: &str, default: f32| {
            std::env::var(name)
                .ok()
                .and_then(|v| v.trim().parse::<f32>().ok())
                .filter(|f| f.is_finite() && *f >= 0.0)
                .unwrap_or(default)
        };
        [read("LARP_HOLD_PARTICLES", DEFAULT_HOLDS[0]), read("LARP_HOLD_REFLECTIONS", DEFAULT_HOLDS[1])]
    })[what as usize]
}

/// The scale of the misses' reflection (`LARP_RT_MISS_SCALE` or [`DEFAULT_MISS_SCALE`]).
fn miss_scale() -> f32 {
    static ASKED: OnceLock<f32> = OnceLock::new();
    *ASKED.get_or_init(|| {
        std::env::var("LARP_RT_MISS_SCALE")
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|f| f.is_finite() && *f >= 0.0)
            .unwrap_or(DEFAULT_MISS_SCALE)
    })
}

/// The root argument (slot, dword) by which the title tells `CS_RayMiss` whose reflections it makes, and its word for the
/// water's: 0 is the opaque surfaces', 1 the see-through ones'. The program picks the picture's size by it, and one step is
/// the water's alone.
const WHOSE: (u8, u32) = (2, 0);
const WATERS: u32 = 2;

/// What holds where `LARP_WATER_REFLECTIONS` is not set.
const WATER_DEFAULT: bool = true;

/// Whether water outdoors keeps the sky its missed rays bring, neither scaled nor held: there the sky is what it reflects. Scaled and
/// held under the light of the surfaces about it, as a room's reflections are, open water was dark by day and black at dusk. That this
/// is the fault, and the switch's name, are Ticklect's (gabztoo/LumeGX-RDNA1 #328).
fn water_whole() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on_or("LARP_WATER_REFLECTIONS", WATER_DEFAULT))
}

/// Of water the marks of the rooms ([`crate::screenprobes::rooms_marked`]); `None` for all else.
type Water = Option<Option<(std::sync::Arc<HostTexture>, D3D12_SHADER_RESOURCE_VIEW_DESC)>>;

/// The view of the rooms' marks at `at`, or a null one of its kind, and what the pass's constants say of `water`: 0 it is none,
/// 1 it is all outdoors (no marks are known), 2 the marks say where.
fn water_view(device: &ID3D12Device, list: &HostList, water: &Water, at: D3D12_CPU_DESCRIPTOR_HANDLE) -> u32 {
    let marks = water.as_ref().and_then(Option::as_ref);
    let none = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R32G32_UINT,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, ..Default::default() } },
    };
    if let Some((depth, _)) = marks {
        crate::list::reads_kept(list, depth);
        list.keep(&depth.texture);
    }
    // SAFETY: a slot of our heap; a live texture the list keeps, or none.
    unsafe { device.CreateShaderResourceView(marks.map(|m| &m.0.texture), Some(marks.map_or(&none, |m| &m.1)), at) };
    u32::from(water.is_some()) + u32::from(marks.is_some())
}

/// Where `CS_RayMiss` binds the rays' words, a word a texel of the reflections (`Srv` slot, entry), and the word's mark that no
/// ray was sent for the texel (all bits set: nothing there reflects).
const RAYS: (u8, u32) = (1, 11);
const NO_RAY: u32 = 1 << 29;

/// What holds where `LARP_REFLECTIONS_NO_RAY` is not set.
const NO_RAY_DEFAULT: bool = false;

/// Whether a reflection's texel no ray was sent for is made black behind the ray misses. None of the title's passes writes such a
/// texel, so it holds what was there before. The land's filter and the see-through surfaces' resolve ask the ray's word before they
/// read a texel; the water's resolve (`CS_TemporalResolve2_Water`) does not where it finds no ray near a pixel: it takes the nearest
/// of ten texels that is not black. That those need the ray's word is TibixDev's finding (iceboerg00/larp-amd #720), who asks for
/// it in the water's program; black here says the same to it.
fn no_ray_black() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on_or("LARP_REFLECTIONS_NO_RAY", NO_RAY_DEFAULT))
}

/// The rays' words the dispatch of `p` just recorded read, where they are of the size of `target`.
fn rays_of(state: &crate::draw::State, p: &HostPipeline, target: &HostTexture) -> Option<std::sync::Arc<HostTexture>> {
    let found = state
        .table_views(p, true)
        .iter()
        .find(|(_, slot, entry, v)| (*slot, *entry) == RAYS && matches!(v, View::Shader(..) | View::Placed(false, ..)))
        .and_then(|(_, _, _, v)| crate::screenprobes::texture_of(v));
    // SAFETY: live resources.
    let fits = found.filter(|(_, t)| unsafe { words_fit(&t.texture.GetDesc(), &target.texture.GetDesc()) }).map(|(_, t)| t);
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        if fits.is_some() {
            tracing::info!("light holds: a reflection's texel no ray was sent for is black (LARP_REFLECTIONS_NO_RAY=0 leaves what it held)");
        } else {
            tracing::warn!("light holds: the reflections' rays are not where they were expected; texels no ray was sent for keep what they held");
        }
    });
    fits
}
fn words_fit(words: &D3D12_RESOURCE_DESC, target: &D3D12_RESOURCE_DESC) -> bool {
    matches!(words.Format, DXGI_FORMAT_R32_UINT | DXGI_FORMAT_R32_TYPELESS)
        && words.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && (words.DepthOrArraySize, words.SampleDesc.Count) == (1, 1)
        && (words.Width, words.Height) == (target.Width, target.Height)
}

/// Whether the misses' scaling also turns what is not a number black
/// (`LARP_RT_FINITE`, on unless `0`): a texel of the reflections' colour
/// holding an infinity or a NaN is written as zero instead of scaled. A NaN
/// times the scale stays a NaN, and the spatial filter behind it and the
/// temporal resolve after it would carry it on into blocks that stay. Old
/// Wolf v0.3.3 (bymsec/victory-rx580 6f69333, 7def546) guards the lighting
/// images it writes so. Finite texels are scaled as before.
fn finite_only() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !std::env::var("LARP_RT_FINITE").is_ok_and(|v| v.trim() == "0"))
}

/// The stage of program `hash` has its views bound now (`crate::draw`);
/// `None` when that is over.
pub(crate) fn binding(hash: Option<&str>) {
    if !on() && !reflections_cleared() {
        return;
    }
    CURRENT.set(match hash {
        Some(h) if on() && combines(h) => IS_COMBINE,
        Some(GATHER) if on() => IS_GATHER,
        Some(RAY_MISS) if reflections_cleared() => IS_RAY_MISS,
        _ => NONE,
    });
}

/// Whether [`hold_pass`] can hold the light of `d`: a volume of float light (the particles' and the air's light),
/// or, with `volume` false, the reflections' colour.
fn holds(d: &D3D12_RESOURCE_DESC, volume: bool) -> bool {
    if volume {
        let float = matches!(
            d.Format,
            DXGI_FORMAT_R11G11B10_FLOAT | DXGI_FORMAT_R16G16B16A16_FLOAT | DXGI_FORMAT_R32G32B32A32_FLOAT
        );
        d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D && float
    } else {
        d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D && d.Format == DXGI_FORMAT_R11G11B10_FLOAT
    }
}

/// The textures `views` bind for writing, each once, as `copy` finds them.
fn written<T>(views: &[Bound], copy: impl Fn(&View) -> Option<std::sync::Arc<T>>) -> Vec<std::sync::Arc<T>> {
    let mut out: Vec<std::sync::Arc<T>> = Vec::new();
    for (_, _, _, view) in views {
        if matches!(view, View::Unordered(..) | View::Placed(true, ..))
            && let Some(c) = copy(view)
            && !out.iter().any(|o| std::sync::Arc::ptr_eq(o, &c))
        {
            out.push(c);
        }
    }
    out
}

/// The textures the dispatch of `p` just recorded writes that [`hold_pass`] can hold. They come from its own
/// views: the title swaps two or three textures of a kind, frame by frame, and the others are being read, on
/// the compute queue too, when this one is written.
fn written_light(state: &crate::draw::State, p: &HostPipeline, volume: bool) -> Vec<std::sync::Arc<HostTexture>> {
    let mut out = written(&state.table_views(p, true), |v| crate::screenprobes::texture_of(v).map(|(_, t)| t));
    // SAFETY: a live resource.
    out.retain(|t| holds(&unsafe { t.texture.GetDesc() }, volume));
    out
}

/// A view of `copy` is bound (`crate::draw` `readable`): `unordered`, an
/// unordered access view. Kept if it is one the pass works on.
pub(crate) fn seen(copy: &std::sync::Arc<HostTexture>, unordered: bool) {
    let now = CURRENT.get();
    if now == NONE {
        return;
    }
    // SAFETY: a live resource.
    let format = unsafe { copy.texture.GetDesc() }.Format;
    let slot = match (now, unordered, format) {
        (IS_COMBINE, true, DXGI_FORMAT_R16G16B16A16_FLOAT) => &SCENE,
        (IS_GATHER, false, DXGI_FORMAT_R8G8B8A8_TYPELESS) => &ALBEDO,
        (IS_RAY_MISS, true, DXGI_FORMAT_R11G11B10_FLOAT) => &REFLECTIONS,
        _ => return,
    };
    let mut kept = slot.lock().unwrap_or_else(|e| e.into_inner());
    if kept.as_ref().and_then(Weak::upgrade).is_some_and(|k| std::sync::Arc::ptr_eq(&k, copy)) {
        return;
    }
    *kept = Some(std::sync::Arc::downgrade(copy));
    drop(kept);
    // Said once a texture: the title swaps two or three reflection textures every frame, which
    // made some 30 lines a second of the log.
    static SAID: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());
    {
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        let raw = copy.texture.as_raw() as usize;
        if said.contains(&raw) || said.len() >= 64 {
            return;
        }
        said.push(raw);
    }
    // SAFETY: a live resource.
    let d = unsafe { copy.texture.GetDesc() };
    tracing::info!(
        what = if now == IS_RAY_MISS {
            "the reflections' colour"
        } else if unordered {
            "the scene's colour"
        } else {
            "the G-buffer's colour"
        },
        size = format_args!("{}x{}", d.Width, d.Height),
        format = d.Format.0,
        texture = ?copy.texture.as_raw(),
        "light holds: a texture of their passes found"
    );
}

/// A dispatch of program `hash` was recorded into `list` (`crate::draw`): the
/// means behind the one that writes the scene's colour, the scale, the fill
/// and the holds behind those that write what the missed rays brought.
pub(crate) fn dispatched(list: &HostList, state: &mut crate::draw::State, p: &HostPipeline) {
    let Some(stage) = p.stages.first() else { return };
    let hash = stage.shader.hash.as_str();
    if GIVEN_UP.get().is_some() {
        return;
    }
    match hash {
        SPATIAL_FILTER if reflections_cleared() => clear_filtered(list, state, p),
        crate::screenprobes::smoke::LIGHTS if on() => {
            let views = state.table_views(p, true);
            crate::screenprobes::smoke::lit(list, state, &views);
        }
        PARTICLE_LIGHT if on() && hold(Held::Particles) > 0.0 => {
            for v in &written_light(state, p, true) {
                hold_pass(list, state, v, hold(Held::Particles), false, &None, None);
            }
        }
        RAY_MISS if reflections_cleared() => {
            let target = written_light(state, p, false).pop();
            BOUND_REFLECTIONS.with(|b| *b.borrow_mut() = target.as_ref().map(std::sync::Arc::downgrade));
            let Some(target) = target else { return };
            {
                let mut missed = MISSED.lock().unwrap_or_else(|e| e.into_inner());
                missed.retain(|m| m.strong_count() > 0);
                if !missed.iter().any(|m| m.as_ptr() == std::sync::Arc::as_ptr(&target)) {
                    missed.push(std::sync::Arc::downgrade(&target));
                }
            }
            let whose = state.user_value(true, WHOSE.0, larp_shader::RootType::Constants, WHOSE.1);
            let water: Water = (whose == WATERS && water_whole()).then(crate::screenprobes::rooms_marked);
            if let Some(marks) = &water {
                static SAID: std::sync::Once = std::sync::Once::new();
                SAID.call_once(|| tracing::info!(rooms_known = marks.is_some(), "light holds: water outdoors keeps the sky it reflects (LARP_WATER_REFLECTIONS)"));
            }
            let scale = miss_scale();
            // In a room the light of the probes our rays filled along the mirror ray, in place of all that follows.
            if crate::screenprobes::mirror::on() {
                let views = state.table_views(p, true);
                let held = if on() { hold(Held::Reflections) } else { 0.0 };
                if crate::screenprobes::mirror::reflected(list, state, &views, &target, (scale, held, water.is_some())) {
                    return;
                }
            }
            if scale < 1.0 {
                scale_reflections(list, state, &target, scale, &water);
            }
            // The reflections' fill: the misses inside take the probes' light by daylight.
            crate::screenprobes::reflections_filled(list, state, &target);
            let factor = hold(Held::Reflections);
            if factor > 0.0 && on() {
                let rays = no_ray_black().then(|| rays_of(state, p, &target)).flatten();
                hold_pass(list, state, &target, factor, true, &water, rays.as_ref());
            }
        }
        h if on() && combines(h) => means(list, state),
        _ => {}
    }
}

/// The mean light of the surfaces in view and the light around each place, from
/// the scene's colour the title's pass just wrote.
///
/// Reads and writes: all three read the scene's colour or none, and write the
/// level's buffer alone: the average its byte 8, the cells theirs (they read
/// that byte), the spread its own (it reads both). So each waits for the one
/// before on that buffer only, the first for the title's pass, and nothing
/// waits for the last here: what reads the buffer (the holds, next frame's
/// average) waits itself, and what writes the scene's colour next waits for the
/// title's own pass, and so for these, which are recorded right behind it.
fn means(list: &HostList, state: &mut crate::draw::State) {
    let upgrade = |m: &Mutex<Option<Weak<HostTexture>>>| m.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(Weak::upgrade);
    let (Some(scene), Some(albedo)) = (upgrade(&SCENE), upgrade(&ALBEDO)) else { return };
    // SAFETY: live resources.
    let (sd, ad) = unsafe { (scene.texture.GetDesc(), albedo.texture.GetDesc()) };
    if (sd.Width, sd.Height) != (ad.Width, ad.Height) {
        return;
    }
    let Some(host) = crate::host::host() else { return };
    let Some(pass) = pass(&host.device) else { return };
    let (width, height) = (sd.Width as u32, sd.Height);
    let slot = next_slot();
    let cpu = |at: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + ((slot + at) * pass.step) as usize };
    let read = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, ..Default::default() },
        },
    };
    let write = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 } },
    };
    let Ok(list7) = list.list().cast::<ID3D12GraphicsCommandList7>() else { return };
    let l = &list.list();
    // SAFETY: an open list; slots of our heap; live textures the list's uses
    // hold; our heap, root signature and pipelines, live for the process.
    unsafe {
        host.device.CreateShaderResourceView(&albedo.texture, Some(&read), cpu(0));
        host.device.CreateUnorderedAccessView(&scene.texture, None::<&ID3D12Resource>, Some(&write), cpu(2));
        l.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        l.SetComputeRootSignature(&pass.root);
        l.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu + u64::from(slot * pass.step) });
        record_means(l, &list7, pass, width, height, |zone| crate::cardzones::own(list, zone));
    }
    list.keep(&scene.texture);
    list.keep(&albedo.texture);
    list.keep(&pass.level);
    state.after_foreign(list);
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| tracing::info!(width, height, "light holds: the light around each place taken behind CS_ApplyCombinedDeferred"));
}

/// The dispatches of [`means`] and the waits between them.
///
/// # Safety
/// An open list with our heap, root signature and the table of the scene's
/// colour and the G-buffer's bound.
unsafe fn record_means(l: &ID3D12GraphicsCommandList, list7: &ID3D12GraphicsCommandList7, pass: &Pass, width: u32, height: u32, zone: impl Fn(&'static str)) {
    let written = D3D12_GLOBAL_BARRIER {
        SyncBefore: D3D12_BARRIER_SYNC_COMPUTE_SHADING,
        SyncAfter: D3D12_BARRIER_SYNC_COMPUTE_SHADING,
        AccessBefore: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
        AccessAfter: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
    };
    let between = || {
        let b = D3D12_BUFFER_BARRIER {
            SyncBefore: D3D12_BARRIER_SYNC_COMPUTE_SHADING,
            SyncAfter: D3D12_BARRIER_SYNC_COMPUTE_SHADING,
            AccessBefore: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
            AccessAfter: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
            // SAFETY: borrowed for the call below; not released.
            pResource: unsafe { std::mem::transmute_copy(&pass.level) },
            Offset: 0,
            Size: u64::MAX,
        };
        let group = D3D12_BARRIER_GROUP { Type: D3D12_BARRIER_TYPE_BUFFER, NumBarriers: 1, Anonymous: D3D12_BARRIER_GROUP_0 { pBufferBarriers: &b } };
        // SAFETY: an open list; a group pointing at a live barrier of a live buffer.
        unsafe { list7.Barrier(&[group]) };
    };
    // SAFETY: as the function's.
    unsafe {
        let constants = [MOST_TIMES.to_bits(), width, height];
        l.SetComputeRoot32BitConstants(0, constants.len() as u32, constants.as_ptr().cast(), 0);
        l.SetComputeRootUnorderedAccessView(2, pass.level.GetGPUVirtualAddress());
        // The title's pass wrote the scene's colour as unordered access, and a hold may still read the level.
        if pass.by_cells {
            zone("layer: light grid, cells");
            list7.Barrier(&[barrier_group(&written)]);
            l.SetPipelineState(&pass.cells);
            l.Dispatch(CELLS_WIDE.div_ceil(8), CELLS_HIGH.div_ceil(8), 1);
            zone("layer: light grid, spread and the surfaces' mean");
            between();
            l.SetPipelineState(&pass.spread);
            l.Dispatch(CELLS_WIDE.div_ceil(8), CELLS_HIGH.div_ceil(8), 1);
            l.SetPipelineState(&pass.average);
            l.Dispatch(1, 1, 1);
            return;
        }
        zone("layer: surfaces' mean light");
        list7.Barrier(&[barrier_group(&written)]);
        l.SetPipelineState(&pass.average);
        l.Dispatch(1, 1, 1);
        if local_on() {
            zone("layer: light grid, cells");
            between();
            l.SetPipelineState(&pass.cells);
            l.Dispatch(CELLS_WIDE.div_ceil(8), CELLS_HIGH.div_ceil(8), 1);
            zone("layer: light grid, spread");
            between();
            l.SetPipelineState(&pass.spread);
            l.Dispatch(CELLS_WIDE.div_ceil(8), CELLS_HIGH.div_ceil(8), 1);
        }
    }
}

/// Whether the reflections' colour is cleared behind its filter each frame
/// ([`SPATIAL_FILTER`]): on a host without ray queries, unless
/// `LARP_RT_RESOLVES=1` keeps the hit shading.
fn reflections_cleared() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        !larp_shader::emit::host_ray_queries() && !larp_shader::emit::lowered_walks() && !std::env::var("LARP_RT_RESOLVES").is_ok_and(|v| v.trim() == "1")
    })
}

/// The global barrier around a pass of ours that reads and writes what the
/// title's passes do as unordered access and shader resources.
fn our_barrier(before: D3D12_BARRIER_SYNC, after: D3D12_BARRIER_SYNC) -> D3D12_GLOBAL_BARRIER {
    D3D12_GLOBAL_BARRIER {
        SyncBefore: before,
        SyncAfter: after,
        AccessBefore: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS | D3D12_BARRIER_ACCESS_SHADER_RESOURCE,
        AccessAfter: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS | D3D12_BARRIER_ACCESS_SHADER_RESOURCE,
    }
}

fn barrier_group(g: &D3D12_GLOBAL_BARRIER) -> D3D12_BARRIER_GROUP {
    D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_GLOBAL,
        NumBarriers: 1,
        Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: g },
    }
}

/// The view of the exits' buffer as raw dwords, read ([`scale_reflections`], [`hold_pass`]): all of `exits`, or a null one.
pub(crate) fn exits_read(exits: Option<&ID3D12Resource>) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    // SAFETY: a plain query of a live buffer.
    let words = exits.map_or(1920 * 1088, |e| (unsafe { e.GetDesc() }.Width / 4) as u32);
    D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_SRV { FirstElement: 0, NumElements: words, StructureByteStride: 0, Flags: D3D12_BUFFER_SRV_FLAG_RAW },
        },
    }
}

/// The reflections' colour times `scale`: 0 behind the spatial filter (cleared
/// for the next frame), the misses' scale behind `CS_RayMiss` (the same
/// pipeline), which writes a texel that is not a number as zero
/// ([`finite_only`]) and leaves whole what the pixel's mirror ray sees through
/// an opening ([`crate::screenprobes::exits`]), and of `water` what is outdoors.
fn scale_reflections(list: &HostList, state: &mut crate::draw::State, target: &std::sync::Arc<HostTexture>, scale: f32, water: &Water) {
    let Some(host) = crate::host::host() else { return };
    let Some(pass) = pass(&host.device) else { return };
    // SAFETY: a live resource.
    let d = unsafe { target.texture.GetDesc() };
    // A view of one 2D image only: an array's or a volume's view of that
    // kind is an invalid call, which removes the device (a filter taken for
    // the transparent reflections' wrote 32x16 arrays of 64).
    if d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || d.DepthOrArraySize != 1 {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(layers = d.DepthOrArraySize, "scaling pass: an image of several layers is left as it is (said once)");
        });
        return;
    }
    let (width, height) = (d.Width as u32, d.Height);
    // This frame's exits, where the misses' reflection is scaled: whole where the mirror ray leaves the room.
    let exits = (scale > 0.0).then(crate::screenprobes::exits).flatten();
    let flags = u32::from(scale > 0.0 && finite_only()) | (u32::from(exits.is_some()) << 1);
    let mut constants = [scale.to_bits(), width, height, flags, exits.as_ref().map_or(0, |(_, across, down)| across | down << 16), 0];
    let slot = next_slot();
    let cpu = |at: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + ((slot + at) * pass.step) as usize };
    let write = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R11G11B10_FLOAT,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 } },
    };
    let into = our_barrier(D3D12_BARRIER_SYNC_ALL_SHADING, D3D12_BARRIER_SYNC_COMPUTE_SHADING);
    let out = our_barrier(D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_BARRIER_SYNC_ALL_SHADING);
    let Ok(list7) = list.list().cast::<ID3D12GraphicsCommandList7>() else { return };
    crate::cardzones::own(list, if scale > 0.0 { "layer: reflections scaled" } else { "layer: reflections cleared" });
    let l = &list.list();
    // SAFETY: an open list; slots of our heap; a live texture the list's
    // uses hold and our own buffer; our heap, root signature and pipeline,
    // live for the process.
    unsafe {
        // The exits' view, or a null one of its kind.
        let buffer = exits.as_ref().map(|e| &e.0);
        host.device.CreateShaderResourceView(buffer, Some(&exits_read(buffer)), cpu(0));
        *constants.last_mut().unwrap() = water_view(&host.device, list, water, cpu(1));
        host.device.CreateUnorderedAccessView(&target.texture, None::<&ID3D12Resource>, Some(&write), cpu(2));
        list7.Barrier(&[barrier_group(&into)]);
        l.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        l.SetComputeRootSignature(&pass.root);
        l.SetPipelineState(&pass.clear);
        l.SetComputeRoot32BitConstants(0, constants.len() as u32, constants.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu + u64::from(slot * pass.step) });
        l.Dispatch(width.div_ceil(BLOCK), height.div_ceil(BLOCK), 1);
        list7.Barrier(&[barrier_group(&out)]);
    }
    list.keep(&target.texture);
    if let Some((exits, _, _)) = &exits {
        list.keep(exits);
    }
    state.after_foreign(list);
}

/// The view of the rays' words ([`RAYS`]), a null one's too.
fn words_read() -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R32_UINT,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, ..Default::default() } },
    }
}

/// The hold ([`HOLD`]) over `target`, an image or volume of float light the
/// title's pass just wrote as unordered access: its light kept under
/// `factor` times the surfaces' mean light in view.
/// With `spare_exits` (the reflections), not where the pixel's mirror ray leaves the room this frame; nor `water` outdoors.
/// With `rays` (the rays' words, [`rays_of`]) a texel without a ray is made black.
fn hold_pass(list: &HostList, state: &mut crate::draw::State, target: &std::sync::Arc<HostTexture>, factor: f32, spare_exits: bool, water: &Water, rays: Option<&std::sync::Arc<HostTexture>>) {
    let Some(host) = crate::host::host() else { return };
    let Some(pass) = pass(&host.device) else { return };
    // SAFETY: a live resource.
    let d = unsafe { target.texture.GetDesc() };
    let volume = d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D;
    if !volume && (d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || d.DepthOrArraySize != 1) {
        return;
    }
    let (width, height, depth) = (d.Width as u32, d.Height, if volume { u32::from(d.DepthOrArraySize) } else { 1 });
    let exits = (spare_exits && !volume).then(crate::screenprobes::exits).flatten();
    let flags = u32::from(finite_only()) | if local_on() { 2 } else { 0 } | (u32::from(exits.is_some()) << 2) | (u32::from(rays.is_some()) << 3);
    // Of the volume: where its light is that of rooms' probes our rays filled (`crate::screenprobes::smoke`), in the exits' place.
    let rooms = if volume { crate::screenprobes::smoke::marks(width * height * depth) } else { None };
    let flags = flags | if rooms.is_some() { 16 } else { 0 };
    let first = exits.as_ref().map_or(if rooms.is_some() { crate::frame::current() as u32 } else { 0 }, |(_, across, down)| across | down << 16);
    let mut constants = [factor.to_bits(), width, height, depth, flags, first, 0];
    let slot = next_slot();
    let cpu = |at: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + ((slot + at) * pass.step) as usize };
    let write = if volume {
        D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: d.Format,
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE3D,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Texture3D: D3D12_TEX3D_UAV { MipSlice: 0, FirstWSlice: 0, WSize: depth },
            },
        }
    } else {
        D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: d.Format,
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 } },
        }
    };
    let into = our_barrier(D3D12_BARRIER_SYNC_ALL_SHADING, D3D12_BARRIER_SYNC_COMPUTE_SHADING);
    let out = our_barrier(D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_BARRIER_SYNC_ALL_SHADING);
    let Ok(list7) = list.list().cast::<ID3D12GraphicsCommandList7>() else { return };
    crate::cardzones::own(list, if volume { "layer: particles' light held" } else { "layer: reflections held" });
    let l = &list.list();
    // SAFETY: an open list; slots of our heap; a live texture the list keeps
    // and our level buffer; our heap, root signature and pipelines, live for
    // the process.
    unsafe {
        let buffer = exits.as_ref().map(|e| &e.0).or(rooms);
        host.device.CreateShaderResourceView(buffer, Some(&exits_read(buffer)), cpu(0));
        *constants.last_mut().unwrap() = water_view(&host.device, list, water, cpu(1));
        host.device.CreateUnorderedAccessView(&target.texture, None::<&ID3D12Resource>, Some(&write), cpu(2));
        host.device.CreateShaderResourceView(rays.map(|r| &r.texture), Some(&words_read()), cpu(3));
        if let Some(rays) = rays {
            crate::list::reads_kept(list, rays);
            list.keep(&rays.texture);
        }
        list7.Barrier(&[barrier_group(&into)]);
        l.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        l.SetComputeRootSignature(&pass.root);
        l.SetPipelineState(if volume { &pass.hold_volume } else { &pass.hold_image });
        l.SetComputeRoot32BitConstants(0, constants.len() as u32, constants.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu + u64::from(slot * pass.step) });
        l.SetComputeRootUnorderedAccessView(2, pass.level.GetGPUVirtualAddress());
        l.Dispatch(width.div_ceil(BLOCK), height.div_ceil(BLOCK), depth);
        list7.Barrier(&[barrier_group(&out)]);
    }
    list.keep(&target.texture);
    list.keep(&pass.level);
    if let Some((exits, _, _)) = &exits {
        list.keep(exits);
    }
    if let Some(rooms) = rooms {
        list.keep(rooms);
    }
    state.after_foreign(list);
}

/// The light grid's size in cells: about 20 texels a cell at 1280 x 720.
const CELLS_WIDE: u32 = 64;
const CELLS_HIGH: u32 = 36;
/// The level buffer: the mean (byte 8), then the cells, then the cells spread
/// ([`CELLS`], [`SPREAD`]), a float4 each.
const CELLS_AT: u32 = 256;
const CELL_BYTES: u32 = 16;
const SPREAD_AT: u32 = CELLS_AT + CELLS_WIDE * CELLS_HIGH * CELL_BYTES;
const LEVEL_BYTES: u64 = (SPREAD_AT + CELLS_WIDE * CELLS_HIGH * CELL_BYTES) as u64;

/// The light grid's places in the level buffer. Put in front of every shader
/// that reads or writes the grid.
const GRID: &str = r"
#define CELLS_WIDE 64
#define CELLS_HIGH 36
#define CELLS_AT 256
#define CELL_BYTES 16
#define SPREAD_AT (256 + 64 * 36 * 16)
";

/// The light around a place (`uv`, 0 to 1 over the screen), from the spread
/// cells ([`SPREAD`]) between the four nearest. Put in front of the shaders
/// that read it, behind [`GRID`]; they bind the level buffer as `level`.
const LOCAL: &str = r"
RWByteAddressBuffer level : register(u1); // reach: 256 + 64 * 36 * 32
uint spread_at(int2 c)
{
    c = clamp(c, int2(0, 0), int2(CELLS_WIDE - 1, CELLS_HIGH - 1));
    return SPREAD_AT + uint(c.y * CELLS_WIDE + c.x) * CELL_BYTES;
}
float3 spread_cell(int2 c) { return asfloat(level.Load3(spread_at(c))); }
float3 light_around(float2 uv)
{
    float2 p = uv * float2(CELLS_WIDE, CELLS_HIGH) - 0.5;
    int2 c = int2(floor(p));
    float2 f = p - float2(c);
    float3 top = lerp(spread_cell(c), spread_cell(c + int2(1, 0)), f.x);
    float3 bottom = lerp(spread_cell(c + int2(0, 1)), spread_cell(c + int2(1, 1)), f.x);
    return lerp(top, bottom, f.y);
}
";

/// The light of the surfaces in each cell of the screen, taken each frame
/// (the whole screen's mean is eased, [`AVERAGE`]): 16 texels of the
/// scene's colour a cell, those whose G-buffer colour is black left out (the
/// sky, a window's view), as is anything not finite. Each its mean colour, and
/// the share of the cell's texels it stands for as its weight.
const CELLS: &str = r"
RWTexture2D<float4> scene : register(u0);
Texture2D<float4> albedo : register(t0);
RWByteAddressBuffer level : register(u1); // reach: 256 + 64 * 36 * 32
cbuffer C : register(b0) { float most_times; uint width; uint height; };
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= CELLS_WIDE || id.y >= CELLS_HIGH) return;
    float2 size = float2(width, height) / float2(CELLS_WIDE, CELLS_HIGH);
    // No texel counts for more than this many times the whole screen's eased light: a lamp's
    // bulb or a neon sign is a light, not a lit surface, and one texel on it made its cell
    // the brightest place around (the sign's colour in blocks on its wall, a lamp's post
    // flashing in the frames a texel fell on the bulb).
    float most = most_times * asfloat(level.Load(8));
    if (!(most > 0.0 && most < 65504.0)) most = 65504.0;
    float4 sum = 0.0;
#if defined(MEANS)
    // The mean comes from these cells, behind them ([`MEAN`]): the limit is by that of the frame before, which
    // the spread reads at byte 12 while the new one is written.
    if (all(id.xy == 0)) level.Store(12, level.Load(8));
    float whole = 0.0;
#endif
    for (uint k = 0; k < 16; k++) {
        uint2 at = uint2((float2(id.xy) + (float2(k & 3, k >> 2) + 0.5) / 4.0) * size);
        at = min(at, uint2(width - 1, height - 1));
        float3 a = albedo[at].rgb;
        if (max(a.r, max(a.g, a.b)) < 0.02) continue;
        float3 c = scene[at].rgb;
        float l = dot(c, float3(0.2126, 0.7152, 0.0722));
        if (!(l >= 0.0 && l < 65504.0)) continue;
        // (and the further past it, the less of its colour: a red and a blue tube under a
        // cell's texels in turn tinted the wall red and blue in turn)
        sum += float4(l > most ? lerp(c * (most / l), most.xxx, 1.0 - most / l) : c, 1.0);
#if defined(MEANS)
        whole += l;
#endif
    }
#if defined(MEANS)
    // The cell's light with no limit, in the word its spread light leaves.
    level.Store(SPREAD_AT + (id.y * CELLS_WIDE + id.x) * CELL_BYTES + 12, asuint(whole));
#endif
    level.Store4(CELLS_AT + (id.y * CELLS_WIDE + id.x) * CELL_BYTES, asuint(sum.a > 0.0 ? float4(sum.rgb / sum.a, sum.a / 16.0) : 0.0));
}
";

/// Each cell's light around it: the cells within three of it, by a bell of
/// their distance and their weight ([`CELLS`]); where none has any weight (all
/// sky), the whole screen's mean.
const SPREAD: &str = r"
RWByteAddressBuffer level : register(u1); // reach: 256 + 64 * 36 * 32
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= CELLS_WIDE || id.y >= CELLS_HIGH) return;
    float3 sum = 0.0;
    float weight = 0.0;
    for (int y = -3; y <= 3; y++) {
        for (int x = -3; x <= 3; x++) {
            int2 c = int2(id.xy) + int2(x, y);
            if (any(c < 0) || c.x >= CELLS_WIDE || c.y >= CELLS_HIGH) continue;
            float4 cell = asfloat(level.Load4(CELLS_AT + uint(c.y * CELLS_WIDE + c.x) * CELL_BYTES));
            if (!(cell.a > 0.0 && all(cell.rgb >= 0.0) && all(cell.rgb < 65504.0))) continue;
            float w = exp(-0.22 * float(x * x + y * y)) * cell.a;
            sum += cell.rgb * w;
            weight += w;
        }
    }
#if defined(MEANS)
    float mean = asfloat(level.Load(12));
#else
    float mean = asfloat(level.Load(8));
#endif
    if (!(mean >= 0.0 && mean < 65504.0)) mean = 0.0;
    float3 around = weight > 0.001 ? sum / weight : mean.xxx;
    level.Store3(SPREAD_AT + (id.y * CELLS_WIDE + id.x) * CELL_BYTES, asuint(around));
}
";

/// The mean light of the surfaces in view: one group, its threads on a grid
/// of the scene's colour every 8 texels, the texels whose G-buffer colour is
/// black left out (the sky, the window's view, what the G-buffer does not
/// hold), and any not finite. Eased over some frames and kept as a float at
/// byte 8 of `u1`.
const AVERAGE: &str = r"
// The share of a new level taken each frame: about half a second to follow a
// change at 30 frames a second.
#define ADAPT 0.06
RWTexture2D<float4> scene : register(u0);
Texture2D<float4> albedo : register(t0);
RWByteAddressBuffer level : register(u1); // reach: 256 + 64 * 36 * 32
cbuffer C : register(b0) { float most_times; uint width; uint height; };
// The light, and the texels counted.
groupshared float2 sums[256];
[numthreads(16, 16, 1)]
void main(uint3 t : SV_GroupThreadID)
{
    uint i = t.y * 16 + t.x;
    float2 s = 0.0;
    for (uint y = t.y * 8 + 4; y < height; y += 128) {
        for (uint x = t.x * 8 + 4; x < width; x += 128) {
            float3 a = albedo[uint2(x, y)].rgb;
            if (max(a.r, max(a.g, a.b)) < 0.02) continue;
            float lit = dot(scene[uint2(x, y)].rgb, float3(0.2126, 0.7152, 0.0722));
            // Not finite, or a texel the title wrote no light into: out.
            if (!(lit >= 0.0 && lit < 65504.0)) continue;
            s += float2(lit, 1.0);
        }
    }
    sums[i] = s;
    GroupMemoryBarrierWithGroupSync();
    for (uint k = 128; k > 0; k >>= 1) {
        if (i < k) sums[i] += sums[i + k];
        GroupMemoryBarrierWithGroupSync();
    }
    if (i == 0) {
        float now = sums[0].y > 0.0 ? sums[0].x / sums[0].y : 0.0;
        // Eased over some frames, as an eye adapts: taken fresh each frame, a
        // lamp or a sunlit window turning into view lifted every level at once
        // and dropped it as it left.
        float was = asfloat(level.Load(8));
        level.Store(8, asuint(was > 0.0 && was < 65504.0 ? lerp(was, now, ADAPT) : now));
    }
}
";

/// The same mean from the texels the cells read anyway (16 a cell, 36,864 in all), in place of [`AVERAGE`]
/// (`LARP_LIGHT_MEANS`): their light with no limit and how many counted, summed up. It runs beside [`SPREAD`], as neither
/// touches a word the other writes. [`AVERAGE`] is one group whose threads look at 127 texels one after the other, alone
/// between two waits.
const MEAN: &str = r"
#define ADAPT 0.06
RWByteAddressBuffer level : register(u1); // reach: 256 + 64 * 36 * 32
groupshared float2 sums[256];
[numthreads(256, 1, 1)]
void main(uint i : SV_GroupIndex)
{
    float2 s = 0.0;
    [unroll] for (uint k = 0; k < CELLS_WIDE * CELLS_HIGH / 256; k++) {
        uint c = (i + k * 256) * CELL_BYTES;
        s += float2(asfloat(level.Load(SPREAD_AT + c + 12)), 16.0 * asfloat(level.Load(CELLS_AT + c + 12)));
    }
    sums[i] = s;
    GroupMemoryBarrierWithGroupSync();
    for (uint b = 128; b > 0; b >>= 1) {
        if (i < b) sums[i] += sums[i + b];
        GroupMemoryBarrierWithGroupSync();
    }
    if (i == 0) {
        float now = sums[0].y > 0.0 ? sums[0].x / sums[0].y : 0.0;
        float was = asfloat(level.Load(12));
        level.Store(8, asuint(was > 0.0 && was < 65504.0 ? lerp(was, now, ADAPT) : now));
    }
}
";

/// Whether the water at `uv` is outdoors, by the stencil of what lies under it (`water` as [`water_view`] says it). The mark of a room
/// is not on people and things that move: there the ground about them says it. Put in front of the shaders that ask.
const OUTDOORS: &str = r"
Texture2D<uint2> rooms : register(t1);
bool water_outdoors(uint water, float2 uv)
{
    if (water != 2) return water != 0;
    uint w, h;
    rooms.GetDimensions(w, h);
    int2 most = int2(w, h) - 1, at = min(int2(uv * float2(w, h)), most);
    uint g = rooms[at].g;
    if ((g & 8) != 0) return false;
    if (!((g & 3) == 1 || (g & 7) == 2 || (g & 0x43) == 0x41)) return true;
    int step = max(int(h) / 24, 1);
    [unroll] for (int i = 1; i <= 3; i++) {
        int s = step * i;
        if (((rooms[clamp(at + int2(s, 0), 0, most)].g | rooms[clamp(at - int2(s, 0), 0, most)].g
            | rooms[clamp(at + int2(0, s), 0, most)].g | rooms[clamp(at - int2(0, s), 0, most)].g) & 8) != 0) return false;
    }
    return true;
}
";

/// Scales every texel of `u0` (the reflections' colour, [`scale_reflections`];
/// 0 clears it without reading it). With `finite` (flag 1) a texel whose colour
/// holds an infinity or a NaN is written as zero ([`finite_only`]); the test is
/// on the bits, every exponent bit set, as the compiler may take `isnan` and
/// `isfinite` for false.
const CLEAR: &str = r"
RWTexture2D<float4> target : register(u0);
ByteAddressBuffer exits : register(t0); // reach: by its view
cbuffer C : register(b0) { float scale; uint width; uint height; uint flags; uint exits_size; uint water; };
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= width || id.y >= height) return;
    if (scale <= 0.0) {
        target[id.xy] = float4(0.0, 0.0, 0.0, 0.0);
        return;
    }
    // The scale first: where it comes to 1 (the mirror ray leaves the room)
    // the texel is not read, or with the finite test read and written only
    // where it is not finite.
    float k = scale;
    if ((flags & 2u) != 0) {
        // Whole where the pixel's mirror ray leaves the room (a word a cell, rows of the low half of exits_size).
        uint2 cells = uint2(exits_size & 0xffffu, exits_size >> 16);
        uint2 e = min(uint2((float2(id.xy) + 0.5) * float2(cells) / float2(width, height)), cells - 1);
        if (exits.Load((e.y * cells.x + e.x) * 4) != 0) k = 1.0;
    }
    if (water_outdoors(water, (float2(id.xy) + 0.5) / float2(width, height))) k = 1.0;
    if (k == 1.0 && (flags & 1u) == 0) return;
    float4 c = target[id.xy];
    bool zeroed = (flags & 1u) != 0 && any((asuint(c.rgb) & 0x7f800000u) == 0x7f800000u);
    if (zeroed)
        c = float4(0.0, 0.0, 0.0, 0.0);
    if (k == 1.0 && !zeroed) return;
    target[id.xy] = c * k;
}
";

/// Holds every texel of `u0` (an image, or with `VOLUME` a volume) under
/// `factor` times the light around it (or with none the surfaces' mean light in
/// view, eased, [`AVERAGE`]), its colour kept: a texel brighter than that is
/// scaled down to it. An image's texel no ray was sent for ([`NO_RAY`]) is written as zero first of all (flag 8). Before any level is known it is left as it is; with
/// `finite` (flag 1) a texel that is not a number is written as zero
/// ([`finite_only`]). Alpha is never touched.
const HOLD: &str = r"
cbuffer C : register(b0) {
    float factor; uint width; uint height; uint depth;
    uint flags; uint exits_size; uint water;
};
ByteAddressBuffer exits : register(t0); // reach: by its view
#if defined(VOLUME)
RWTexture3D<float4> target : register(u0);
#define AT(id) id
// For how many frames (32 at most) this place's light has come from rooms' probes our rays filled (flag 16, `world_smoke`, whose words
// these are; `exits_size` the frame), and that of each place beside it with a room's, which the title's filter has mixed in.
uint filled(int3 id)
{
    uint least = 32;
    for (int k = 0; k < 7; k++) {
        int3 off = int3(k == 1 ? 1 : k == 2 ? -1 : 0, k == 3 ? 1 : k == 4 ? -1 : 0, k == 5 ? 1 : k == 6 ? -1 : 0);
        int3 at = clamp(id + off, int3(0, 0, 0), int3(width, height, depth) - 1);
        uint w = exits.Load((at.x + width * (at.y + height * at.z)) * 4);
        if (((exits_size - (w >> 8)) & 0xffffffu) > 2) w = 0;
        if (k == 0 || (w & 64u) != 0) least = min(least, w & 63u);
    }
    return least;
}
#else
RWTexture2D<float4> target : register(u0);
Texture2D<uint> rays : register(t2);
#define AT(id) id.xy
#endif
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= width || id.y >= height || id.z >= depth) return;
#if !defined(VOLUME)
    [branch] if ((flags & 8u) != 0) {
        if ((rays[id.xy] & 0x20000000u) != 0) {
            target[id.xy] = float4(0.0, 0.0, 0.0, 0.0);
            return;
        }
    }
#endif
    if ((flags & 4u) != 0) {
        // Not held where the pixel's mirror ray leaves the room (as the scaling pass reads it).
        uint2 cells = uint2(exits_size & 0xffffu, exits_size >> 16);
        uint2 e = min(uint2((float2(id.xy) + 0.5) * float2(cells) / float2(width, height)), cells - 1);
        if (exits.Load((e.y * cells.x + e.x) * 4) != 0) return;
    }
    if (water_outdoors(water, (float2(id.xy) + 0.5) / float2(width, height))) return;
    float mean = asfloat(level.Load(8));
    if (!(mean > 0.0 && mean < 65504.0)) return;
    if ((flags & 2u) != 0) {
        float2 uv = (float2(id.xy) + 0.5) / float2(width, height);
        float near = dot(light_around(uv), float3(0.2126, 0.7152, 0.0722));
        // (no cells yet: the whole screen's mean)
        if (near > 0.0 && near < 65504.0) mean = near;
    }
    float4 c = target[AT(id)];
    float lit = dot(c.rgb, float3(0.2126, 0.7152, 0.0722));
    if (!(lit >= 0.0 && lit < 65504.0)) {
        if ((flags & 1u) != 0) target[AT(id)] = float4(0.0, 0.0, 0.0, c.a);
        return;
    }
    float most = factor * mean;
#if defined(VOLUME)
    [branch] if ((flags & 16u) != 0) {
        uint n = filled(int3(id));
        if (n >= 32) return;
        most *= exp2(n * (5.0 / 32));
    }
#endif
    if (lit > most) target[AT(id)] = float4(c.rgb * (most / lit), c.a);
}
";

/// What the passes record with: the heap of their views, the root signature
/// and the pipelines.
struct Pass {
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    root: ID3D12RootSignature,
    /// The mean is taken from the grid's cells ([`MEAN`], in `average`'s place).
    by_cells: bool,
    /// The surfaces' mean light and the light grid ([`AVERAGE`], [`CELLS`], [`SPREAD`]).
    level: ID3D12Resource,
    average: ID3D12PipelineState,
    cells: ID3D12PipelineState,
    spread: ID3D12PipelineState,
    clear: ID3D12PipelineState,
    hold_image: ID3D12PipelineState,
    hold_volume: ID3D12PipelineState,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

/// Makes the passes where this run holds light (`crate::ours::warm`); whether it did.
pub(crate) fn warm(device: &ID3D12Device) -> bool {
    on() && pass(device).is_some()
}

/// The root constants a pass may set.
const CONSTANTS: u32 = 8;

/// What holds where `LARP_LIGHT_MEANS` is not set.
const MEANS_DEFAULT: bool = true;

/// Whether the surfaces' mean light is taken from the light grid's cells ([`MEAN`]): `LARP_LIGHT_MEANS` (on; `0`: a pass of
/// its own), where that grid is made.
pub(crate) fn mean_by_cells() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let asked = larp_core::switch::on_or("LARP_LIGHT_MEANS", MEANS_DEFAULT);
        let on = asked && local_on();
        if on {
            tracing::info!("light holds: the surfaces' mean light is taken from the light grid's cells, not in a pass of its own (LARP_LIGHT_MEANS=1)");
        } else if asked && larp_core::switch::is_set("LARP_LIGHT_MEANS") {
            tracing::warn!("light holds: LARP_LIGHT_MEANS=1 has no effect with LARP_AMBIENT_LOCAL=0");
        }
        on
    })
}

/// The programs' texts, in the order [`Pass::new`] takes them; `by_cells`: with the mean from the cells ([`MEAN`]).
pub(crate) fn texts(by_cells: bool) -> [String; 6] {
    let means = if by_cells { "#define MEANS 1\n" } else { "" };
    [
        if by_cells { format!("{GRID}{MEAN}") } else { AVERAGE.to_owned() },
        format!("{means}{GRID}{CELLS}"),
        format!("{means}{GRID}{SPREAD}"),
        format!("{OUTDOORS}{CLEAR}"),
        format!("{GRID}{LOCAL}{OUTDOORS}{HOLD}"),
        format!("#define VOLUME 1\n{GRID}{LOCAL}{OUTDOORS}{HOLD}"),
    ]
}

/// The light around each place of the screen ([`LOCAL`]'s `level`), for a pass elsewhere that holds light under it.
pub(crate) fn level(device: &ID3D12Device) -> Option<&'static ID3D12Resource> {
    on().then(|| pass(device)).flatten().map(|p| &p.level)
}

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| Pass::new(device).map_err(|e| give_up(format!("its heap, root signature or pipeline ({e})"))).ok())
        .as_ref()
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        Pass::made(device, mean_by_cells())
    }
    fn made(device: &ID3D12Device, by_cells: bool) -> windows::core::Result<Pass> {
        use windows::core::s;
        if !usable(device) {
            return Err(windows::core::Error::new(
                windows::Win32::Foundation::E_NOTIMPL,
                "16-bit float RGBA cannot be loaded and stored through a typed unordered access view on this host",
            ));
        }
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let range = |kind, count, register, at| D3D12_DESCRIPTOR_RANGE {
            RangeType: kind,
            NumDescriptors: count,
            BaseShaderRegister: register,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: at,
        };
        let ranges = [
            range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 2, 0, 0),
            range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 1, 0, 2),
            range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 1, 2, 3),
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
            // u1: the surfaces' mean light ([`AVERAGE`]), a buffer of ours.
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_UAV,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: 1, RegisterSpace: 0 },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            },
        ];
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            NumStaticSamplers: 0,
            pStaticSamplers: std::ptr::null(),
            Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
        };
        let texts = texts(by_cells);
        let jobs: Vec<_> = texts.iter().map(|t| (t.as_str(), s!("main"))).collect();
        let codes = crate::ours::many(&jobs, s!("cs_5_1"))?;
        // SAFETY: the descriptions point at live parameters, ranges and code;
        // the blob's bytes are used before it is dropped; plain creations
        // and queries.
        unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
            let root_bytes = bytes.to_vec();
            let made = |code: &[u8]| crate::pipeline::ours_compute(device, &root, &root_bytes, code);
            let [average, cells, spread, clear, hold_image, hold_volume] = [
                made(&codes[0])?,
                made(&codes[1])?,
                made(&codes[2])?,
                made(&codes[3])?,
                made(&codes[4])?,
                made(&codes[5])?,
            ];
            // The means' buffer, written and read on the card alone.
            let mut level: Option<ID3D12Resource> = None;
            device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: LEVEL_BYTES,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut level,
            )?;
            let level = level.ok_or_else(windows::core::Error::empty)?;
            crate::bufferbook::made(&level, || "ambient fill: the means".to_owned());
            let views: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: VIEWS,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            Ok(Pass {
                cpu: views.GetCPUDescriptorHandleForHeapStart().ptr,
                gpu: views.GetGPUDescriptorHandleForHeapStart().ptr,
                step: device.GetDescriptorHandleIncrementSize(kind),
                views,
                root,
                by_cells,
                level,
                average,
                cells,
                spread,
                clear,
                hold_image,
                hold_volume,
            })
        }
    }
}

/// The level buffer's bytes for the tests' [`hold_recorded`]: the light around each of the grid's columns, their first as the mean.
#[cfg(test)]
pub(crate) fn level_of(around: impl Fn(u32) -> f32) -> Vec<u8> {
    let mut words = vec![0f32; LEVEL_BYTES as usize / 4];
    words[2] = around(0);
    assert_eq!((CELLS_WIDE, CELLS_HIGH, SPREAD_AT), (64, 36, 256 + 64 * 36 * 16), "as `mirror_cell` of `swrt_world.hlsli` has them");
    for cell in 0..CELLS_WIDE * CELLS_HIGH {
        let at = ((SPREAD_AT + cell * CELL_BYTES) / 4) as usize;
        words[at..at + 3].fill(around(cell % CELLS_WIDE));
    }
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// The reflections' hold over `target` (unordered access) as the game's frame has it, with the light around from `level`
/// ([`level_of`]), for tests of what is recorded before it. What it returns must live until the list has run.
///
/// # Safety
/// An open list of `device`; `target` and `level` live until it has run.
#[cfg(test)]
pub(crate) unsafe fn hold_recorded(device: &ID3D12Device, l: &ID3D12GraphicsCommandList, target: &ID3D12Resource, size: [u32; 2], level: &ID3D12Resource) -> Box<dyn std::any::Any> {
    let pass = Pass::new(device).expect("the passes");
    // SAFETY: the caller's.
    unsafe {
        let cpu = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + (k * pass.step) as usize };
        device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&exits_read(None)), cpu(0));
        device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&exits_read(None)), cpu(1));
        device.CreateUnorderedAccessView(target, None::<&ID3D12Resource>, None, cpu(2));
        device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&words_read()), cpu(3));
        l.CopyBufferRegion(&pass.level, 0, level, 0, LEVEL_BYTES);
        l.ResourceBarrier(&[crate::host::transition(&pass.level, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
        l.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        l.SetComputeRootSignature(&pass.root);
        l.SetPipelineState(&pass.hold_image);
        let constants = [DEFAULT_HOLDS[1].to_bits(), size[0], size[1], 1, 1 | 2, 0, 0];
        l.SetComputeRoot32BitConstants(0, constants.len() as u32, constants.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu });
        l.SetComputeRootUnorderedAccessView(2, pass.level.GetGPUVirtualAddress());
        l.Dispatch(size[0].div_ceil(BLOCK), size[1].div_ceil(BLOCK), 1);
    }
    Box::new(pass)
}

/// The scale of the reflections' misses over `target`, as [`hold_recorded`].
///
/// # Safety
/// As [`hold_recorded`].
#[cfg(test)]
pub(crate) unsafe fn scale_recorded(device: &ID3D12Device, l: &ID3D12GraphicsCommandList, target: &ID3D12Resource, size: [u32; 2]) -> Box<dyn std::any::Any> {
    let pass = Pass::new(device).expect("the passes");
    // SAFETY: the caller's.
    unsafe {
        let cpu = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + (k * pass.step) as usize };
        for k in 0..2 {
            device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&exits_read(None)), cpu(k));
        }
        device.CreateUnorderedAccessView(target, None::<&ID3D12Resource>, None, cpu(2));
        device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&words_read()), cpu(3));
        l.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        l.SetComputeRootSignature(&pass.root);
        l.SetPipelineState(&pass.clear);
        let constants = [DEFAULT_MISS_SCALE.to_bits(), size[0], size[1], 1, 0, 0];
        l.SetComputeRoot32BitConstants(0, constants.len() as u32, constants.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu });
        l.Dispatch(size[0].div_ceil(BLOCK), size[1].div_ceil(BLOCK), 1);
    }
    Box::new(pass)
}

/// The volume's hold as the game's frame has it, over the light in `up` (four floats a place, each row `row` bytes on), and what it leaves
/// into `back`, with the light around from `level`; `rooms`: the marks of `crate::screenprobes::smoke` and the frame. What it returns
/// must live until the list has run.
///
/// # Safety
/// An open list of `device`; the buffers live until it has run.
#[cfg(test)]
pub(crate) unsafe fn volume_held(device: &ID3D12Device, l: &ID3D12GraphicsCommandList, [up, back, level]: [&ID3D12Resource; 3], ([w, h, depth], row): ([u32; 3], u32), rooms: Option<(&ID3D12Resource, u32)>) -> Box<dyn std::any::Any> {
    let pass = Pass::new(device).expect("the passes");
    let mut target: Option<ID3D12Resource> = None;
    // SAFETY: plain creations; the rest the caller's.
    unsafe {
        device
            .CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE3D,
                    Width: u64::from(w),
                    Height: h,
                    DepthOrArraySize: depth as u16,
                    MipLevels: 1,
                    Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut target,
            )
            .expect("a volume");
        let target = target.expect("a volume");
        let texture = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&target),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        let footprint = D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R32G32B32A32_FLOAT, Width: w, Height: h, Depth: depth, RowPitch: row };
        let rows = |b: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(b),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT { Offset: 0, Footprint: footprint } },
        };
        l.CopyTextureRegion(&texture, 0, 0, 0, &rows(up), None);
        l.ResourceBarrier(&[crate::host::transition(&target, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
        let cpu = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + (k * pass.step) as usize };
        let marks = rooms.map(|r| r.0);
        device.CreateShaderResourceView(marks, Some(&exits_read(marks)), cpu(0));
        device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&exits_read(None)), cpu(1));
        device.CreateUnorderedAccessView(&target, None::<&ID3D12Resource>, None, cpu(2));
        device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&words_read()), cpu(3));
        l.CopyBufferRegion(&pass.level, 0, level, 0, LEVEL_BYTES);
        l.ResourceBarrier(&[crate::host::transition(&pass.level, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
        l.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        l.SetComputeRootSignature(&pass.root);
        l.SetPipelineState(&pass.hold_volume);
        let constants = [DEFAULT_HOLDS[0].to_bits(), w, h, depth, 1 | 2 | if rooms.is_some() { 16 } else { 0 }, rooms.map_or(0, |r| r.1), 0];
        l.SetComputeRoot32BitConstants(0, constants.len() as u32, constants.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu });
        l.SetComputeRootUnorderedAccessView(2, pass.level.GetGPUVirtualAddress());
        l.Dispatch(w.div_ceil(BLOCK), h.div_ceil(BLOCK), depth);
        l.ResourceBarrier(&[crate::host::transition(&target, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        l.CopyTextureRegion(&rows(back), 0, 0, 0, &texture, None);
        Box::new((pass, target))
    }
}

/// Whether shaders on the host can load and store 16-bit float RGBA through
/// a typed unordered access view.
fn usable(device: &ID3D12Device) -> bool {
    let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT { Format: DXGI_FORMAT_R16G16B16A16_FLOAT, ..Default::default() };
    // SAFETY: a plain query into a struct of its size.
    let asked = unsafe {
        device.CheckFeatureSupport(D3D12_FEATURE_FORMAT_SUPPORT, (&raw mut support).cast(), size_of_val(&support) as u32)
    };
    asked.is_ok()
        && support.Support1.0 & D3D12_FORMAT_SUPPORT1_TYPED_UNORDERED_ACCESS_VIEW.0 != 0
        && support.Support2.0 & D3D12_FORMAT_SUPPORT2_UAV_TYPED_LOAD.0 != 0
        && support.Support2.0 & D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE.0 != 0
}

#[cfg(test)]
mod tests {
    use windows::core::s;

    /// Each of the title's programs that write the lit scene is known, not the default one alone.
    #[test]
    fn the_twins_of_the_programs_are_known() {
        assert!(["577248728544d74b", "e9f044cc2135ac16"].into_iter().all(super::combines));
        assert!(!super::combines(super::GATHER));
    }

    /// The light holds write what the dispatch wrote and nothing it reads: the title's other volume of the pair is
    /// history then, in another layout and read by the compute queue.
    #[test]
    fn a_hold_takes_only_what_its_dispatch_writes() {
        use super::*;
        let kept: Vec<_> = (0..3).map(std::sync::Arc::new).collect();
        let copy = |v: &View| match v {
            View::Unordered(r, ..) | View::Shader(r, _) => kept.get(*r).cloned(),
            _ => None,
        };
        let views = [
            ("compute", 1, 3, View::Shader(0, None)),
            ("compute", 1, 24, View::Unordered(1, 0, None)),
            ("compute", 1, 25, View::Unordered(1, 0, None)),
            ("compute", 1, 26, View::Unordered(9, 0, None)),
        ];
        assert_eq!(written(&views, copy), [kept[1].clone()]);
        assert!(written(&views[..1], copy).is_empty());

        let of = |dimension, format| D3D12_RESOURCE_DESC { Dimension: dimension, Format: format, ..Default::default() };
        let (flat, deep) = (D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_DIMENSION_TEXTURE3D);
        assert!(holds(&of(deep, DXGI_FORMAT_R11G11B10_FLOAT), true) && holds(&of(flat, DXGI_FORMAT_R11G11B10_FLOAT), false));
        assert!(!holds(&of(flat, DXGI_FORMAT_R11G11B10_FLOAT), true) && !holds(&of(deep, DXGI_FORMAT_R32_UINT), true));
        assert!(!holds(&of(flat, DXGI_FORMAT_R32_FLOAT), false));
    }

    /// The filter clears the reflection it read, not another one a ray miss wrote (the water's), nor what no ray
    /// miss wrote.
    #[test]
    fn a_filter_clears_only_the_reflection_it_read() {
        use super::*;
        let t: Vec<_> = (0..4).map(std::sync::Arc::new).collect();
        let missed: Vec<_> = t[..3].iter().map(std::sync::Arc::downgrade).collect();
        let read = [t[3].clone(), t[1].clone(), t[1].clone()];
        assert_eq!(cleared_behind(&read, &missed), [t[1].clone()]);
        assert!(cleared_behind(&read[..1], &missed).is_empty());
    }

    /// The title's own word for the water's ray miss is asked, and the rooms' mark in the programs is the probes'.
    #[test]
    fn the_waters_marks_are_the_titles() {
        assert_eq!((super::WHOSE, super::WATERS), ((2, 0), 2));
        assert!(super::OUTDOORS.contains(&format!("(g & {}) != 0) return false", crate::screenprobes::INTERIOR_BITS)));
        assert!(super::SLOT_VIEWS == 4 && super::VIEWS % super::SLOT_VIEWS == 0);
        assert!(super::WATER_DEFAULT, "on, as the table of the switches says");
    }

    /// The scaling and the hold as they are recorded, on the software device: water outdoors is left whole, in a room it is as all
    /// else, also where a person stands in it (who has no mark of a room); with no marks known all water is outdoors. With the rays'
    /// words known a texel no ray was sent for is black in either, whatever it held, and all others are as without them.
    #[test]
    fn water_outdoors_keeps_its_sky() {
        use super::*;
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
        const N: u32 = 64;
        let _one = crate::softdevice::one();
        // SAFETY: plain creations on the software adapter; all lives until the fence is reached.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
            let adapter: IDXGIAdapter = factory.EnumWarpAdapter().expect("the software adapter");
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device");
            let device = device.expect("a device");
            crate::rootbounds::watch(&device);
            let pass = Pass::new(&device).expect("the passes");
            let made = |heap, desc: D3D12_RESOURCE_DESC, state| {
                let mut r: Option<ID3D12Resource> = None;
                let heap = D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() };
                device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut r).expect("made");
                r.expect("made")
            };
            let one = DXGI_SAMPLE_DESC { Count: 1, Quality: 0 };
            let bytes = |n: u64| D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER, Width: n, Height: 1, DepthOrArraySize: 1, MipLevels: 1,
                SampleDesc: one, Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ..Default::default()
            };
            let picture = |format| {
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D, Width: u64::from(N), Height: N, DepthOrArraySize: 1, MipLevels: 1,
                    Format: format, SampleDesc: one, Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, ..Default::default()
                };
                made(D3D12_HEAP_TYPE_DEFAULT, desc, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)
            };
            let (target, rooms, rays) = (picture(DXGI_FORMAT_R11G11B10_FLOAT), picture(DXGI_FORMAT_R32G32_UINT), picture(DXGI_FORMAT_R32_UINT));
            let pitch = N * 4;
            let back = made(D3D12_HEAP_TYPE_READBACK, bytes(u64::from(pitch * N)), D3D12_RESOURCE_STATE_COPY_DEST);
            let up = made(D3D12_HEAP_TYPE_UPLOAD, bytes(256), D3D12_RESOURCE_STATE_GENERIC_READ);
            let mut p = std::ptr::null_mut();
            up.Map(0, None, Some(&mut p)).expect("mapped");
            p.cast::<f32>().write(1.0);
            up.Unmap(0, None);
            // (Clears take a view in a heap no shader sees, beside the one bound.)
            let unseen: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, NumDescriptors: 3, ..Default::default() })
                .expect("a heap");
            let cpu = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + (k * pass.step) as usize };
            let gpu = |k: u32| D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu + u64::from(k * pass.step) };
            let own = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: unseen.GetCPUDescriptorHandleForHeapStart().ptr + (k * pass.step) as usize };
            device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&exits_read(None)), cpu(0));
            device.CreateShaderResourceView(&rooms, None, cpu(1));
            device.CreateShaderResourceView(&rays, Some(&words_read()), cpu(3));
            for (k, r) in [&target, &rooms, &rays].into_iter().enumerate() {
                device.CreateUnorderedAccessView(r, None::<&ID3D12Resource>, None, cpu([2, 4, 5][k]));
                device.CreateUnorderedAccessView(r, None::<&ID3D12Resource>, None, own(k as u32));
            }
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).expect("a queue");
            let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
            let l: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).expect("a list");
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
            let mut runs = 0;
            // The light at a place in the room, on a person in it, outdoors, and on a person outdoors.
            let mut run = |hold: bool, water: u32, asked: bool| -> [f32; 6] {
                let whole = |x: i32, y: i32, n: i32| windows::Win32::Foundation::RECT { left: x, top: y, right: x + n, bottom: y + n };
                l.SetDescriptorHeaps(&[Some(pass.views.clone())]);
                l.ClearUnorderedAccessViewFloat(gpu(2), own(0), &target, &[4.0; 4], &[]);
                l.ClearUnorderedAccessViewUint(gpu(4), own(1), &rooms, &[0, 0, 0, 0], &[]);
                l.ClearUnorderedAccessViewUint(gpu(4), own(1), &rooms, &[0, 8, 0, 0], &[whole(0, 0, 32), whole(0, 32, 32)]);
                l.ClearUnorderedAccessViewUint(gpu(4), own(1), &rooms, &[0, 1, 0, 0], &[whole(12, 30, 4), whole(50, 30, 4)]);
                // (No ray for a texel in the room, one outdoors: left out by the title's budget, and with nothing there.)
                l.ClearUnorderedAccessViewUint(gpu(5), own(2), &rays, &[0x9012_3456, 0, 0, 0], &[]);
                l.ClearUnorderedAccessViewUint(gpu(5), own(2), &rays, &[0xb012_3456, 0, 0, 0], &[whole(20, 50, 4)]);
                l.ClearUnorderedAccessViewUint(gpu(5), own(2), &rays, &[u32::MAX, 0, 0, 0], &[whole(56, 50, 4)]);
                l.CopyBufferRegion(&pass.level, 8, &up, 0, 4);
                let to = |r: &ID3D12Resource, a, b| crate::host::transition(r, a, b);
                l.ResourceBarrier(&[
                    to(&pass.level, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS),
                    to(&rooms, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE),
                    to(&rays, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE),
                ]);
                l.SetComputeRootSignature(&pass.root);
                l.SetComputeRootDescriptorTable(1, gpu(0));
                l.SetComputeRootUnorderedAccessView(2, pass.level.GetGPUVirtualAddress());
                let (pso, constants) = if hold {
                    (&pass.hold_image, [1.0f32.to_bits(), N, N, 1, 1 | u32::from(asked) << 3, 0, water])
                } else {
                    (&pass.clear, [0.25f32.to_bits(), N, N, 1, 0, water, 0])
                };
                l.SetPipelineState(pso);
                l.SetComputeRoot32BitConstants(0, constants.len() as u32, constants.as_ptr().cast(), 0);
                l.Dispatch(N / BLOCK, N / BLOCK, 1);
                l.ResourceBarrier(&[to(&target, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&target),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                };
                let footprint = D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R11G11B10_FLOAT, Width: N, Height: N, Depth: 1, RowPitch: pitch };
                let into = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&back),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT { Offset: 0, Footprint: footprint } },
                };
                l.CopyTextureRegion(&into, 0, 0, 0, &from, None);
                l.ResourceBarrier(&[
                    to(&target, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS),
                    to(&rooms, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS),
                    to(&rays, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS),
                    to(&pass.level, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_DEST),
                ]);
                assert!(crate::rootbounds::sees(&l));
                assert_eq!(crate::rootbounds::faults(Some(&l)), []);
                l.Close().expect("closed");
                queue.ExecuteCommandLists(&[Some(l.cast().expect("a list"))]);
                runs += 1;
                queue.Signal(&fence, runs).expect("signalled");
                while fence.GetCompletedValue() < runs {
                    device.GetDeviceRemovedReason().expect("the device stays");
                    std::thread::yield_now();
                }
                alloc.Reset().expect("reset");
                l.Reset(&alloc, None).expect("reset");
                let mut p = std::ptr::null_mut();
                back.Map(0, None, Some(&mut p)).expect("mapped");
                // (Red: eleven bits, five of them the exponent.)
                let red = |x: u32, y: u32| {
                    let v = p.cast::<u32>().add((y * N + x) as usize).read() & 0x7ff;
                    if v == 0 { 0.0 } else { (1.0 + (v & 63) as f32 / 64.0) * 2f32.powi((v >> 6) as i32 - 15) }
                };
                let out = [red(4, 10), red(13, 31), red(40, 10), red(51, 31), red(21, 51), red(57, 51)];
                back.Unmap(0, None);
                out
            };
            for hold in [false, true] {
                assert_eq!(run(hold, 0, false), [1.0; 6], "no water: all, hold {hold}");
                assert_eq!(run(hold, 1, false), [4.0; 6], "no marks known: whole, hold {hold}");
                assert_eq!(run(hold, 2, false), [1.0, 1.0, 4.0, 4.0, 1.0, 4.0], "by the marks, hold {hold}");
            }
            assert_eq!(run(true, 2, true), [1.0, 1.0, 4.0, 4.0, 0.0, 0.0], "no ray: black in the room and on open water");
            assert_eq!(run(true, 0, true), [1.0, 1.0, 1.0, 1.0, 0.0, 0.0], "no water: the same");
            every_program(&device);
        }
    }

    /// All programs, with the mean in a pass of its own and by the cells, as the game's frame records them ([`super::record_means`]), then
    /// the holds of a picture and of a volume and the scale: over pictures of several sizes, held to what they say of their buffer.
    fn every_program(device: &windows::Win32::Graphics::Direct3D12::ID3D12Device) {
        use super::*;
        let looked = || crate::rootbounds::checks().get("light_around/main").copied().unwrap_or(0);
        for by_cells in [false, true] {
            let pass = Pass::made(device, by_cells).expect("the passes");
            for (w, h) in [(1280u32, 720u32), (1129, 635), (3840, 2160), (64, 36), (17, 9)] {
                // SAFETY: plain creations on a live device; all lives until the queue is done.
                unsafe {
                    let made = |heap, desc: D3D12_RESOURCE_DESC, state| {
                        let mut r: Option<ID3D12Resource> = None;
                        device.CreateCommittedResource(&D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() }, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut r).expect("made");
                        r.expect("made")
                    };
                    let picture = |format, (w, h, d): (u32, u32, u32), dimension| {
                        let desc = D3D12_RESOURCE_DESC {
                            Dimension: dimension, Width: u64::from(w), Height: h, DepthOrArraySize: d as u16, MipLevels: 1, Format: format,
                            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, ..Default::default()
                        };
                        made(D3D12_HEAP_TYPE_DEFAULT, desc, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)
                    };
                    let flat = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
                    let (scene, albedo) = (picture(DXGI_FORMAT_R16G16B16A16_FLOAT, (w, h, 1), flat), picture(DXGI_FORMAT_R8G8B8A8_UNORM, (w, h, 1), flat));
                    let deep = (w.min(160), h.min(90), 16);
                    let volume = picture(DXGI_FORMAT_R16G16B16A16_FLOAT, deep, D3D12_RESOURCE_DIMENSION_TEXTURE3D);
                    let back = made(
                        D3D12_HEAP_TYPE_READBACK,
                        D3D12_RESOURCE_DESC { Dimension: D3D12_RESOURCE_DIMENSION_BUFFER, Width: LEVEL_BYTES, Height: 1, DepthOrArraySize: 1, MipLevels: 1, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ..Default::default() },
                        D3D12_RESOURCE_STATE_COPY_DEST,
                    );
                    let unseen: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, NumDescriptors: 1, ..Default::default() }).expect("a heap");
                    let cpu = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + (k * pass.step) as usize };
                    let gpu = |k: u32| D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu + u64::from(k * pass.step) };
                    // Three tables: the means', the volume's hold's, and that of the picture's hold and the scale.
                    for (table, first, target) in [(0, Some(&albedo), &scene), (SLOT_VIEWS, None, &volume), (2 * SLOT_VIEWS, None, &scene)] {
                        match first {
                            Some(albedo) => device.CreateShaderResourceView(albedo, None, cpu(table)),
                            None => device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&exits_read(None)), cpu(table)),
                        }
                        device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&words_read()), cpu(table + 1));
                        device.CreateUnorderedAccessView(target, None::<&ID3D12Resource>, None, cpu(table + 2));
                        device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&words_read()), cpu(table + 3));
                    }
                    device.CreateUnorderedAccessView(&albedo, None::<&ID3D12Resource>, None, cpu(3 * SLOT_VIEWS));
                    let own = unseen.GetCPUDescriptorHandleForHeapStart();
                    let (queue, alloc): (ID3D12CommandQueue, ID3D12CommandAllocator) =
                        (device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).expect("a queue"), device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator"));
                    let l: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).expect("a list");
                    let before = looked();
                    l.SetDescriptorHeaps(&[Some(pass.views.clone())]);
                    for (at, r, v) in [(2, &scene, [1.0f32; 4]), (3 * SLOT_VIEWS, &albedo, [0.5; 4]), (SLOT_VIEWS + 2, &volume, [4.0; 4])] {
                        device.CreateUnorderedAccessView(r, None::<&ID3D12Resource>, None, own);
                        l.ClearUnorderedAccessViewFloat(gpu(at), own, r, &v, &[]);
                    }
                    l.ResourceBarrier(&[crate::host::transition(&albedo, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)]);
                    l.SetComputeRootSignature(&pass.root);
                    l.SetComputeRootDescriptorTable(1, gpu(0));
                    let list7 = l.cast().expect("a list of today");
                    for _ in 0..3 {
                        record_means(&l, &list7, &pass, w, h, |_| {});
                    }
                    let hold = |k: usize, (w, h, d): (u32, u32, u32)| [DEFAULT_HOLDS[k].to_bits(), w, h, d, 1 | 2, 0, 0];
                    for (pso, table, constants, (w, h, d)) in [
                        (&pass.hold_volume, SLOT_VIEWS, hold(0, deep), deep),
                        (&pass.hold_image, 2 * SLOT_VIEWS, hold(1, (w, h, 1)), (w, h, 1)),
                        (&pass.clear, 2 * SLOT_VIEWS, [DEFAULT_MISS_SCALE.to_bits(), w, h, 1, 0, 0, 0], (w, h, 1)),
                    ] {
                        l.SetComputeRootDescriptorTable(1, gpu(table));
                        l.SetPipelineState(pso);
                        l.SetComputeRoot32BitConstants(0, constants.len() as u32, constants.as_ptr().cast(), 0);
                        l.Dispatch(w.div_ceil(BLOCK), h.div_ceil(BLOCK), d);
                    }
                    assert!(crate::rootbounds::sees(&l));
                    assert_eq!(crate::rootbounds::faults(Some(&l)), [], "{w} x {h}, by the cells: {by_cells}");
                    assert_eq!(looked() - before, 3 * 3 + 3, "each was looked at");
                    l.ResourceBarrier(&[crate::host::transition(&pass.level, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                    l.CopyBufferRegion(&back, 0, &pass.level, 0, LEVEL_BYTES);
                    l.Close().expect("closed");
                    queue.ExecuteCommandLists(&[Some(l.cast().expect("a list"))]);
                    let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
                    queue.Signal(&fence, 1).expect("signalled");
                    fence.SetEventOnCompletion(1, windows::Win32::Foundation::HANDLE::default()).expect("done");
                    device.GetDeviceRemovedReason().expect("the device stays");
                    let mut p = std::ptr::null_mut();
                    back.Map(0, None, Some(&mut p)).expect("mapped");
                    let words = std::slice::from_raw_parts(p.cast::<f32>(), LEVEL_BYTES as usize / 4);
                    // (All lit alike: so is the mean, and the light around the first and the last place.)
                    let ends = [SPREAD_AT, SPREAD_AT + (CELLS_WIDE * CELLS_HIGH - 1) * CELL_BYTES].map(|at| words[at as usize / 4]);
                    assert!([words[2], ends[0], ends[1]].iter().all(|v| (v - 1.0).abs() < 0.01), "{w} x {h}, by the cells: {by_cells}: {} {ends:?}", words[2]);
                    back.Unmap(0, None);
                }
            }
        }
    }

    /// The same where the buffer's memory ends with it: in a process of its own, as a program that goes past it ends that.
    #[test]
    #[ignore = "a process of its own, which every_program_stays_in_its_buffer starts"]
    fn every_program_over_closed_memory() {
        if std::env::var_os("LARP_ORDER_RUN").is_some() {
            crate::rootbounds::guard::begin();
            let host = crate::host::host().expect("the software device");
            every_program(&host.device);
        }
    }
    #[test]
    fn every_program_stays_in_its_buffer() {
        let _one = crate::softdevice::one();
        let mut run = std::process::Command::new(std::env::current_exe().expect("this program"));
        run.args(["every_program_over_closed_memory", "--ignored", "--nocapture"]).envs([("LARP_ORDER_RUN", "1"), ("LARP_WARP", "1")]);
        let out = run.output().expect("it runs");
        let said = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success() && said.contains("1 passed"), "{said}");
    }

    /// The rays' words are taken only as the title makes them: a word a texel, of the reflections' size. The shader's mark is ours.
    #[test]
    fn the_rays_words_fit_their_reflections() {
        use super::*;
        let of = |format, width| D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D, Width: width, Height: 360, DepthOrArraySize: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Format: format, ..Default::default()
        };
        let target = of(DXGI_FORMAT_R11G11B10_FLOAT, 640);
        assert!(words_fit(&of(DXGI_FORMAT_R32_UINT, 640), &target) && words_fit(&of(DXGI_FORMAT_R32_TYPELESS, 640), &target));
        assert!(!words_fit(&of(DXGI_FORMAT_R32_FLOAT, 640), &target) && !words_fit(&of(DXGI_FORMAT_R32_UINT, 1280), &target));
        assert!(HOLD.contains(&format!("rays[id.xy] & {NO_RAY:#x}u")));
    }

    /// The passes' programs compile for the profile they are made with (a
    /// program that does not compile gives the passes up for the run, only in
    /// a game).
    #[test]
    fn the_passes_programs_compile() {
        for (k, source) in super::texts(false).iter().chain(&super::texts(true)).enumerate() {
            match crate::host::compile(source, s!("main"), s!("cs_5_1")) {
                Ok(code) => assert!(!code.is_empty(), "{k}: empty"),
                Err(e) => panic!("{k} did not compile: {e}"),
            }
        }
    }

    /// The grid's places in the shaders are the ones the buffer is made for.
    #[test]
    fn the_grid_fits_its_buffer() {
        assert_eq!(super::SPREAD_AT, 256 + 64 * 36 * 16);
        assert!(super::GRID.contains("#define SPREAD_AT (256 + 64 * 36 * 16)"));
        assert_eq!(super::LEVEL_BYTES, u64::from(super::SPREAD_AT) + 64 * 36 * 16);
    }
}

/// The 1.0.8 betas' daylight preset (`LARP_AMBIENT_DAYLIGHT`) was made for the fill this file had
/// before the screen-probe light; with this fill it stays off, so the title's exposure is not capped
/// for a fill that no longer compensates it.
pub(crate) fn uses_default_fill() -> bool {
    false
}

/// The daylight preset's local light (none: see [`uses_default_fill`]).
pub(crate) fn daylight_weight() -> f32 {
    0.0
}
