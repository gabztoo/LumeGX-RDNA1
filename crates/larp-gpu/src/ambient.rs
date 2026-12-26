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

/// How many times the screen's eased light a texel of the light grid counts for at most
/// (`LARP_AMBIENT_CAP`; 0: no limit).
fn most_times() -> f32 {
    static TIMES: OnceLock<f32> = OnceLock::new();
    *TIMES.get_or_init(|| {
        std::env::var("LARP_AMBIENT_CAP").ok().and_then(|v| v.trim().parse::<f32>().ok()).filter(|t| t.is_finite() && *t >= 0.0).unwrap_or(4.0)
    })
}

/// 8 by 8 pixels to a group.
const BLOCK: u32 = 8;
/// Views in our heap, used as a ring: a pass takes two (t0, u0).
const VIEWS: u32 = 256;
const SLOT_VIEWS: u32 = 2;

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
        scale_reflections(list, state, target, 0.0);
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
        !larp_shader::emit::host_ray_queries()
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

/// The passes ahead of `CS_RayMiss` that say for each pixel what its reflection is to be, in a texture the miss
/// reads: those of the water ([`WATER`]) and those of all else.
const PREPASSES: [(&str, u8); 6] = [
    ("11276d0c8bbe180a", WATER), // RayPrePass_Water_SSR
    ("049459e0c78e0d50", WATER), // RayPrePass_Water
    ("7168dd781ca7efb9", OTHERS), // RayPrePass_Opaque_SSR
    ("fd8393c7f4e0e3da", OTHERS), // RayPrePass_Opaque
    ("edb8e66237fc38e6", OTHERS), // RayPrePass_Alpha_SSR
    ("d2b169b82f67ec5b", OTHERS), // RayPrePass_Alpha
];
const WATER: u8 = 1;
const OTHERS: u8 = 2;

/// The textures the [`PREPASSES`] wrote, each with whose (bits). The title keeps two or three of a kind and swaps
/// them, so after the first frames each is known, whichever thread records first.
static CLASSED: Mutex<Vec<(Weak<HostTexture>, u8)>> = Mutex::new(Vec::new());

/// Whose texture `t` is, of `classed`; 0: none of theirs.
fn whose<T>(classed: &[(Weak<T>, u8)], t: &std::sync::Arc<T>) -> u8 {
    classed.iter().find(|(w, _)| w.as_ptr() == std::sync::Arc::as_ptr(t)).map_or(0, |c| c.1)
}

/// `t` was written by a prepass of `kind`.
fn classed<T>(classed: &mut Vec<(Weak<T>, u8)>, t: &std::sync::Arc<T>, kind: u8) {
    classed.retain(|(w, _)| w.strong_count() > 0);
    match classed.iter_mut().find(|(w, _)| w.as_ptr() == std::sync::Arc::as_ptr(t)) {
        Some(c) => c.1 |= kind,
        None => classed.push((std::sync::Arc::downgrade(t), kind)),
    }
}

/// Whether the ray miss just recorded is the water's alone. Open water reflects the sky, and that is no mistake of the
/// missing rays: scaled and held under the light of the surfaces about it, it was black at dusk and dark by day.
/// `LARP_WATER_REFLECTIONS=0` treats it as the rest.
fn waters_own(state: &crate::draw::State, p: &HostPipeline) -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    if *OFF.get_or_init(|| std::env::var("LARP_WATER_REFLECTIONS").is_ok_and(|v| v.trim() == "0")) {
        return false;
    }
    let of = {
        let views = state.table_views(p, true);
        let known = CLASSED.lock().unwrap_or_else(|e| e.into_inner());
        views
            .iter()
            .filter(|(_, _, _, v)| matches!(v, View::Shader(..) | View::Placed(false, ..)))
            .filter_map(|(_, _, _, v)| crate::screenprobes::texture_of(v))
            // (The word a pixel that says whose it is; not the colours the prepasses may write too.)
            // SAFETY: a live resource.
            .filter(|(_, t)| matches!(unsafe { t.texture.GetDesc() }.Format, DXGI_FORMAT_R32_UINT | DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_R32G32_UINT | DXGI_FORMAT_R32G32_TYPELESS))
            .fold(0, |of, (_, t)| of | whose(&known, &t))
    };
    // How often it was whose, said at 1, 2, 4, 8... of each.
    static SEEN: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
    let seen = SEEN[usize::from(of & 3)].fetch_add(1, Relaxed) + 1;
    if seen.is_power_of_two() {
        let whose = ["not known", "the water's", "not the water's", "the water's and others'"][usize::from(of & 3)];
        tracing::info!(whose, seen, "light holds: whose reflections a ray miss makes (the water's alone keep the sky whole)");
    }
    of == WATER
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
    if let Some(&(_, kind)) = PREPASSES.iter().find(|(h, _)| *h == hash)
        && reflections_cleared()
    {
        let wrote = written(&state.table_views(p, true), |v| crate::screenprobes::texture_of(v).map(|(_, t)| t));
        let mut known = CLASSED.lock().unwrap_or_else(|e| e.into_inner());
        wrote.iter().for_each(|t| classed(&mut known, t, kind));
        return;
    }
    match hash {
        SPATIAL_FILTER if reflections_cleared() => clear_filtered(list, state, p),
        PARTICLE_LIGHT if on() && hold(Held::Particles) > 0.0 => {
            for v in &written_light(state, p, true) {
                hold_pass(list, state, v, hold(Held::Particles), false);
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
            let water = waters_own(state, p);
            let scale = if water { 1.0 } else { miss_scale() };
            // (The water's: only what is no number taken out.)
            if scale < 1.0 || water && finite_only() {
                scale_reflections(list, state, &target, scale);
            }
            // The reflections' fill: the misses inside take the probes' light by daylight.
            crate::screenprobes::reflections_filled(list, state, &target);
            let factor = hold(Held::Reflections);
            if factor > 0.0 && on() && !water {
                hold_pass(list, state, &target, factor, true);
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
        host.device.CreateUnorderedAccessView(&scene.texture, None::<&ID3D12Resource>, Some(&write), cpu(1));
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
        let constants = [most_times().to_bits(), width, height];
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
        !larp_shader::emit::host_ray_queries() && !std::env::var("LARP_RT_RESOLVES").is_ok_and(|v| v.trim() == "1")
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
/// an opening ([`crate::screenprobes::exits`]).
fn scale_reflections(list: &HostList, state: &mut crate::draw::State, target: &std::sync::Arc<HostTexture>, scale: f32) {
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
    let constants = [scale.to_bits(), width, height, flags, exits.as_ref().map_or(0, |(_, across, down)| across | down << 16)];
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
        host.device.CreateUnorderedAccessView(&target.texture, None::<&ID3D12Resource>, Some(&write), cpu(1));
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

/// The hold ([`HOLD`]) over `target`, an image or volume of float light the
/// title's pass just wrote as unordered access: its light kept under
/// `factor` times the surfaces' mean light in view.
/// With `spare_exits` (the reflections), not where the pixel's mirror ray leaves the room this frame.
fn hold_pass(list: &HostList, state: &mut crate::draw::State, target: &std::sync::Arc<HostTexture>, factor: f32, spare_exits: bool) {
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
    let flags = u32::from(finite_only()) | if local_on() { 2 } else { 0 } | (u32::from(exits.is_some()) << 2);
    let constants = [factor.to_bits(), width, height, depth, flags, exits.as_ref().map_or(0, |(_, across, down)| across | down << 16)];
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
        let buffer = exits.as_ref().map(|e| &e.0);
        host.device.CreateShaderResourceView(buffer, Some(&exits_read(buffer)), cpu(0));
        host.device.CreateUnorderedAccessView(&target.texture, None::<&ID3D12Resource>, Some(&write), cpu(1));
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
RWByteAddressBuffer level : register(u1);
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
RWByteAddressBuffer level : register(u1);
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
RWByteAddressBuffer level : register(u1);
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
RWByteAddressBuffer level : register(u1);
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
RWByteAddressBuffer level : register(u1);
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

/// Scales every texel of `u0` (the reflections' colour, [`scale_reflections`];
/// 0 clears it without reading it). With `finite` (flag 1) a texel whose colour
/// holds an infinity or a NaN is written as zero ([`finite_only`]); the test is
/// on the bits, every exponent bit set, as the compiler may take `isnan` and
/// `isfinite` for false.
const CLEAR: &str = r"
RWTexture2D<float4> target : register(u0);
ByteAddressBuffer exits : register(t0);
cbuffer C : register(b0) { float scale; uint width; uint height; uint flags; uint exits_size; };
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
/// scaled down to it. Before any level is known it is left as it is; with
/// `finite` (flag 1) a texel that is not a number is written as zero
/// ([`finite_only`]). Alpha is never touched.
const HOLD: &str = r"
cbuffer C : register(b0) {
    float factor; uint width; uint height; uint depth;
    uint flags; uint exits_size;
};
ByteAddressBuffer exits : register(t0);
#if defined(VOLUME)
RWTexture3D<float4> target : register(u0);
#define AT(id) id
#else
RWTexture2D<float4> target : register(u0);
#define AT(id) id.xy
#endif
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= width || id.y >= height || id.z >= depth) return;
    if ((flags & 4u) != 0) {
        // Not held where the pixel's mirror ray leaves the room (as the scaling pass reads it).
        uint2 cells = uint2(exits_size & 0xffffu, exits_size >> 16);
        uint2 e = min(uint2((float2(id.xy) + 0.5) * float2(cells) / float2(width, height)), cells - 1);
        if (exits.Load((e.y * cells.x + e.x) * 4) != 0) return;
    }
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
fn texts(by_cells: bool) -> [String; 6] {
    let means = if by_cells { "#define MEANS 1\n" } else { "" };
    [
        if by_cells { format!("{GRID}{MEAN}") } else { AVERAGE.to_owned() },
        format!("{means}{GRID}{CELLS}"),
        format!("{means}{GRID}{SPREAD}"),
        CLEAR.to_owned(),
        format!("{GRID}{LOCAL}{HOLD}"),
        format!("#define VOLUME 1\n{GRID}{LOCAL}{HOLD}"),
    ]
}

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| Pass::new(device).map_err(|e| give_up(format!("its heap, root signature or pipeline ({e})"))).ok())
        .as_ref()
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        use windows::core::s;
        if !usable(device) {
            return Err(windows::core::Error::new(
                windows::Win32::Foundation::E_NOTIMPL,
                "16-bit float RGBA cannot be loaded and stored through a typed unordered access view on this host",
            ));
        }
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let range = |kind, at| D3D12_DESCRIPTOR_RANGE {
            RangeType: kind,
            NumDescriptors: 1,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: at,
        };
        let ranges = [range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 0), range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 1)];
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
        let by_cells = mean_by_cells();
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

    /// Only what the water's passes alone wrote is the water's, however the textures are swapped.
    #[test]
    fn the_waters_reflection_is_told_from_the_rest() {
        use super::{OTHERS, WATER, classed, whose};
        use std::sync::Arc;
        let (a, b, both, other) = (Arc::new(1), Arc::new(2), Arc::new(3), Arc::new(4));
        let mut known = Vec::new();
        for _ in 0..3 {
            for (t, kind) in [(&a, WATER), (&b, OTHERS), (&both, WATER), (&both, OTHERS)] {
                classed(&mut known, t, kind);
            }
        }
        assert_eq!([&a, &b, &both, &other].map(|t| whose(&known, t)), [WATER, OTHERS, WATER | OTHERS, 0]);
        drop(a);
        classed(&mut known, &b, OTHERS);
        assert_eq!(known.len(), 2);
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
