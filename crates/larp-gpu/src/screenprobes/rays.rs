//! Our own rays in rooms (`LARP_SWRT`, `crate::swrt`, `swrt.hlsl`): between the probes' trace and their filter, the rays of
//! probes inside a room that reached nothing on screen are walked through the tree of the static geometry about the camera.
//! The trace's text marks the rays that already have an answer from an opening ([`marked`]).

use super::*;
use crate::swrtfigure::Figure;

mod ease;
pub(super) use ease::Step;

static ROOM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/swrt_room.dxil"));
/// The same with each lamp counted for what its pictures let through (`lamppics`), chosen as the programs are made: their means
/// have room in what the light keeps then, and count in the frame they were measured in alone.
static ROOM_PICTURES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/swrt_room_pictures.dxil"));
static VIEW: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/swrt_view.dxil"));
static EVEN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/swrt_even.dxil"));

// (`unused3` is 0 in the trace but where a script has our rays off for now, `crate::swrt::off`: then the trace is as without them.)
/// The trace's word for a ray's distance.
const DISTANCE: &str = "asuint(rejected ? -hit_t : hit_t)";
/// The same, a hair farther for a ray that reached nothing but left through an opening, or has half its light and more from
/// the openings: our rays leave it as it is (`swrt.hlsl`, `lost`).
const MARKED: &str = "asuint(rejected ? -hit_t : hit_t) + (unused3 == 0 && (exited || (hit_t == FAR_T && dot(opening, LUMA) > 0.5 * dot(light, LUMA))) ? 1 : 0)";
/// What a ray inside takes of a surface on screen: last frame's colour less a share of our own light in it.
const SEEN: &str = "light = scrubbed(kept_light(kept.rgb, kt, a, share) * scale);";
/// The same less all of it, where the room's light is added to that surface's below: what was left of our own light counted
/// twice (`LARP_SWRT_KEEP=hits` leaves it).
const SEEN_ONCE: &str = "light = scrubbed(kept_light(kept.rgb, kt, a, unused3 == 0 && inside && floor_on ? 1 : share) * scale);";
/// Where the trace draws a ray within its texel.
const DRAWN: &str = "texel_direction_at(float2(tid.xy) + ray_offset(p), n);";
/// The same by the turn of the room's surfaces, not by the frame, for what has turns (`ray_offset_of` in `swrt.hlsl`).
const DRAWN_BY_TURN: &str = "texel_direction_at(float2(tid.xy) + (hygiene & HY_JITTER ? frac(ray_offset(p) + (unused3 != 0 || TRACE_KIND != KIND_ROOM || (g_own & 3) == 1 || (g_own & 7) == 2 || (g_own & 0x43) == 0x41 ? 0 : float((value / max(sky.Load(LISTS_AT + 12), 1u)) & 0xfffu) - float(value & 0xfffu)) * float2(0.7548776662, 0.5698402910)) : 0.5), n);";
const DIRECTION: &str = "    float3 dir = ";
pub(super) fn marked(text: &str, keep_hits: bool) -> String {
    let own = format!("    uint g_own = has_stencil != 0 ? stencil[clamp(pixel, 0, int2(render_size()) - 1)].g : 0;\r\n{DIRECTION}{DRAWN_BY_TURN}");
    let text = text.replace(DISTANCE, MARKED).replace(&format!("{DIRECTION}{DRAWN}"), &own);
    if keep_hits { text } else { text.replace(SEEN, SEEN_ONCE) }
}

/// The light kept on surfaces (`swrt_cache.hlsli`): the picks, their list, what they got into their pieces, the pieces, and the
/// light every probe takes of them.
static CACHE: [&[u8]; 6] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/cache_pick.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/cache_list.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/cache_add.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/cache_settle.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/cache_read.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/cache_sky.dxil")),
];
/// The places in the air for what moves (`swrt_figure.hlsli`): the surfaces' picks and their list beside them, a probe's place, the
/// probes traced for the places, the dispatches of the last three, what the probes got into their places, the places, which of them
/// see each other, and the light every probe takes of them.
static FIGURE: [&[u8]; 9] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/cache_pick_places.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/figure_home.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/figure_pick.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/cache_list_places.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/figure_args.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/figure_add.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/figure_settle.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/figure_join.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/figure_read.dxil")),
];
/// Their dispatches in the trace's own arguments, behind its three (`figure_args`): the picks, the places, the probes.
const FIGURE_ARGS: [u64; 3] = [64, 76, 88];
/// The probes on what moves that places serve (the shader's `FIGURE_MOVERS`) and the places' slots (`FIGURE_SLOTS`).
const MOVERS: u32 = 4096;
const PLACES: u32 = 1024;
/// The surfaces' picks from the buffer's end (`CACHE_PICKS`), and the places' words behind them (`FIGURE_AT`).
const PICKS_BACK: u64 = (5 << 20) - 32768 * 128;
const FIGURE_BEHIND: u64 = 16 + traced::LISTED * 4 + 16;
/// The bit of the fill's word that says what moves takes the rooms' mean (`figure_mean`).
const FIGURE_MEAN: u32 = 1 << 20;

/// The one-shot capture's: the first frame's surfaces, the sun's place, a ray of each kind, the places in the air.
static CATCH: [&[u8]; 4] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/catch_first.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/catch_sun.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/catch_rays.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/catch_air.dxil")),
];
/// Its two that take a lamp's light, as [`ROOM_PICTURES`].
static CATCH_PICTURES: [&[u8]; 2] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/catch_rays_pictures.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/catch_air_pictures.dxil")),
];
/// The rooms' program and the capture's, with the lamps' pictures (`pictures`) or as without them.
fn programs(pictures: bool) -> (&'static [u8], [&'static [u8]; 4]) {
    if pictures { (ROOM_PICTURES, [CATCH[0], CATCH[1], CATCH_PICTURES[0], CATCH_PICTURES[1]]) } else { (ROOM, CATCH) }
}
/// The pass that gives a probe its pieces' light, where the street has pieces too: in frames the title does not light.
static STREET_READ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cache_read_street_own.dxil"));
/// The groups of the pass over the pieces (the shader's `CACHE_SLOTS` / 64).
const PIECES: u32 = 32768 / 64;

struct Rays {
    cache: [ID3D12PipelineState; 6],
    room: ID3D12PipelineState,
    view: ID3D12PipelineState,
    even: ID3D12PipelineState,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Rays {}
// SAFETY: as above.
unsafe impl Sync for Rays {}

/// Whether this build has the programs (none without a dxc when it was made).
pub(crate) fn built() -> bool {
    !ROOM.is_empty() && !VIEW.is_empty() && CACHE.iter().all(|c| !c.is_empty())
}
fn rays(device: &ID3D12Device, pass: &Pass) -> Option<&'static Rays> {
    static MADE: OnceLock<Option<Rays>> = OnceLock::new();
    MADE.get_or_init(|| {
        if ROOM.is_empty() || VIEW.is_empty() {
            tracing::error!("software rays: this build has no programs for them (no dxc when it was made): none");
            return None;
        }
        // (Both lights' passes share one root signature.)
        let made = |code: &[u8]| crate::pipeline::ours_compute(device, &pass.root, &pass.root_bytes, code);
        let all = made(programs(lamppics::wanted()).0)
            .and_then(|room| Ok(Rays { cache: [made(CACHE[0])?, made(CACHE[1])?, made(CACHE[2])?, made(CACHE[3])?, made(if crate::swrtstreet::on() { STREET_READ } else { CACHE[4] })?, made(CACHE[5])?], room, view: made(VIEW)?, even: made(EVEN)? }))
            .map_err(|e| crate::swrt::end(&format!("the programs could not be made ({e})")))
            .ok();
        all
    })
    .as_ref()
}

/// The places' programs.
fn figure_passes(device: &ID3D12Device, pass: &Pass) -> Option<&'static [ID3D12PipelineState; 9]> {
    struct Made([ID3D12PipelineState; 9]);
    // SAFETY: D3D12 objects are free-threaded.
    unsafe impl Send for Made {}
    // SAFETY: as above.
    unsafe impl Sync for Made {}
    static MADE: OnceLock<Option<Made>> = OnceLock::new();
    MADE.get_or_init(|| {
        if FIGURE.iter().any(|c| c.is_empty()) {
            return None;
        }
        let made: windows::core::Result<Vec<_>> = FIGURE.iter().map(|code| crate::pipeline::ours_compute(device, &pass.root, &pass.root_bytes, code)).collect();
        made.map_err(|e| tracing::error!("software rays: the places' programs could not be made ({e}): what moves keeps rays of its own")).ok()?.try_into().ok().map(Made)
    })
    .as_ref()
    .map(|m| &m.0)
}
/// How what moves has its light in the frame being recorded: said by [`pick`], and the same for all of the frame's passes.
static WAY: Mutex<Figure> = Mutex::new(Figure::Own);
fn way() -> Figure {
    *WAY.lock().unwrap_or_else(|e| e.into_inner())
}

/// The programs, where they will be used.
pub(super) fn warm(device: &ID3D12Device, pass: &Pass) {
    if crate::swrt::on() {
        rays(device, pass);
        if crate::swrt::cached() && crate::swrtfigure::wanted() {
            figure_passes(device, pass);
        }
    }
}

pub(super) fn wait(list7: &ID3D12GraphicsCommandList7, before: (D3D12_BARRIER_SYNC, D3D12_BARRIER_ACCESS), after: (D3D12_BARRIER_SYNC, D3D12_BARRIER_ACCESS)) {
    let g = D3D12_GLOBAL_BARRIER { SyncBefore: before.0, SyncAfter: after.0, AccessBefore: before.1, AccessAfter: after.1 };
    let group = D3D12_BARRIER_GROUP { Type: D3D12_BARRIER_TYPE_GLOBAL, NumBarriers: 1, Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: &g } };
    // SAFETY: an open list; a group pointing at a live barrier.
    unsafe { list7.Barrier(&[group]) };
}
pub(super) const SHADED: (D3D12_BARRIER_SYNC, D3D12_BARRIER_ACCESS) = (D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_BARRIER_ACCESS_UNORDERED_ACCESS);
const COPIED_TO: (D3D12_BARRIER_SYNC, D3D12_BARRIER_ACCESS) = (D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_ACCESS_COPY_DEST);
pub(super) const COPIED_FROM: (D3D12_BARRIER_SYNC, D3D12_BARRIER_ACCESS) = (D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_ACCESS_COPY_SOURCE);

/// Pieces of upload memory taken a frame at most.
const PACKETS: usize = 2;
/// The root constants this pass borrows: the trace's count (the lamps here) and a slot it does not read (the tree's bytes).
const C_LAMPS: u32 = 1;
const C_BYTES: u32 = 20;
/// The slot of the second constants that says how the surfaces are filled (`g4_unused0`).
pub(super) const G4_FILL: u32 = 3;

/// Whether the tree last copied to the card is whole about the camera (`crate::swrt`, `Stand`); so its buffer, our programs and
/// the thread's upload memory were all to be had.
static READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// What this frame's pass does for our rays (`own`: the pass is one of theirs). Asked once a frame, before the trace.
pub(super) fn run(own: bool) -> Step {
    if !own || crate::swrt::off() {
        return Step::Plain;
    }
    let runs = runs(own, crate::swrt::ended() || crate::swrt::away(), READY.load(Relaxed));
    ease::EASE.lock().unwrap_or_else(|e| e.into_inner()).next(runs, crate::swrt::cached(), std::time::Instant::now())
}
/// The same where the title lights what they meet (`title`).
pub(super) fn run_titles() -> Step {
    if crate::swrt::off() {
        return Step::Plain;
    }
    let gone = crate::swrt::ended() || crate::swrt::away();
    ease::EASE.lock().unwrap_or_else(|e| e.into_inner()).titles(runs(true, gone, READY.load(Relaxed)), !gone, std::time::Instant::now())
}
/// Not before a tree stands, which it never does where one of the things it needs could not be made.
pub(super) fn runs(own: bool, off: bool, ready: bool) -> bool {
    own && !off && ready
}
/// Tells the trace, once its constants are set, that no rays of ours follow it: it is then as without them. (Else it leaves our own
/// light out of what it sees, which nothing would make up for: rooms darker than without the rays.) [`told`] takes it back.
pub(super) fn alone(l: &ID3D12GraphicsCommandList) {
    // SAFETY: an open list with our root signature.
    unsafe { l.SetComputeRoot32BitConstant(P_CONSTANTS, 1, C_BYTES) };
}
/// After the trace: the slot as every other pass has it.
pub(super) fn told(l: &ID3D12GraphicsCommandList) {
    // SAFETY: as above.
    unsafe { l.SetComputeRoot32BitConstant(P_CONSTANTS, 0, C_BYTES) };
}

/// Which of the rooms' probes are traced this frame, in the stead of all in the trace's list (`cache_pick`): between that
/// list and the trace, where our rays [`run`]. Bindings as in [`record`].
pub(super) fn pick(list: &HostList, device: &ID3D12Device, pass: &Pass, list7: &ID3D12GraphicsCommandList7, words: u64, probes: u64, before: u64, title: Option<&title::Passes>) {
    let _time = titlelamps::span(titlelamps::Part::Pick);
    if !crate::swrt::cached() {
        return;
    }
    let (Some((tree, bytes)), Some(rays)) = (crate::swrt::buffer(), rays(device, pass)) else { return };
    let l = &list.list();
    list.keep(tree);
    let asked = crate::swrtfigure::figure();
    let figure = if asked == Figure::Own { None } else { figure_passes(device, pass) };
    let now = if figure.is_some() { asked } else { Figure::Own };
    *WAY.lock().unwrap_or_else(|e| e.into_inner()) = now;
    wait(list7, SHADED, SHADED);
    // SAFETY: an open list with our root signature and the trace's views bound; our live buffers and pipelines.
    unsafe {
        l.SetComputeRootUnorderedAccessView(worldcache::P_TARGET, tree.GetGPUVirtualAddress());
        l.SetComputeRoot32BitConstant(P_CONSTANTS, crate::swrt::told_of(bytes), C_BYTES);
        l.SetComputeRoot32BitConstant(P_CONSTANTS, crate::swrt::budget(), C_LAMPS);
        // (For the trace and all our passes of the frame; nothing else reads it.)
        l.SetComputeRoot32BitConstant(P_G4, crate::swrt::fill_word() | if now == Figure::Mean { FIGURE_MEAN } else { 0 }, G4_FILL);
        // (The trace sets its own next.)
        l.SetComputeRootUnorderedAccessView(P_WORDS, words);
        if let Some(figure) = figure {
            crate::cardzones::own(list, "layer: software rays, places of what moves");
            let list_of = title.and_then(|t| t.lists.as_ref()).map_or(&figure[3], |l| &l[1]);
            picks(l, figure, (title.map_or(&figure[0], |t| &t.pick_places), list_of), (crate::swrt::budget(), probes), now, (&pass.trace.args, words), &|| wait(list7, SHADED, SHADED), &|read| histfill::use_list(list7, &pass.trace.args, read));
            crate::cardzones::own(list, "layer: screen probes, trace");
        } else {
            for pipe in [title.map_or(&rays.cache[0], |t| &t.pick), title.and_then(|t| t.lists.as_ref()).map_or(&rays.cache[1], |l| &l[0])] {
                l.SetPipelineState(pipe);
                l.Dispatch(probes.div_ceil(64) as u32, 1, 1);
                wait(list7, SHADED, SHADED);
            }
        }
        l.SetComputeRootUnorderedAccessView(worldcache::P_TARGET, before);
        l.SetComputeRoot32BitConstant(P_CONSTANTS, 0, C_LAMPS);
        l.SetComputeRoot32BitConstant(P_CONSTANTS, 0, C_BYTES);
    }
}

/// [`pick`] where what moves reads places: a place for each of its probes, those of them that are traced, and the dispatches of what
/// comes behind the walk into the trace's arguments. `args`: those, and the rays' buffer, which is bound again behind it.
///
/// # Safety
/// As [`pick`], whose bindings stand.
unsafe fn picks(l: &ID3D12GraphicsCommandList, figure: &[ID3D12PipelineState; 9], (first, last): (&ID3D12PipelineState, &ID3D12PipelineState), (budget, probes): (u32, u64), way: Figure, (args, words): (&ID3D12Resource, u64), wait: &dyn Fn(), listed: &dyn Fn(bool)) {
    let groups = probes.div_ceil(64) as u32;
    // SAFETY: as the function's.
    unsafe {
        let run = |k: usize, count: u32, groups: u32| {
            l.SetComputeRoot32BitConstant(P_CONSTANTS, count, C_LAMPS);
            l.SetPipelineState(match k {
                0 => first,
                3 => last,
                _ => &figure[k],
            });
            l.Dispatch(groups, 1, 1);
        };
        run(0, budget, groups);
        wait();
        if way == Figure::Places {
            // (Twice: `figure_home`.)
            for round in [1, 2] {
                run(1, round, MOVERS / 64);
                wait();
            }
            run(2, budget, MOVERS / 64);
            wait();
            listed(false);
            l.SetComputeRootUnorderedAccessView(P_WORDS, args.GetGPUVirtualAddress());
            run(4, budget, 1);
            listed(true);
            l.SetComputeRootUnorderedAccessView(P_WORDS, words);
        }
        run(3, budget, groups);
        wait();
    }
}

/// What the traced probes got into the pieces they stand on, and every probe's light from those about it.
fn keep(list: &HostList, device: &ID3D12Device, pass: &Pass, rays: &Rays, list7: &ID3D12GraphicsCommandList7, probes: u64, title: Option<&title::Passes>) {
    let l = &list.list();
    // (What moves, with places: beside the surfaces' passes, a step behind at the end.)
    let figure = if way() == Figure::Places { figure_passes(device, pass) } else { None };
    crate::cardzones::own(list, "layer: software rays, light kept on surfaces");
    wait(list7, SHADED, SHADED);
    // SAFETY: as in `record`, whose bindings stand.
    unsafe {
        l.SetComputeRoot32BitConstant(P_CONSTANTS, crate::swrt::budget(), C_LAMPS);
        l.SetPipelineState(title.map_or(&rays.cache[2], |t| &t.add));
        l.ExecuteIndirect(&pass.trace.dispatch, 1, &pass.trace.args, 0, None, 0);
        let of_figure = |k: usize, at: u64| {
            if let Some(f) = figure {
                l.SetPipelineState(match (title, k) {
                    (Some(t), 5) => &t.figure_add,
                    (Some(t), 8) => &t.figure_read,
                    _ => &f[k],
                });
                l.ExecuteIndirect(&pass.trace.dispatch, 1, &pass.trace.args, at, None, 0);
            }
        };
        of_figure(5, FIGURE_ARGS[0]);
        wait(list7, SHADED, SHADED);
        l.SetPipelineState(title.map_or(&rays.cache[3], |t| &t.settle));
        l.SetComputeRoot32BitConstant(P_G4, aftercut::frame(), aftercut::G4_CUT);
        // (The street's table lies behind the rooms' for this pass.)
        l.Dispatch(if title.is_some() && crate::swrtstreet::on() { 2 * PIECES } else { PIECES }, 1, 1);
        if let Some(f) = figure {
            l.SetPipelineState(title.map_or(&f[6], |t| &t.figure_settle));
            l.Dispatch(PLACES / 64, 1, 1);
        }
        wait(list7, SHADED, SHADED);
        if crate::swrt::sky() {
            crate::cardzones::own(list, "layer: software rays, sky seen");
            l.SetPipelineState(&rays.cache[5]);
            l.ExecuteIndirect(&pass.trace.dispatch, 1, &pass.trace.args, 0, None, 0);
            wait(list7, SHADED, SHADED);
            crate::cardzones::own(list, "layer: software rays, light kept on surfaces");
        }
        l.SetPipelineState(title.map_or(&rays.cache[4], |t| &t.read));
        let (x, y) = probe_groups(probes);
        l.Dispatch(x, y, 1);
        if figure.is_some() {
            of_figure(7, FIGURE_ARGS[1]);
            wait(list7, SHADED, SHADED);
            of_figure(8, FIGURE_ARGS[2]);
        }
    }
}

/// A frame's counts of the probes on what moves (`crate::swrtfigure::counted`), once the list that made them has run.
struct Counted(ID3D12Resource, Figure);
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Counted {}
impl Drop for Counted {
    fn drop(&mut self) {
        // SAFETY: our readback buffer of eight words, which nothing writes any more.
        unsafe {
            let mut data = std::ptr::null_mut();
            if self.0.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 32 }), Some(&mut data)).is_err() || data.is_null() {
                return;
            }
            let words = data.cast::<[u32; 8]>().read_unaligned();
            self.0.Unmap(0, Some(&D3D12_RANGE::default()));
            crate::swrtfigure::counted(self.1, words);
        }
    }
}
/// The counts copied back, between the picks and the pass that sets them to zero.
fn counts(list: &HostList, device: &ID3D12Device, list7: &ID3D12GraphicsCommandList7, tree: &ID3D12Resource, bytes: u64) {
    let Some(back) = readback(device, 32) else { return };
    let l = &list.list();
    let picks = (bytes & !31) - PICKS_BACK;
    wait(list7, SHADED, COPIED_FROM);
    // SAFETY: an open list; both buffers live, the ranges inside them.
    unsafe {
        l.CopyBufferRegion(&back, 0, tree, picks, 16);
        l.CopyBufferRegion(&back, 16, tree, picks + FIGURE_BEHIND, 16);
    }
    wait(list7, COPIED_FROM, SHADED);
    list.hold(Box::new(Counted(back, way())));
}

/// The tree's copies that wait, where the tree's thread has made any: in every pass of the probes, also one without our rays (Simple
/// lighting, no camera known), or the thread waits for its upload memory while what the title tells it piles up.
pub(super) fn copies(list: &HostList, list7: &ID3D12GraphicsCommandList7) {
    let Some((tree, _)) = crate::swrt::buffer() else { return };
    let l = &list.list();
    let mut copying = false;
    // (After a cut all that is there: the frame waits for it.)
    for _ in 0..if crate::swrt::atonce::hurries() { usize::MAX } else { PACKETS } {
        let Some(packet) = crate::swrt::packet() else { break };
        if !copying {
            copying = true;
            crate::cardzones::own(list, "layer: software rays, tree");
            wait(list7, SHADED, COPIED_TO);
        }
        if let Some(from) = packet.chunk.buffer() {
            for &(at, to, len) in &packet.copies {
                // SAFETY: an open list; both buffers live while the list holds them, the ranges inside them.
                unsafe { l.CopyBufferRegion(tree, to, from, at, len) };
            }
        }
        if let Some(stands) = packet.top {
            READY.store(stands, Relaxed);
        }
        list.hold(Box::new(packet.chunk));
    }
    if copying {
        list.keep(tree);
        wait(list7, COPIED_TO, SHADED);
    }
}

/// Before the pass asks whether a tree stands: after a cut it waits for that of the new place (`crate::swrt::atonce`), and the copies
/// that have come are recorded, so that a tree counts in its own frame.
pub(super) fn at_once(list: &HostList, list7: &ID3D12GraphicsCommandList7) {
    if crate::swrt::atonce::on() && !crate::swrt::off() {
        crate::swrt::atonce::wait(READY.load(Relaxed), || copies(list, list7));
        copies(list, list7);
    }
}

/// The rays, after the trace has written `words` for `probes` probes, whose list of rooms' probes `args` is for; the trace's bindings
/// are set, and are again after it (`before`: what stood at the tree's place). The caller waits for `words`. `step`: what
/// [`run`] said before the trace; without the rays, the tree's [`copies`] and what makes the change slow (`ease`). Whether the title's program lit them.
#[allow(clippy::too_many_arguments)]
pub(super) fn record(list: &HostList, device: &ID3D12Device, pass: &Pass, list7: &ID3D12GraphicsCommandList7, lamps: u32, words: u64, before: u64, size: (u32, u32), probes: u64, step: Step, every: Option<crate::swrtevery::Rays>, mut title: Option<title::Frame>) -> bool {
    let _time = titlelamps::span(titlelamps::Part::Rays);
    copies(list, list7);
    if step == Step::Plain {
        return false;
    }
    let (Some((tree, bytes)), Some(rays)) = (crate::swrt::buffer(), rays(device, pass)) else { return false };
    let l = &list.list();
    list.keep(tree);
    if step != Step::Rays {
        ease::eased(list, pass, rays, list7, (tree, bytes), (probes, before), step);
        return false;
    }
    // (The street's list lies elsewhere, where this check and the sky's rays do not look.)
    let street = title.is_some() && crate::swrtstreet::on();
    let even = !street && crate::swrt::even_due();
    let (part, named) = crate::swrt::part();
    crate::cardzones::own(list, named);
    wait(list7, SHADED, SHADED);
    // SAFETY: an open list with our root signature and the trace's views bound; our live buffers and pipelines.
    unsafe {
        l.SetComputeRootUnorderedAccessView(worldcache::P_TARGET, tree.GetGPUVirtualAddress());
        l.SetComputeRoot32BitConstant(P_CONSTANTS, crate::swrt::told_of(bytes), C_BYTES);
        if even {
            l.SetComputeRoot32BitConstant(P_CONSTANTS, 0, C_LAMPS);
            l.SetPipelineState(&rays.even);
            l.ExecuteIndirect(&pass.trace.dispatch, 1, &pass.trace.args, 0, None, 0);
            wait(list7, SHADED, SHADED);
        }
        l.SetComputeRoot32BitConstant(P_CONSTANTS, lamps, C_LAMPS);
        l.SetComputeRoot32BitConstant(P_CONSTANTS, crate::swrt::told_of(bytes) | part, C_BYTES);
        if !crate::swrt::cached() {
            // ([`pick`] has told it where light is kept on surfaces.)
            l.SetComputeRoot32BitConstant(P_G4, crate::swrt::fill_word(), G4_FILL);
        }
        if title.is_none() {
            l.SetPipelineState(&rays.room);
            // The first of the trace's three dispatches: a group a probe inside a room.
            l.ExecuteIndirect(&pass.trace.dispatch, 1, &pass.trace.args, 0, None, 0);
        }
    }
    let titles = title.as_ref().map(|t| t.passes);
    let mut lit = false;
    if let Some(title) = &mut title {
        // SAFETY: as above.
        let set = || unsafe {
            l.SetComputeRootUnorderedAccessView(worldcache::P_TARGET, tree.GetGPUVirtualAddress());
            l.SetComputeRootUnorderedAccessView(P_WORDS, words);
            l.SetComputeRoot32BitConstant(P_CONSTANTS, crate::swrt::told_of(bytes), C_BYTES);
            l.SetComputeRoot32BitConstant(P_G4, crate::swrt::fill_word() | if way() == Figure::Mean { FIGURE_MEAN } else { 0 }, G4_FILL);
        };
        lit = title::light_rays(list, device, pass, list7, title, every, &set);
    }
    if even {
        evenness(list, device, pass, rays, list7, tree, bytes);
    }
    if crate::swrt::cached() && every.is_none() {
        if crate::swrtfigure::count_due() {
            counts(list, device, list7, tree, bytes);
        }
        keep(list, device, pass, rays, list7, probes, titles);
    }
    if let Some(nth) = crate::swrt::catch_due() {
        catch(list, device, pass, list7, (lamps, nth), words, size, tree, bytes);
    }
    if crate::swrt::view_due() {
        view(list, device, rays, list7, words, size, tree);
    }
    // SAFETY: as above.
    unsafe {
        l.SetComputeRootUnorderedAccessView(worldcache::P_TARGET, before);
        l.SetComputeRoot32BitConstant(P_CONSTANTS, 0, C_LAMPS);
        l.SetComputeRoot32BitConstant(P_CONSTANTS, 0, C_BYTES);
    }
    lit
}

/// A comparison's bytes, looked at once the list that made them has run.
struct Back {
    buffer: ID3D12Resource,
    cells: (u32, u32),
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Back {}
impl Drop for Back {
    fn drop(&mut self) {
        // The picture's words, then eight counts.
        let n = (self.cells.0 * self.cells.1) as usize + 4;
        let mut words = vec![[0u32; 2]; n];
        // SAFETY: our readback buffer of `n` times eight bytes, which nothing writes any more.
        unsafe {
            let mut data = std::ptr::null_mut();
            if self.buffer.Map(0, Some(&D3D12_RANGE { Begin: 0, End: n * 8 }), Some(&mut data)).is_err() || data.is_null() {
                return;
            }
            std::ptr::copy_nonoverlapping(data.cast::<[u32; 2]>(), words.as_mut_ptr(), n);
            self.buffer.Unmap(0, Some(&D3D12_RANGE::default()));
        }
        let counts = words.split_off(n - 4).concat();
        crate::swrt::seen(words, self.cells.0 as usize, &counts);
    }
}

/// The tree against the picture's depth (`swrt_view`), copied back.
fn view(list: &HostList, device: &ID3D12Device, rays: &Rays, list7: &ID3D12GraphicsCommandList7, words: u64, (w, h): (u32, u32), tree: &ID3D12Resource) {
    let cells = (w / 4, h / 4);
    let bytes = u64::from(cells.0) * u64::from(cells.1) * 8;
    let Ok(out) = buffer_for(device, "rays, comparison", bytes) else { return };
    // (Behind the picture's words, what the rays met.)
    let Some(back) = readback(device, bytes + 32) else { return };
    let l = &list.list();
    crate::cardzones::own(list, "layer: software rays, comparison");
    // SAFETY: as in `record`.
    unsafe {
        l.SetComputeRootUnorderedAccessView(P_WORDS, out.GetGPUVirtualAddress());
        l.SetPipelineState(&rays.view);
        l.Dispatch(cells.0.div_ceil(8), cells.1.div_ceil(8), 1);
        l.SetComputeRootUnorderedAccessView(P_WORDS, words);
        wait(list7, SHADED, COPIED_FROM);
        l.CopyBufferRegion(&back, 0, &out, 0, bytes);
        l.CopyBufferRegion(&back, bytes, tree, 32, 32);
        wait(list7, COPIED_FROM, SHADED);
    }
    list.keep(&out);
    list.hold(Box::new(Back { buffer: back, cells }));
}

/// The capture's bytes and the tree's, once the list that made them has run.
struct Caught {
    back: ID3D12Resource,
    cells: u64,
    tree: u64,
    size: (u32, u32),
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Caught {}
impl Drop for Caught {
    fn drop(&mut self) {
        let n = (self.cells + self.tree) as usize;
        // SAFETY: our readback buffer of `n` bytes, which nothing writes any more.
        unsafe {
            let mut data = std::ptr::null_mut();
            if self.back.Map(0, Some(&D3D12_RANGE { Begin: 0, End: n }), Some(&mut data)).is_err() || data.is_null() {
                return;
            }
            let all = std::slice::from_raw_parts(data.cast::<u8>(), n);
            crate::swrt::caught(&all[..self.cells as usize], &all[self.cells as usize..], self.size);
            self.back.Unmap(0, Some(&D3D12_RANGE::default()));
        }
    }
}
/// The one-shot capture (`swrt_catch.hlsli`), frame `nth` of it: the surfaces in view and the sun's place in the first, a ray of
/// each kind from every place in each, the copy back behind the last. Bindings as in [`record`].
#[allow(clippy::too_many_arguments)]
fn catch(list: &HostList, device: &ID3D12Device, pass: &Pass, list7: &ID3D12GraphicsCommandList7, (lamps, nth): (u32, u32), words: u64, (w, h): (u32, u32), tree: &ID3D12Resource, bytes: u64) {
    struct Made(ID3D12Resource, [ID3D12PipelineState; 4]);
    // SAFETY: D3D12 objects are free-threaded.
    unsafe impl Send for Made {}
    // SAFETY: as above.
    unsafe impl Sync for Made {}
    static MADE: OnceLock<Option<Made>> = OnceLock::new();
    const PLACES: u32 = 24 * 24 * 8;
    let cells = u64::from(w / 4) * u64::from(h / 4) * 128 + u64::from(PLACES) * 96 + 32;
    let made = MADE.get_or_init(|| {
        let pipe = |k: usize| crate::pipeline::ours_compute(device, &pass.root, &pass.root_bytes, programs(lamppics::wanted()).1[k]);
        let all = (|| windows::core::Result::Ok(Made(buffer_for(device, "rays, capture", cells)?, [pipe(0)?, pipe(1)?, pipe(2)?, pipe(3)?])))();
        all.map_err(|e| tracing::error!("software rays: no capture ({e})")).ok()
    });
    let Some(Made(out, pipes)) = made else { return };
    let l = &list.list();
    list.keep(out);
    crate::cardzones::own(list, "layer: software rays, capture");
    wait(list7, SHADED, SHADED);
    // SAFETY: as in `record`; `out` holds the cells and the places.
    unsafe {
        l.SetComputeRootUnorderedAccessView(P_WORDS, out.GetGPUVirtualAddress());
        l.SetComputeRoot32BitConstant(P_CONSTANTS, lamps, C_LAMPS);
        let groups = ((w / 4).div_ceil(8), (h / 4).div_ceil(8));
        if nth == 0 {
            for (pipe, (x, y)) in pipes[..2].iter().zip([groups, (8, 8)]) {
                l.SetPipelineState(pipe);
                l.Dispatch(x, y, 1);
                wait(list7, SHADED, SHADED);
            }
        }
        if nth < crate::swrt::catch_frames() {
            for (pipe, (x, y)) in pipes[2..].iter().zip([groups, (PLACES, 1)]) {
                l.SetPipelineState(pipe);
                l.Dispatch(x, y, 1);
            }
        } else if let Some(back) = readback(device, cells + bytes) {
            wait(list7, SHADED, COPIED_FROM);
            l.CopyBufferRegion(&back, 0, out, 0, cells);
            l.CopyBufferRegion(&back, cells, tree, 0, bytes);
            wait(list7, COPIED_FROM, SHADED);
            list.hold(Box::new(Caught { back, cells, tree: bytes, size: (w, h) }));
        }
        l.SetComputeRootUnorderedAccessView(P_WORDS, words);
    }
    wait(list7, SHADED, SHADED);
}

/// A frame's records of how even the light is, kept once the list that made them has run.
struct EvenBack(ID3D12Resource);
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for EvenBack {}
impl Drop for EvenBack {
    fn drop(&mut self) {
        let n = crate::swrt::EVEN_BYTES as usize;
        // SAFETY: our readback buffer of `n` bytes, which nothing writes any more.
        unsafe {
            let mut data = std::ptr::null_mut();
            if self.0.Map(0, Some(&D3D12_RANGE { Begin: 0, End: n }), Some(&mut data)).is_err() || data.is_null() {
                return;
            }
            crate::swrt::even(std::slice::from_raw_parts(data.cast::<u8>(), n));
            self.0.Unmap(0, Some(&D3D12_RANGE::default()));
        }
    }
}
/// The second half of the records, after our rays, and all of them copied back.
fn evenness(list: &HostList, device: &ID3D12Device, pass: &Pass, rays: &Rays, list7: &ID3D12GraphicsCommandList7, tree: &ID3D12Resource, bytes: u64) {
    let Some(back) = readback(device, crate::swrt::EVEN_BYTES) else { return };
    let l = &list.list();
    wait(list7, SHADED, SHADED);
    // SAFETY: as in `record`.
    unsafe {
        l.SetComputeRoot32BitConstant(P_CONSTANTS, 1, C_LAMPS);
        l.SetPipelineState(&rays.even);
        l.ExecuteIndirect(&pass.trace.dispatch, 1, &pass.trace.args, 0, None, 0);
        wait(list7, SHADED, COPIED_FROM);
        l.CopyBufferRegion(&back, 0, tree, bytes - crate::swrt::EVEN_BYTES, crate::swrt::EVEN_BYTES);
        wait(list7, COPIED_FROM, SHADED);
    }
    list.hold(Box::new(EvenBack(back)));
}

pub(super) fn readback(device: &ID3D12Device, bytes: u64) -> Option<ID3D12Resource> {
    let mut made: Option<ID3D12Resource> = None;
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    // SAFETY: a plain creation; the out pointer is ours.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut made).ok()? };
    made
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::swrt::tree::{self, tests as trees};
    use windows::core::s;

    /// The rooms' program for waves of 4, without and with the lamps' pictures.
    static SMALL: [&[u8]; 2] = [include_bytes!(concat!(env!("OUT_DIR"), "/swrt_room_small.dxil")), include_bytes!(concat!(env!("OUT_DIR"), "/swrt_room_pictures_small.dxil"))];
    static ASKED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/swrt_rays.dxil"));

    #[test]
    fn the_trace_marks_the_rays_with_an_opening() {
        let all = ["WORLD_CACHE", "OCC_OWN", "OCC_START", "OCC_THIN", "OCC_NO_BODIES", "KEPT_LIGHT", "STREET_LIGHT", street::FAR_LIGHT];
        let without = source_with(true, false, &all);
        let with = source_with(true, false, &[&all[..], &[OWN_RAYS]].concat());
        assert_eq!(without.matches(DISTANCE).count(), 1, "the trace's distance is written in one place");
        assert!(!without.contains(OWN_RAYS) && with.matches(MARKED).count() == 1);
        assert_eq!((without.matches(SEEN).count(), without.matches(SEEN_ONCE).count()), (1, 0), "without our rays the text is as it was");
        assert_eq!((with.matches(SEEN).count(), with.matches(SEEN_ONCE).count()), (0, 1));
        assert!(with.contains(DRAWN_BY_TURN) && !without.contains(DRAWN_BY_TURN) && !with.contains(DRAWN));
        assert_eq!(marked(&without, true).matches(SEEN).count(), 1);
        crate::host::compile(&with, s!("trace"), s!("cs_5_1")).unwrap_or_else(|e| panic!("{e}"));
    }

    /// Our rays run only over a tree that stands: a buffer, a program or upload memory that could not be made leaves the trace as
    /// without them, and everything the trace does for them asks for that word.
    #[test]
    fn without_a_tree_the_trace_is_as_without_our_rays() {
        assert!(runs(true, false, true));
        assert!(!runs(true, false, false) && !runs(true, true, true) && !runs(false, false, true));
        for text in [MARKED, SEEN_ONCE] {
            assert_eq!(text.matches("unused3 == 0 && ").count(), 1, "{text}");
        }
        assert_eq!(DRAWN_BY_TURN.matches("unused3 != 0 || ").count(), 1);
        let with = source_with(true, false, &["WORLD_CACHE", "KEPT_LIGHT", OWN_RAYS]);
        assert_eq!(with.matches("unused3 == 0").count(), 2, "the trace's two other uses of our rays");
    }

    /// The tree's buffer as [`record`] uses it, copied to and then read and written by a program in one list, under the debug
    /// layer: made without a resource state nothing is said of it.
    #[test]
    #[ignore = "needs the debug layer, and a process of its own: LARP_BENCH_WARP=1 cargo test --release -p larp-gpu --lib -- --ignored the_trees_buffer"]
    fn the_trees_buffer_is_copied_to_and_walked_in_one_list() {
        // SAFETY: before the process's first device.
        unsafe {
            let mut debug: Option<ID3D12Debug> = None;
            D3D12GetDebugInterface(&mut debug).expect("the debug layer");
            let debug = debug.expect("the debug layer");
            debug.EnableDebugLayer();
            debug.cast::<ID3D12Debug1>().expect("its checks").SetEnableGPUBasedValidation(true);
        }
        let card = super::super::worldcache::tests::Card::debugged();
        let messages: ID3D12InfoQueue = card.device.cast().expect("the layer's messages");
        // (A plain program, which the software device can run too.)
        let text = "RWByteAddressBuffer w : register(u0); RWByteAddressBuffer t : register(u7);\n\
                    [numthreads(64, 1, 1)] void walk(uint3 id : SV_DispatchThreadID) { w.Store(id.x * 4, t.Load(id.x * 4)); t.Store(1024 + id.x * 4, id.x); }";
        let pso = card.pso(text, s!("walk"));
        let (_, table) = card.pass.table(&card.device);
        let up = card.input(&vec![0u8; 1 << 16]);
        let words = card.buffer(&vec![0u8; 64 * 32]);
        let list7: ID3D12GraphicsCommandList7 = card.list.cast().expect("barriers");
        let uses = |tree: &ID3D12Resource| -> Vec<String> {
            // SAFETY: an open list; live buffers.
            unsafe {
                messages.ClearStoredMessages();
                for _ in 0..2 {
                    wait(&list7, SHADED, COPIED_TO);
                    card.list.CopyBufferRegion(tree, 0, &up, 0, 1 << 16);
                    wait(&list7, COPIED_TO, SHADED);
                    bind(&card.list, &card.pass, table, &[(P_WORDS, words.GetGPUVirtualAddress()), (worldcache::P_TARGET, tree.GetGPUVirtualAddress())]);
                    card.list.SetPipelineState(&pso);
                    card.list.Dispatch(1, 1, 1);
                }
                card.run();
                (0..messages.GetNumStoredMessages())
                    .map(|i| {
                        let mut len = 0;
                        messages.GetMessage(i, None, &mut len).expect("its length");
                        let mut b = vec![0u64; len.div_ceil(8)];
                        messages.GetMessage(i, Some(b.as_mut_ptr().cast()), &mut len).expect("a message");
                        let m = &*b.as_ptr().cast::<D3D12_MESSAGE>();
                        format!("{:?} {:?}: {}", m.Severity, m.ID, String::from_utf8_lossy(std::slice::from_raw_parts(m.pDescription, m.DescriptionByteLength)))
                    })
                    .collect()
            }
        };
        let old = card.made(D3D12_HEAP_TYPE_DEFAULT, 1 << 16, true, D3D12_RESOURCE_STATE_COMMON);
        println!("made with a state: {:#?}", uses(&old));
        let said = uses(&stateless(&card.device, 1 << 16).expect("a buffer"));
        assert!(said.is_empty(), "{said:#?}");
        // The layer does listen: a copy past the end of a buffer is told.
        // SAFETY: an open list, closed with what the layer refuses and not run.
        unsafe {
            messages.ClearStoredMessages();
            card.list.CopyBufferRegion(&old, 1 << 16, &up, 0, 256);
            let _ = card.list.Close();
            assert!(messages.GetNumStoredMessages() > 0, "the debug layer says nothing at all");
        }
    }

    /// What the card's walk says of rays over a tree's bytes: start, reach, way and how (`swrt_rays` in `swrt.hlsl`); its eight words of each.
    pub(crate) fn walked_by_the_card(tree_bytes: &[u8], rays: &[([f32; 3], f32, [f32; 3], u32)]) -> Vec<[f32; 8]> {
        let card = super::super::worldcache::tests::Card::new();
        let mut asked: Vec<u8> = rays.iter().flat_map(|(o, t, d, how)| [o[0], o[1], o[2], *t, d[0], d[1], d[2]].map(f32::to_bits).into_iter().chain([*how])).flat_map(u32::to_le_bytes).collect();
        asked.resize(asked.len().next_multiple_of(64 * 32), 0);
        let (tree_at, words) = (card.buffer(tree_bytes), card.buffer(&asked));
        let pso = crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, ASKED).expect("the program");
        let (cpu, table) = card.pass.table(&card.device);
        let _ = cpu;
        // SAFETY: an open list; live buffers.
        unsafe {
            bind(&card.list, &card.pass, table, &[(P_WORDS, words.GetGPUVirtualAddress()), (worldcache::P_TARGET, tree_at.GetGPUVirtualAddress())]);
            card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, [0u32; CONSTANTS as usize].as_ptr().cast(), 0);
            card.list.SetComputeRoot32BitConstant(P_CONSTANTS, rays.len() as u32, 1);
            card.list.SetComputeRoot32BitConstant(P_CONSTANTS, tree_bytes.len() as u32, C_BYTES);
            card.list.SetPipelineState(&pso);
            card.list.Dispatch(rays.len().div_ceil(64) as u32, 1, 1);
        }
        card.run();
        let got = card.read(&words, 0, rays.len() as u64 * 32);
        got.chunks_exact(32).map(|r| std::array::from_fn(|k| f32::from_le_bytes([r[4 * k], r[4 * k + 1], r[4 * k + 2], r[4 * k + 3]]))).collect()
    }

    /// The card's walk against the processor's over the same bytes, nearest and any hit.
    #[test]
    #[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored the_card_walks"]
    fn the_card_walks_the_tree_as_the_processor_does() {
        let card = super::super::worldcache::tests::Card::new();
        let r = trees::room(7);
        let mut all = r.all;
        let head = tree::header(r.root, r.world.len() as u32, r.instances as u32, [0.0; 3], 24.0);
        all[..head.len()].copy_from_slice(&head);
        all.resize(all.len() + 128, 0);
        let bytes: Vec<u8> = all.iter().flat_map(|w| w.to_le_bytes()).collect();
        let mut c = trees::Chance(5);
        let n = 65536usize;
        let rays: Vec<([f32; 3], f32, [f32; 3], bool)> = (0..n)
            .map(|i| ([c.next(-3.5, 3.5), c.next(-4.5, 4.5), c.next(-1.3, 1.3)], if i % 3 == 0 { 1.5 } else { 24.0 }, c.way(), i % 2 == 1))
            .collect();
        let asked: Vec<u8> = rays
            .iter()
            .flat_map(|(o, t, d, any)| [o[0].to_bits(), o[1].to_bits(), o[2].to_bits(), t.to_bits(), d[0].to_bits(), d[1].to_bits(), d[2].to_bits(), u32::from(*any)])
            .flat_map(|w| w.to_le_bytes())
            .collect();
        let (tree_at, words) = (card.buffer(&bytes), card.buffer(&asked));
        let pso = crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, ASKED).expect("the program");
        let (_, table) = card.pass.table(&card.device);
        // SAFETY: an open list; live buffers.
        unsafe {
            bind(&card.list, &card.pass, table, &[(P_WORDS, words.GetGPUVirtualAddress()), (worldcache::P_TARGET, tree_at.GetGPUVirtualAddress())]);
            card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, [0u32; CONSTANTS as usize].as_ptr().cast(), 0);
            card.list.SetComputeRoot32BitConstant(P_CONSTANTS, n as u32, 1);
            card.list.SetComputeRoot32BitConstant(P_CONSTANTS, bytes.len() as u32, C_BYTES);
            card.list.SetPipelineState(&pso);
            card.list.Dispatch(n as u32 / 64, 1, 1);
        }
        card.run();
        let got = card.read(&words, 0, asked.len() as u64);
        let got: Vec<f32> = got.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        let (mut hits, mut wrong, mut turned) = (0, 0, 0);
        for (i, (o, most, d, any)) in rays.iter().enumerate() {
            let t = got[i * 8];
            let own = trees::walk(&all, r.root, *o, *d, *most);
            let same = match own {
                None => t < 0.0,
                Some(x) if *any => t >= x - 1e-3 && t <= *most,
                Some(x) => (t - x).abs() <= 1e-3 + 1e-4 * x,
            };
            hits += u32::from(own.is_some());
            wrong += u32::from(!same);
            let normal = [got[i * 8 + 1], got[i * 8 + 2], got[i * 8 + 3]];
            // Towards the ray's start, and of length one.
            turned += u32::from(t >= 0.0 && (trees::dot(normal, *d) > 1e-3 || (trees::dot(normal, normal) - 1.0).abs() > 1e-2));
        }
        println!("{n} rays, {hits} hits, {wrong} other than the processor's, {turned} normals wrong");
        assert!(hits > n as u32 / 2 && wrong <= n as u32 / 5000 && turned == 0);
    }

    /// The march of a ray through the picture as the trace has it (`steps` of them, four depths together), for rays as `swrt_rays` has them; those
    /// with a `w` below 0 are left out.
    const MARCH: &str = "
        cbuffer C : register(b0) {
            uint many; uint wide; uint high; uint most; uint4 none; float4 s;
        };
        RWByteAddressBuffer w : register(u0); // reach: many * 32
        Texture2D<float> depth : register(t0);
        [numthreads(64, 1, 1)] void march(uint3 id : SV_DispatchThreadID) {
            if (id.x >= many) return;
            float4 o = asfloat(w.Load4(id.x * 32)); float3 d = asfloat(w.Load3(id.x * 32 + 16));
            if (!(o.w > 0)) return;
            float2 size = float2(wide, high); float4 ahead = 0; float last = 0, met = -1;
            [loop] for (uint i = 1; i <= most; i++) {
                float f = float(i) / most, t = s.z * f * f + 0.03; float3 q = o.xyz + d * t;
                float z = q.x * s.x + q.y * s.y; if (z <= 0.05) break;
                float2 at = float2((q.x * s.y - q.y * s.x) / z / 0.8 * 0.5 + 0.5, 0.5 - ((q.z / z + 0.1) / 0.45) * 0.5) * size;
                if (any(at < 0) || any(at > size - 1)) break;
                uint lane = (i - 1) & 3;
                [branch] if (lane == 0) { [unroll] for (uint m = 0; m < 4; m++) {
                    float g = float(i + m) / most; float3 r = o.xyz + d * (s.z * g * g + 0.03); float y = max(r.x * s.x + r.y * s.y, 0.05);
                    ahead[m] = depth[int2(clamp(float2((r.x * s.y - r.y * s.x) / y / 0.8 * 0.5 + 0.5, 0.5 - ((r.z / y + 0.1) / 0.45) * 0.5) * size, 0, size - 1))]; } }
                float at_z = ahead[lane], thick = max(0.15, (t - last) * 1.5 + 0.02 * at_z);
                if (at_z > 0 && z > at_z + 0.01 && z < at_z + thick) { met = t; break; }
                last = t;
            }
            w.Store(id.x * 32, asuint(met));
        }";

    /// The tree of `bytes` with 20 vehicles and 40 people more, 4 to 22 m about its camera, as play has them near: vehicles drawn together to
    /// some 2,600 triangles, people a plain standing shape.
    fn with_bodies(bytes: &[u8]) -> Vec<u8> {
        let mut words: Vec<u32> = bytes.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        let f = |w: u32| f32::from_bits(w);
        let mut instances = Vec::new();
        let mut left = vec![(words[0], None::<tree::Box3>)];
        while let Some((w, bounds)) = left.pop() {
            let at = (w >> 3) as usize * 4;
            if w & 7 == 5 {
                let boxes = trees::boxes_of(&words[at..]);
                left.extend((0..4).filter(|k| words[at + k] != 0).map(|k| (words[at + k], Some(boxes[k]))));
            } else if let (6, Some(bounds)) = (w & 7, bounds) {
                instances.push(tree::Instance { bounds, into: std::array::from_fn(|k| f(words[at + k])), root: words[at + 12], room: 0, run: 0, mask: tree::EVERY, person: false, car: false });
            }
        }
        let still = instances.len();
        let ball = |half: [f32; 3], rows: usize| -> Vec<[[f32; 3]; 3]> {
            let p = |i: usize, k: usize| {
                let (a, c) = (std::f32::consts::PI * i as f32 / rows as f32, std::f32::consts::TAU * k as f32 / rows as f32);
                [half[0] * a.sin() * c.cos(), half[1] * a.sin() * c.sin(), half[2] * a.cos()]
            };
            (0..rows).flat_map(|i| (0..rows).flat_map(move |k| [[p(i, k), p(i + 1, k), p(i + 1, k + 1)], [p(i, k), p(i + 1, k + 1), p(i, k + 1)]])).collect()
        };
        let mut place = |more: Vec<u32>, words: &mut Vec<u32>| words.extend(more);
        for i in 0..60usize {
            let car = i < 20;
            let mut s = tree::structure(&if car { ball([2.3, 0.9, 0.7], 36) } else { ball([0.3, 0.2, 0.9], 10) }, true).expect("a body");
            words.resize(words.len().next_multiple_of(64), 0);
            let root = s.placed(words.len() as u64 * 4);
            let (a, r) = (i as f32 * 0.7, 4.0 + 0.3 * i as f32);
            let (c, z) = (a.cos(), a.sin());
            let way = [-z, -c, 0.0, r * c, c, -z, 0.0, r * z, 0.0, 0.0, 1.0, if car { -0.9 } else { -0.8 }];
            instances.push(tree::Instance { bounds: s.bounds.carried(&way), into: tree::inverse(&way).expect("a way back"), root, room: 0, run: 0, mask: tree::EVERY, person: !car, car });
            place(s.words, &mut words);
        }
        let mut top = tree::top(&instances).expect("a top");
        words.resize(words.len().next_multiple_of(64), 0);
        words[0] = top.placed(words.len() as u64 * 4);
        place(top.words, &mut words);
        words.resize(words.len() + 256, 0);
        println!("{still} instances at rest and 60 bodies");
        words.into_iter().flat_map(u32::to_le_bytes).collect()
    }

    /// What the rays of every probe cost over a tree of play (`LARP_BENCH_TREE`: the bytes a capture wrote), without the light of what they meet:
    /// a picture of 1280 x 720 and one of 1920 x 1088 from the tree's middle, four probes a tile of 32 pixels, 16 and 64 rays each in groups
    /// that are full, 24 m long and as long as the title's are (twice the diagonal of a cell of its world probes, by how far off the probe is).
    /// The tree as it was and with vehicles and people in it. The walk, and the march through the picture for those it has no answer for.
    /// The middle of 24 times and the least and most.
    #[test]
    #[ignore = "needs a D3D12 device and a tree: LARP_BENCH_TREE=<file> cargo test --release -p larp-gpu --lib -- --ignored every_probes_rays --nocapture"]
    fn every_probes_rays_have_their_price() {
        const TIMES: u32 = 24;
        type Asked = ([f32; 3], f32, [f32; 3]);
        let bytes = trees::renewed(&std::fs::read(std::env::var("LARP_BENCH_TREE").expect("LARP_BENCH_TREE")).expect("the tree"));
        let card = super::super::worldcache::tests::Card::new();
        let full_of_life = with_bodies(&bytes);
        let trees_at = [card.buffer(&bytes), card.buffer(&full_of_life)];
        let of = std::cell::Cell::new(0usize);
        // (`LARP_BENCH_WALKS`: other builds of `swrt_rays` to hold beside it, their files with `;` between.)
        let named = std::env::var("LARP_BENCH_WALKS").unwrap_or_default();
        let others: Vec<(&str, ID3D12PipelineState)> = named.split(';').filter(|f| !f.is_empty()).map(|f| (f, crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, &std::fs::read(f).expect(f)).expect(f))).collect();
        let walks = crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, ASKED).expect("the program");
        let used = std::cell::RefCell::new(walks.clone());
        let marches = card.pso(MARCH, s!("march"));
        let (cpu, table) = card.pass.table(&card.device);
        let cold = std::cell::RefCell::new(true);
        // The rays' words behind it, and the middle, least and most milliseconds.
        let run = |pso: &ID3D12PipelineState, rays: &[Asked], constants: &[u32], times: u32| -> (Vec<f32>, [f64; 3]) {
            let n = rays.len() as u32;
            let asked: Vec<u8> = rays.iter().flat_map(|(o, t, d)| [o[0], o[1], o[2], *t, d[0], d[1], d[2], 0.0]).flat_map(f32::to_le_bytes).collect();
            let (up, words) = (card.buffer(&asked), card.buffer(&asked));
            // SAFETY: an open list; live buffers and queries.
            unsafe {
                let mut made: Option<ID3D12QueryHeap> = None;
                card.device.CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2 * times, NodeMask: 0 }, &mut made).expect("queries");
                let queries = made.expect("queries");
                let stamps = card.made(D3D12_HEAP_TYPE_READBACK, u64::from(times) * 16, false, D3D12_RESOURCE_STATE_COPY_DEST);
                // (All in one list, behind lists of the same work without a gap: between single ones the card goes to a lower clock. It does so too
                // for the build's own program, whose reach is looked at on every dispatch (`crate::rootbounds`), which leaves the card idle: levels
                // are to be taken from `LARP_BENCH_WALKS`, some 2.5 times below that one's on an RX 5700 XT.)
                let list7: ID3D12GraphicsCommandList7 = card.list.cast().expect("barriers");
                let begun = std::time::Instant::now();
                let warm = std::time::Duration::from_millis(match (times, std::mem::take(&mut *cold.borrow_mut())) {
                    (1, _) => 0,
                    (_, true) => 2000,
                    _ => 150,
                });
                let mut last = false;
                while !last {
                    last = begun.elapsed() >= warm;
                    for i in 0..times {
                        wait(&list7, SHADED, COPIED_TO);
                        card.list.CopyBufferRegion(&words, 0, &up, 0, asked.len() as u64);
                        wait(&list7, COPIED_TO, SHADED);
                        bind(&card.list, &card.pass, table, &[(P_WORDS, words.GetGPUVirtualAddress()), (worldcache::P_TARGET, trees_at[of.get()].GetGPUVirtualAddress())]);
                        let mut c = [0u32; CONSTANTS as usize];
                        c[..constants.len()].copy_from_slice(constants);
                        card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, c.as_ptr().cast(), 0);
                        card.list.SetPipelineState(pso);
                        card.list.EndQuery(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 2 * i);
                        card.list.Dispatch(n.div_ceil(64), 1, 1);
                        card.uav_barrier();
                        card.list.EndQuery(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 2 * i + 1);
                    }
                    card.list.ResolveQueryData(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2 * times, &stamps, 0);
                    card.run();
                }
                let mut p = std::ptr::null_mut();
                stamps.Map(0, None, Some(&mut p)).expect("mapped");
                let t = std::slice::from_raw_parts(p.cast::<u64>(), 2 * times as usize);
                let hz = card.queue.GetTimestampFrequency().expect("a clock") as f64;
                let mut ms: Vec<f64> = t.chunks_exact(2).map(|t| (t[1] - t[0]) as f64 * 1000.0 / hz).collect();
                stamps.Unmap(0, None);
                ms.sort_by(f64::total_cmp);
                let got = card.read(&words, 0, asked.len() as u64).chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
                (got, [ms[ms.len() / 2], ms[0], ms[ms.len() - 1]])
            }
        };
        const NONE: Asked = ([0.0; 3], -1.0, [0.0, 0.0, 1.0]);
        let walk = |rays: &[Asked], times: u32| {
            let mut c = [0u32; C_BYTES as usize + 1];
            (c[1], c[C_BYTES as usize]) = (rays.len() as u32, if of.get() == 0 { bytes.len() } else { full_of_life.len() } as u32);
            run(&used.borrow(), rays, &c, times)
        };
        let full = |mut rays: Vec<Asked>| {
            rays.resize(rays.len().next_multiple_of(64), NONE);
            rays
        };
        // How far the title's rays go from a place: by the finest of its grids the place lies in.
        let titles = |o: &[f32; 3]| {
            let level = (0..5).find(|&l| o[0].abs().max(o[1].abs()) <= 16.0 * (1 << l) as f32 && o[2].abs() <= [16.0, 32.0, 32.0, 32.0, 64.0][l as usize]).unwrap_or(4);
            (3.464_101_6 * (1 << level) as f32).min(24.0)
        };
        for (w, h) in [(1280u32, 720u32), (1920, 1088)] {
            for (turn, bodies) in (0..4).flat_map(|t| [(t, 0), (t, 1)]) {
                of.set(bodies);
                let yaw = turn as f32 * std::f32::consts::FRAC_PI_2;
                let (sn, cs) = yaw.sin_cos();
                let eye = |x: u32, y: u32| -> ([f32; 3], f32) {
                    let (a, b) = (0.8 * (2.0 * (x as f32 + 0.5) / w as f32 - 1.0), 0.45 * (1.0 - 2.0 * (y as f32 + 0.5) / h as f32) - 0.1);
                    let d = [cs + a * sn, sn - a * cs, b];
                    let l = trees::dot(d, d).sqrt();
                    (d.map(|v| v / l), l)
                };
                // The picture's depth, by the same walk.
                let mut deep = Vec::with_capacity((w * h * 4) as usize);
                let all: Vec<Asked> = (0..w * h).map(|i| ([0.0; 3], 24.0, eye(i % w, i / w).0)).collect();
                for (part, rays) in all.chunks(1 << 18).enumerate() {
                    let got = walk(&full(rays.to_vec()), 1).0;
                    deep.extend((0..rays.len()).flat_map(|i| {
                        let p = (part << 18 | i) as u32;
                        (if got[i * 8] > 0.0 { got[i * 8] / eye(p % w, p / w).1 } else { 0.0 }).to_le_bytes()
                    }));
                }
                let depth = card.texture(w, h, DXGI_FORMAT_R32_FLOAT, 4, &deep, false);
                // SAFETY: a slot of the pass's heap; a live texture.
                unsafe { card.device.CreateShaderResourceView(&depth, Some(&srv(DXGI_FORMAT_R32_FLOAT, 0)), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu }) };
                let mut placed = 0;
                let eyes: Vec<Asked> = (0..(w / 32) * h.div_ceil(32) * 4)
                    .filter_map(|i| {
                        let (tile, k) = (i / 4, i % 4);
                        let (x, y) = (tile % (w / 32) * 32 + 8 + (k & 1) * 16, tile / (w / 32) * 32 + 8 + (k >> 1) * 16);
                        (y < h).then(|| ([0.0; 3], 24.0, eye(x, y).0))
                    })
                    .inspect(|_| placed += 1)
                    .collect();
                let seen = walk(&full(eyes.clone()), 1).0;
                let probes: Vec<([f32; 3], [f32; 3])> = eyes
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| seen[i * 8] > 0.0)
                    .map(|(i, e)| {
                        let n = [seen[i * 8 + 1], seen[i * 8 + 2], seen[i * 8 + 3]];
                        (std::array::from_fn(|k| e.2[k] * seen[i * 8] + n[k] * 0.02), n)
                    })
                    .collect();
                println!("{w} x {h}, {:.0} degrees{}: {placed} probes in the picture, {} of them on something within 24 m", yaw.to_degrees(), if bodies == 1 { ", vehicles and people" } else { "" }, probes.len());
                if probes.is_empty() {
                    continue;
                }
                for (each, short) in [(16usize, false), (16, true), (64, false), (64, true)] {
                    let mut c = trees::Chance(11);
                    let mut rays: Vec<Asked> = Vec::new();
                    for (o, n) in &probes {
                        for _ in 0..each {
                            let d = c.way();
                            rays.push((*o, if short { titles(o) } else { 24.0 }, if trees::dot(d, *n) < 0.0 { d.map(|v| -v) } else { d }));
                        }
                    }
                    let rays = full(rays);
                    let march = |rays: &[Asked]| run(&marches, rays, &[rays.len() as u32, w, h, STEPS, 0, 0, 0, 0, cs.to_bits(), sn.to_bits(), REACH.to_bits(), 0], TIMES);
                    let (got, tree) = walk(&rays, TIMES);
                    if each == 16 {
                        // (There and back: a row counts where both turns agree.)
                        let mut row = String::new();
                        for (name, walks) in others.iter().chain(others.iter().rev()) {
                            used.replace(walks.clone());
                            let (other, t) = walk(&rays, TIMES);
                            let differ = other.chunks_exact(8).zip(got.chunks_exact(8)).filter(|(a, b)| {
                                // (Another word, distance or normal; the builds before had one word for all that met nothing.)
                                let one = |v: f32| if v < 0.0 { -1.0 } else { v };
                                let n = a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
                                !((one(a[0]) - one(b[0])).abs() <= 1e-3 && (a[0] < 0.0 || n > 0.999))
                            }).count();
                            row += &format!("; {name} {:.3} ({differ} differ)", t[0]);
                        }
                        used.replace(walks.clone());
                        if !row.is_empty() {
                            println!("    other walks{row}");
                        }
                    }
                    if each == 16 {
                        // One ray in each of 16 equal parts of a probe's half sphere, as the pass asks them; a tile of four probes numbered probe by
                        // probe, and with the same part of the four side by side.
                        let mut by_probe: Vec<Asked> = Vec::new();
                        for (o, n) in &probes {
                            let s = if n[2] >= 0.0 { 1.0 } else { -1.0 };
                            let w = 1.0 / (s + n[2]);
                            let (a, b) = ([s * n[0] * n[0] * w - 1.0, s * n[0] * n[1] * w, s * n[0]], [n[0] * n[1] * w, n[1] * n[1] * w - s, n[1]]);
                            for k in 0..16 {
                                let z = 1.0 - ((k / 4) as f32 + c.next(0.0, 1.0)) / 4.0;
                                let (turn, r) = (((k % 4) as f32 + c.next(0.0, 1.0)) / 4.0 * std::f32::consts::TAU, (1.0 - z * z).max(0.0).sqrt());
                                by_probe.push((*o, if short { titles(o) } else { 24.0 }, std::array::from_fn(|i| r * turn.cos() * a[i] + r * turn.sin() * b[i] + z * n[i])));
                            }
                        }
                        let by_probe = full(by_probe);
                        let by_way: Vec<Asked> = by_probe.chunks_exact(64).flat_map(|t| (0..64).map(|i| t[(i % 4) * 16 + i / 4])).collect();
                        let t = [&by_probe, &by_way, &by_way, &by_probe].map(|r| walk(r, TIMES).1[0]);
                        println!("    in parts, probe by probe {:.3} and {:.3} ms; the same way side by side {:.3} and {:.3}", t[0], t[3], t[1], t[2]);
                    }
                    let left: Vec<Asked> = rays.iter().enumerate().filter(|(i, r)| r.1 > 0.0 && got[i * 8] < 0.0).map(|(_, r)| *r).collect();
                    let real = rays.iter().filter(|r| r.1 > 0.0).count();
                    let rest = if left.is_empty() { [0.0; 3] } else { march(&full(left.clone())).1 };
                    let ms = |t: [f64; 3]| format!("{:.3} ({:.3} to {:.3})", t[0], t[1], t[2]);
                    println!("  {each:>2} rays a probe{}, {real} in all: walk {} ms, {} meet; march of the {} the walk leaves {} ms", if short { ", the title's length" } else { "" }, ms(tree), real - left.len(), left.len(), ms(rest));
                }
            }
        }
    }

    /// What is not built yet stands as its box: a ray that comes to the box before any surface, or starts in it and meets nothing, has no
    /// answer; one that meets a surface before it has that, and one that passes by has left the tree.
    #[test]
    #[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored the_card_does_not_know"]
    fn the_card_does_not_know_what_a_gap_hides() {
        let card = super::super::worldcache::tests::Card::new();
        // A wall of 8 x 8 m across x, once at 5 m; gaps before a part of it, behind it, and about a place where rays start.
        let wall = [[[0.0f32, -4.0, -4.0], [0.0, 4.0, -4.0], [0.0, 4.0, 4.0]], [[0.0, -4.0, -4.0], [0.0, 4.0, 4.0], [0.0, -4.0, 4.0]]];
        let mut built = tree::structure(&wall, true).expect("a wall");
        let at = 4096u64;
        let root = built.placed(at);
        let way = [1.0, 0.0, 0.0, 5.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0f32];
        let stands = tree::Instance { bounds: built.bounds.carried(&way), into: tree::inverse(&way).expect("a way back"), root, room: 0, run: 0, mask: tree::EVERY, person: false, car: false };
        let boxes = [([2.0f32, -1.0, -1.0], [3.0f32, 1.0, 1.0]), ([7.0, -4.0, -4.0], [8.0, 4.0, 4.0]), ([-9.0, -9.0, -1.0], [-7.0, -7.0, 1.0])];
        let gap = |(lo, hi): ([f32; 3], [f32; 3])| tree::Instance { bounds: tree::Box3 { lo, hi }, into: [0.0; 12], root: 0, room: 0, run: 0, mask: tree::EVERY, person: false, car: false };
        let mut top = tree::top(&std::iter::once(stands).chain(boxes.map(gap)).collect::<Vec<_>>()).expect("a top");
        let first = top.placed(64);
        let mut all = vec![0u32; at as usize / 4];
        all[..8].copy_from_slice(&tree::header(first, 2, 4, [0.0; 3], 24.0));
        all[16..16 + top.words.len()].copy_from_slice(&top.words);
        all.extend(&built.words);
        all.resize(all.len() + 128, 0);
        let mut c = trees::Chance(11);
        let n = 16384usize;
        let rays: Vec<([f32; 3], [f32; 3], bool)> = (0..n)
            .map(|i| {
                let from = if i % 4 == 3 { [-8.0, -8.0, 0.0] } else { [c.next(-1.0, 1.0), c.next(-1.0, 1.0), c.next(-1.0, 1.0)] };
                (from, c.way(), i % 2 == 1)
            })
            .collect();
        let asked: Vec<u8> = rays.iter().flat_map(|(o, d, any)| [o[0], o[1], o[2], 24.0, d[0], d[1], d[2]].map(f32::to_bits).into_iter().chain([u32::from(*any)])).flat_map(|w| w.to_le_bytes()).collect();
        let bytes: Vec<u8> = all.iter().flat_map(|w| w.to_le_bytes()).collect();
        let (tree_at, words) = (card.buffer(&bytes), card.buffer(&asked));
        let pso = crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, ASKED).expect("the program");
        let (_, table) = card.pass.table(&card.device);
        // SAFETY: an open list; live buffers.
        unsafe {
            bind(&card.list, &card.pass, table, &[(P_WORDS, words.GetGPUVirtualAddress()), (worldcache::P_TARGET, tree_at.GetGPUVirtualAddress())]);
            card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, [0u32; CONSTANTS as usize].as_ptr().cast(), 0);
            card.list.SetComputeRoot32BitConstant(P_CONSTANTS, n as u32, 1);
            card.list.SetComputeRoot32BitConstant(P_CONSTANTS, bytes.len() as u32, C_BYTES);
            card.list.SetPipelineState(&pso);
            card.list.Dispatch(n as u32 / 64, 1, 1);
        }
        card.run();
        let got = card.read(&words, 0, asked.len() as u64);
        let (mut seen, mut wrong) = ([0u32; 3], 0);
        for (i, (o, d, any)) in rays.iter().enumerate() {
            let t = f32::from_le_bytes(std::array::from_fn(|k| got[i * 32 + k]));
            let hit = wall.iter().filter_map(|w| trees::meets(*o, *d, &w.map(|p| [p[0] + 5.0, p[1], p[2]]))).fold(f32::INFINITY, f32::min);
            let enters = boxes.iter().filter_map(|(lo, hi)| {
                let (mut a, mut b) = (f32::NEG_INFINITY, f32::INFINITY);
                for k in 0..3 {
                    let (x, y) = ((lo[k] - o[k]) / d[k], (hi[k] - o[k]) / d[k]);
                    (a, b) = (a.max(x.min(y)), b.min(x.max(y)));
                }
                (b >= a.max(0.0) && a < 24.0).then_some(a)
            });
            let (within, before) = enters.fold((false, f32::INFINITY), |(w, n), a| if a <= 0.0 { (true, n) } else { (w, n.min(a)) });
            let want = if hit <= 24.0 && (*any || hit <= before) { hit } else if within || before < f32::INFINITY { -2.0 } else { -1.0 };
            seen[if want >= 0.0 { 0 } else if want < -1.5 { 1 } else { 2 }] += 1;
            wrong += u32::from((t - want).abs() > 2e-3);
        }
        println!("{n} rays: {} met the wall, {} not known, {} left; {wrong} other than reckoned", seen[0], seen[1], seen[2]);
        assert!(seen.iter().all(|&s| s > 500) && wrong <= 4);
    }

    /// A start within a gap, a wall and another gap before it, met in each of the six orders: not known, from the start on. A wall just where a
    /// gap begins is met in both orders, and with a gap before the wall the way is known up to it.
    #[test]
    #[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored the_card_says_the_same"]
    fn the_card_says_the_same_in_any_order() {
        let card = super::super::worldcache::tests::Card::new();
        let pso = crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, ASKED).expect("the program");
        let wall = [[[0.0f32, -4.0, -4.0], [0.0, 4.0, -4.0], [0.0, 4.0, 4.0]], [[0.0, -4.0, -4.0], [0.0, 4.0, 4.0], [0.0, -4.0, 4.0]]];
        let gap = |x: [f32; 2]| tree::Instance { bounds: tree::Box3 { lo: [x[0], -1.0, -1.0], hi: [x[1], 1.0, 1.0] }, into: [0.0; 12], root: 0, room: 0, run: 0, mask: tree::EVERY, person: false, car: false };
        // What stands on the way along x (`within`: the start in a gap; a wall; a gap from there on), and what is said: the distance or word, the reach.
        for (within, stands, other, want) in [(true, 4.0f32, 2.0f32, (-2.0f32, 0.0f32)), (false, 4.0, 2.0, (-2.0, 2.0)), (false, 2.0, 2.0, (2.0, 2.0)), (false, 2.0, 4.0, (2.0, 2.0)), (true, 2.0, 4.0, (2.0, 2.0)), (false, 22.0, 20.0, (-2.0, 20.0)), (false, 30.0, 23.9999, (-2.0, 24.0))] {
            // (A box a tenth of a millimetre thick, and one that begins just short of the ray's end.)
            let thick = if other == 20.0 { 1e-4 } else { 1.0 };
            for order in [[0usize, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
                let mut built = tree::structure(&wall, true).expect("a wall");
                let root = built.placed(4096);
                let way = [1.0, 0.0, 0.0, stands, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0f32];
                let first = if within { gap([-1.0, 1.0]) } else { gap([-9.0, -8.0]) };
                let mut top = tree::top(&[first, tree::Instance { bounds: built.bounds.carried(&way), into: tree::inverse(&way).expect("a way back"), root, room: 0, run: 0, mask: tree::EVERY, person: false, car: false }, gap([other, other + thick])]).expect("a top");
                let at = top.placed(64);
                let mut all = vec![0u32; 1024];
                all[..8].copy_from_slice(&tree::header(at, 2, 3, [0.0; 3], 24.0));
                all[16..16 + top.words.len()].copy_from_slice(&top.words);
                // The order of the visit: by where the boxes about the three begin in the node above them.
                let node = (at >> 3) as usize * 4;
                assert_eq!(at & 7, 5);
                let mut found = 0;
                for k in 0..4 {
                    let child = all[node + k];
                    if child == 0 {
                        continue;
                    }
                    let c = (child >> 3) as usize * 4;
                    let which = if all[c + 12] != 0 { 1 } else if f32::from_bits(all[c]) == other { 2 } else { 0 };
                    let rank = order.iter().position(|&o| o == which).expect("one of three") as f32;
                    trees::rebox(&mut all, node, k, tree::Box3 { lo: [0.1 + 0.1 * rank, -9.0, -9.0], hi: [20.0, 9.0, 9.0] });
                    found += 1;
                }
                assert_eq!(found, 3);
                all.extend(&built.words);
                all.resize(all.len() + 128, 0);
                let bytes = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_le_bytes()).collect() };
                let ray = [0.0f32, 0.0, 0.0, 24.0, 1.0, 1e-4, 3e-3, 0.0].map(f32::to_bits);
                let (tree_at, words) = (card.buffer(&bytes(&all)), card.buffer(&bytes(&ray.repeat(64))));
                let (_, table) = card.pass.table(&card.device);
                // SAFETY: an open list; live buffers.
                unsafe {
                    bind(&card.list, &card.pass, table, &[(P_WORDS, words.GetGPUVirtualAddress()), (worldcache::P_TARGET, tree_at.GetGPUVirtualAddress())]);
                    card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, [0u32; CONSTANTS as usize].as_ptr().cast(), 0);
                    card.list.SetComputeRoot32BitConstant(P_CONSTANTS, 64, 1);
                    card.list.SetComputeRoot32BitConstant(P_CONSTANTS, all.len() as u32 * 4, C_BYTES);
                    card.list.SetPipelineState(&pso);
                    card.list.Dispatch(1, 1, 1);
                }
                card.run();
                let got = card.read(&words, 0, 32);
                let f = |k: usize| f32::from_le_bytes(std::array::from_fn(|b| got[k * 4 + b]));
                assert!((f(0) - want.0).abs() < 1e-3 && (f(7) - want.1).abs() < 1e-3, "within {within}, wall {stands}, gap {other}, order {order:?}: {} to {}, not {want:?}", f(0), f(7));
            }
        }
    }

    /// The tree knows a ball of 24 m about its camera, and a ray ends where it leaves that, however far it has come: a wall just outside is not
    /// met, and the way to it is not open but left. One that starts outside has no answer. What is kept by its place passes by a vehicle, built or not.
    #[test]
    #[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored the_card_ends"]
    fn the_card_ends_a_ray_where_the_tree_does() {
        let card = super::super::worldcache::tests::Card::new();
        let wall = [[[0.0f32, -4.0, -4.0], [0.0, 4.0, -4.0], [0.0, 4.0, 4.0]], [[0.0, -4.0, -4.0], [0.0, 4.0, 4.0], [0.0, -4.0, 4.0]]];
        let mut built = tree::structure(&wall, true).expect("a wall");
        let at = 4096u64;
        let root = built.placed(at);
        let stands = |x: f32, y: f32, car: bool| {
            let way = [1.0, 0.0, 0.0, x, 0.0, 1.0, 0.0, y, 0.0, 0.0, 1.0, 0.0f32];
            tree::Instance { bounds: built.bounds.carried(&way), into: tree::inverse(&way).expect("a way back"), root, room: 0, run: 0, mask: tree::EVERY, person: false, car }
        };
        // Walls at 5 and 26 m; to the side a vehicle at 5 m before a wall at 10; on the other the box of one that is not built, and a wall.
        let gap = tree::Instance { bounds: tree::Box3 { lo: [4.0, -21.0, -4.0], hi: [6.0, -11.0, 4.0] }, into: [0.0; 12], root: 0, room: 0, run: 0, mask: tree::EVERY, person: false, car: true };
        let mut top = tree::top(&[stands(5.0, 0.0, false), stands(26.0, 0.0, false), stands(5.0, 15.0, true), stands(10.0, 15.0, false), gap, stands(10.0, -15.0, false)]).expect("a top");
        let first = top.placed(64);
        let run = |whole: f32, rays: &[([f32; 3], [f32; 3], u32)]| -> Vec<f32> {
            let mut all = vec![0u32; at as usize / 4];
            all[..8].copy_from_slice(&tree::header(first, 2, 6, [0.0; 3], 24.0));
            all[tree::WHOLE] = whole.to_bits();
            all[16..16 + top.words.len()].copy_from_slice(&top.words);
            all.extend(&built.words);
            all.resize(all.len() + 128, 0);
            let asked: Vec<u8> = rays.iter().cycle().take(64).flat_map(|(o, d, how)| [o[0], o[1], o[2], 24.0, d[0], d[1], d[2]].map(f32::to_bits).into_iter().chain([*how])).flat_map(|w| w.to_le_bytes()).collect();
            let bytes: Vec<u8> = all.iter().flat_map(|w| w.to_le_bytes()).collect();
            let (tree_at, words) = (card.buffer(&bytes), card.buffer(&asked));
            let pso = crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, ASKED).expect("the program");
            let (_, table) = card.pass.table(&card.device);
            // SAFETY: an open list; live buffers.
            unsafe {
                bind(&card.list, &card.pass, table, &[(P_WORDS, words.GetGPUVirtualAddress()), (worldcache::P_TARGET, tree_at.GetGPUVirtualAddress())]);
                card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, [0u32; CONSTANTS as usize].as_ptr().cast(), 0);
                card.list.SetComputeRoot32BitConstant(P_CONSTANTS, 64, 1);
                card.list.SetComputeRoot32BitConstant(P_CONSTANTS, bytes.len() as u32, C_BYTES);
                card.list.SetPipelineState(&pso);
                card.list.Dispatch(1, 1, 1);
            }
            card.run();
            let got = card.read(&words, 0, asked.len() as u64);
            (0..rays.len()).map(|i| f32::from_le_bytes(std::array::from_fn(|k| got[i * 32 + k]))).collect()
        };
        // (Beside the edge the two triangles have in common.)
        let (out, back) = ([1.0f32, 1e-3, 5e-3], [-1.0f32, 1e-3, 5e-3]);
        let near = |got: &[f32], want: &[f32]| assert!(got.len() == want.len() && got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.02), "{got:?}, not {want:?}");
        let rays = [([20.0, 0.0, 0.0], out, 4), ([20.0, 0.0, 0.0], back, 4), ([25.0, 0.0, 0.0], back, 4), ([0.0, 0.0, 0.0], back, 4), ([20.0, 0.0, 0.0], out, 0)];
        near(&run(24.0, &rays), &[-3.0, 15.0, -2.0, -3.0, 6.0]);
        // (While something is missing the end of what is known is no way out.)
        near(&run(12.0, &rays), &[-2.0, -2.0, -2.0, -1.0, 6.0]);
        let [car, gap] = [[0.0, 15.0, 0.0], [0.0, -15.0, 0.0]];
        near(&run(24.0, &[(car, out, 4), (car, out, 12), (gap, out, 4), (gap, out, 12)]), &[5.0, 10.0, -2.0, 10.0]);
    }

    /// A ray that starts on something that moves, a hand's breadth inside a vehicle's coarse skin, leaves it; the roof over the driver, a
    /// sheet of one skin, stops one all the same, and so does the skin from outside. Rays that start on what stands still meet it all.
    #[test]
    #[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored the_card_lets"]
    fn the_card_lets_rays_off_a_vehicles_own_skin() {
        let card = super::super::worldcache::tests::Card::new();
        // A box of 4 x 2 x 1.4 m whose sides face out.
        let half = [2.0f32, 1.0, 0.7];
        let mut skin: Vec<[[f32; 3]; 3]> = Vec::new();
        for axis in 0..3 {
            for side in [-1.0f32, 1.0] {
                let p = |u: f32, v: f32| -> [f32; 3] {
                    let mut p = [0.0; 3];
                    (p[axis], p[(axis + 1) % 3], p[(axis + 2) % 3]) = (side * half[axis], u * half[(axis + 1) % 3], v * half[(axis + 2) % 3]);
                    p
                };
                let (a, b, c, d) = (p(-1.0, -1.0), p(side, -side), p(1.0, 1.0), p(-side, side));
                skin.extend([[a, b, c], [a, c, d]]);
            }
        }
        let mut built = tree::structure(&skin, true).expect("a skin");
        let at = 4096u64;
        let root = built.placed(at);
        let into = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0f32];
        let mut top = tree::top(&[tree::Instance { bounds: built.bounds, into, root, room: 0, run: 0, mask: tree::EVERY, person: false, car: true }]).expect("a top");
        let first = top.placed(64);
        let mut all = vec![0u32; at as usize / 4];
        all[..8].copy_from_slice(&tree::header(first, 12, 1, [0.0; 3], 24.0));
        all[16..16 + top.words.len()].copy_from_slice(&top.words);
        all.extend(&built.words);
        all.resize(all.len() + 128, 0);
        // Start, way, whether it starts on what moves, and the distance looked for.
        let up = [0.01f32, 0.02, 1.0];
        let rays: Vec<([f32; 3], [f32; 3], bool, f32)> = vec![
            ([0.3, 0.2, 0.6], up, true, -1.0),
            ([0.3, 0.2, 0.6], up, false, 0.1),
            ([0.3, 0.2, 0.0], up, true, 0.7),
            ([0.3, 0.2, 0.8], [0.01, 0.02, -1.0], true, 0.1),
            ([1.9, 0.2, 0.0], [1.0, 0.01, 0.02], true, -1.0),
            ([1.9, 0.2, 0.0], [-1.0, 0.01, 0.02], true, 3.9),
        ];
        let rays: Vec<_> = rays.iter().cycle().take(64).copied().collect();
        let asked: Vec<u8> = rays
            .iter()
            .enumerate()
            .flat_map(|(i, (o, d, on_it, _))| [o[0], o[1], o[2], 24.0, d[0], d[1], d[2]].map(f32::to_bits).into_iter().chain([u32::from(*on_it) << 1 | u32::from(i >= 32)]))
            .flat_map(|w| w.to_le_bytes())
            .collect();
        let bytes: Vec<u8> = all.iter().flat_map(|w| w.to_le_bytes()).collect();
        let (tree_at, words) = (card.buffer(&bytes), card.buffer(&asked));
        let pso = crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, ASKED).expect("the program");
        let (_, table) = card.pass.table(&card.device);
        // SAFETY: an open list; live buffers.
        unsafe {
            bind(&card.list, &card.pass, table, &[(P_WORDS, words.GetGPUVirtualAddress()), (worldcache::P_TARGET, tree_at.GetGPUVirtualAddress())]);
            card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, [0u32; CONSTANTS as usize].as_ptr().cast(), 0);
            card.list.SetComputeRoot32BitConstant(P_CONSTANTS, 64, 1);
            card.list.SetComputeRoot32BitConstant(P_CONSTANTS, bytes.len() as u32, C_BYTES);
            card.list.SetPipelineState(&pso);
            card.list.Dispatch(1, 1, 1);
        }
        card.run();
        let got = card.read(&words, 0, asked.len() as u64);
        for (i, ray) in rays.iter().enumerate() {
            let t = f32::from_le_bytes(std::array::from_fn(|k| got[i * 32 + k]));
            // (Of any surface only that there is one.)
            assert!(if i < 32 { (t - ray.3).abs() < 1e-3 } else { (t < 0.0) == (ray.3 < 0.0) }, "ray {i}: {t}, not {}", ray.3);
        }
        println!("{} rays off a vehicle and in it as they should be", rays.len());
    }

    /// One probe in a room with a lamp, as the rays' program finds them.
    struct AProbe {
        root: u32,
        tree: Vec<u32>,
        /// What is bound but for the rays and the tree.
        views: Vec<(u32, Vec<u32>)>,
        words: Vec<u32>,
        /// The probe's place, the lamp's, and the camera's from what the tree is about.
        x: [f32; 3],
        c: [f32; 3],
        shift: [f32; 3],
        /// The light each ray had, and its word.
        had: f32,
        one: u32,
    }
    fn a_probe_in_a_room() -> AProbe {
        let r = trees::room(7);
        let shift = [0.25f32, 0.0, 0.0];
        let mut all = r.all;
        let head = tree::header(r.root, r.world.len() as u32, r.instances as u32, [99.75, 50.0, 3.0], 24.0);
        all[..head.len()].copy_from_slice(&head);
        all.resize(all.len() + 128, 0);
        let half = |v: f32| (((v.to_bits() >> 13) - (112 << 10)) & 0x7fff) as u32;
        let at = |buffer: &mut [u32], byte: usize, v: &[f32]| v.iter().enumerate().for_each(|(k, v)| buffer[byte / 4 + k] = v.to_bits());
        // Looks along +y; the probe at the middle of the picture, 2 m off, on a surface that faces up.
        let mut camera = vec![0u32; 72];
        at(&mut camera, 8, &[0.1, 0.0]);
        at(&mut camera, 16, &[1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0]);
        at(&mut camera, 68, &[64.0, 64.0]);
        let mut globals = vec![0u32; 256];
        at(&mut globals, 944, &[100.0, 50.0, 3.0]);
        let records = [32 | 32 << 13, 2.0f32.to_bits(), 128 | 128 << 8 | 255 << 16];
        // (Half a pixel off the middle, as the pass places it.)
        let x = [2.0 * 0.5 / 32.0, 2.0, -2.0 * 0.5 / 32.0];
        let mut sky = vec![0u32; SKY_BYTES as usize / 4];
        let lists = (SKY_BYTES - 16 - traced::LISTED * 4) as usize / 4;
        sky[lists] = 1;
        let mut lamp = vec![0u32; 128];
        let c = [0.0f32, 0.5, 1.0];
        at(&mut lamp, 0, &c);
        lamp[3] = half(0.001);
        lamp[0x2c / 4] = half(0.125);
        at(&mut lamp, 0x38, &[1.0]);
        at(&mut lamp, 0x58, &[1000.0]);
        let had = 1.0f32;
        // (R9G9B9E5 of 1: 256 and the exponent 16.)
        let one = 256 | 256 << 9 | 256 << 18 | 16 << 27;
        let words: Vec<u32> = (0..64).flat_map(|i| [one, 1000f32.to_bits() + u32::from(i == 63)]).collect();
        let views = vec![
            (P_CAMERA, camera),
            (P_K_NOW, vec![1f32.to_bits(); 4]),
            (P_RECORDS, records.to_vec()),
            (P_SKY, sky),
            (P_LAMPS, lamp),
            (P_COLOURS, vec![1f32.to_bits(); 384 * 4]),
            (P_GLOBALS, globals),
        ];
        AProbe { root: r.root, tree: all, views, words, x, c, shift, had, one }
    }

    /// Only what takes a lamp's light is another program with the lamps' pictures, and without them each is the plain one.
    #[test]
    fn without_the_lamps_pictures_the_programs_are_the_plain_ones() {
        let (room, catch) = programs(false);
        assert!(room == ROOM && catch == CATCH);
        let (room, catch) = programs(true);
        assert!(room != ROOM && catch[..2] == CATCH[..2] && catch[2] != CATCH[2] && catch[3] != CATCH[3]);
        assert!(SMALL[0] != SMALL[1]);
        assert!([room, catch[2], catch[3], SMALL[0], SMALL[1]].iter().all(|c| c.is_empty() == ROOM.is_empty()));
    }

    /// On the software device: a probe's rays in a room take from a lamp with a picture what its pictures let through, in their
    /// colour; without the pictures' programs, or with means of another frame, 0.3 of it, to the bit.
    #[test]
    fn the_rays_take_what_a_lamps_picture_lets_through() {
        if SMALL[0].is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        let _one = crate::softdevice::one();
        let card = super::super::worldcache::tests::Card::software();
        let AProbe { tree: all, views, words, .. } = a_probe_in_a_room();
        let bytes = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_le_bytes()).collect() };
        const FRAME: u32 = 7;
        let (projector, emitter) = ([0.9f32, 0.6, 0.15], [1.0f32, 0.5, 1.0]);
        let psos = SMALL.map(|code| crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, code).expect("the program"));
        let (_, table) = card.pass.table(&card.device);
        let tree_at = card.buffer(&bytes(&all));
        // What the 64 rays have after it: whether the lamp has a picture, and the frame its means are stamped with.
        let run = |pso: &ID3D12PipelineState, lamps: u32, picture: bool, stamp: u32| -> Vec<u32> {
            let buffers: Vec<_> = views
                .iter()
                .map(|(at, words)| {
                    let mut words = words.clone();
                    match *at {
                        P_LAMPS => words[0x30 / 4] = u32::from(picture),
                        P_SKY => {
                            words.extend(projector.map(f32::to_bits).into_iter().chain([stamp]).chain(emitter.map(f32::to_bits)).chain([0]));
                            words.resize(((SKY_BYTES + u64::from(LAMPS_MOST) * 32) / 4) as usize, 0);
                        }
                        _ => {}
                    }
                    (*at, card.buffer(&bytes(&words)))
                })
                .collect();
            let target = card.buffer(&bytes(&words));
            // SAFETY: an open list; live buffers.
            unsafe {
                let mut views: Vec<(u32, u64)> = buffers.iter().map(|b| (b.0, b.1.GetGPUVirtualAddress())).collect();
                views.extend([(P_WORDS, target.GetGPUVirtualAddress()), (worldcache::P_TARGET, tree_at.GetGPUVirtualAddress())]);
                bind(&card.list, &card.pass, table, &views);
                let mut constants = [0u32; CONSTANTS as usize];
                (constants[0], constants[C_LAMPS as usize], constants[2], constants[3], constants[4]) = (FRAME, lamps, 64, 64, 1);
                (constants[18], constants[C_BYTES as usize]) = (1, all.len() as u32 * 4);
                card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, constants.as_ptr().cast(), 0);
                card.list.SetComputeRoot32BitConstant(P_G4, 0, G4_FILL);
                card.list.SetPipelineState(pso);
                card.list.Dispatch(1, 1, 1);
            }
            card.run();
            card.read(&target, 0, 512).chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
        };
        let [plain, own] = &psos;
        let dark = run(plain, 0, true, FRAME);
        let (flat, bare) = (run(plain, 1, true, FRAME), run(plain, 1, false, FRAME));
        assert_ne!(dark, flat);
        // As without the switch: stale means, a frame later and never measured.
        assert_eq!(run(own, 1, true, FRAME - 1), flat);
        assert_eq!(run(own, 1, true, 0), flat);
        assert_eq!(run(own, 1, false, FRAME - 1), bare);
        let light = |w: u32| [0, 9, 18].map(|s| ((w >> s) & 511) as f32 * 2f32.powi((w >> 27) as i32 - 24));
        let (with, only) = (run(own, 1, true, FRAME), run(own, 1, false, FRAME));
        let mut given = 0;
        for i in 0..64 {
            let [none, white, got, glow] = [&dark, &bare, &with, &only].map(|r| light(r[2 * i]));
            assert_eq!(with[2 * i + 1], flat[2 * i + 1], "the same surface met");
            for k in 0..3 {
                let whole = white[k] - none[k];
                if whole > 0.05 {
                    given += 1;
                }
                // (The kept word has nine bits a colour, of the brightest's exponent.)
                let room = 0.01 * (white[k] + white[0]) + 0.002;
                assert!((got[k] - none[k] - whole * projector[k] * emitter[k]).abs() < room, "ray {i}, colour {k}: {got:?} of {white:?} over {none:?}");
                assert!((glow[k] - none[k] - whole * emitter[k]).abs() < room, "ray {i}, colour {k}: {glow:?} of {white:?} over {none:?}");
            }
        }
        assert!(given > 30, "{given}");
    }

    /// On the software device: a probe's rays in a room meet what the processor's walk meets, through leaves of two triangles with an
    /// edge in common too, and while the tree is whole to a few metres only, those that go farther keep the light and the distance
    /// they had.
    #[test]
    fn rays_end_where_the_tree_is_not_whole() {
        let _one = crate::softdevice::one();
        if SMALL[0].is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        let card = super::super::worldcache::tests::Card::software();
        let AProbe { tree: all, views, words, x, shift, .. } = a_probe_in_a_room();
        let bytes = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_le_bytes()).collect() };
        let pso = crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, SMALL[0]).expect("the program");
        let (_, table) = card.pass.table(&card.device);
        let buffers: Vec<_> = views.iter().map(|(at, words)| (*at, card.buffer(&bytes(words)))).collect();
        let run = |whole: f32| -> Vec<u32> {
            let mut all = all.clone();
            all[tree::WHOLE] = whole.to_bits();
            let (target, tree_at) = (card.buffer(&bytes(&words)), card.buffer(&bytes(&all)));
            // SAFETY: an open list; live buffers.
            unsafe {
                let mut views: Vec<(u32, u64)> = buffers.iter().map(|b| (b.0, b.1.GetGPUVirtualAddress())).collect();
                views.extend([(P_WORDS, target.GetGPUVirtualAddress()), (worldcache::P_TARGET, tree_at.GetGPUVirtualAddress())]);
                bind(&card.list, &card.pass, table, &views);
                let mut constants = [0u32; CONSTANTS as usize];
                (constants[2], constants[3], constants[4]) = (64, 64, 1);
                (constants[18], constants[C_BYTES as usize]) = (1, all.len() as u32 * 4);
                card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, constants.as_ptr().cast(), 0);
                card.list.SetComputeRoot32BitConstant(P_G4, 0, G4_FILL);
                card.list.SetPipelineState(&pso);
                card.list.Dispatch(1, 1, 1);
            }
            card.run();
            card.read(&target, 0, 512).chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
        };
        let whole = run(24.0);
        assert!((0..63).all(|i| f32::from_bits(whole[2 * i + 1]) < 12.0), "a room is closed");
        // The probe is two metres from the camera: what lies past 3 m of it is met or not by where the hit is.
        let part = run(3.0);
        let from = x.iter().zip(shift).map(|(a, b)| a + b).collect::<Vec<_>>();
        let far = trees::dot([from[0], from[1], from[2]], [from[0], from[1], from[2]]).sqrt();
        let (mut met, mut ended) = (0, 0);
        for i in 0..64 {
            let t = f32::from_bits(whole[2 * i + 1]);
            if part[2 * i..2 * i + 2] == words[2 * i..2 * i + 2] {
                ended += 1;
                assert!(i == 63 || t > 3.0 - far - 0.1, "ray {i} ends at {t} though all of it is whole");
            } else {
                met += 1;
                assert_eq!(part[2 * i..2 * i + 2], whole[2 * i..2 * i + 2]);
                assert!(t < 3.0 + far + 0.1, "ray {i} meets something {t} m off");
            }
        }
        assert!(met > 5 && ended > 5, "{met} met, {ended} ended");
        // Not whole even where the probe is: none is walked.
        assert_eq!(run(1.0), words);
    }

    /// The title's light, before and behind the title's own program: a room's rays are written as it reads them, with the place, the
    /// surface and the room's number of what the processor's search meets, none through a wall; one that ends where the tree is not
    /// whole is said to have no answer; and each ray's light is taken from its own texel, dark for one that met nothing.
    #[test]
    fn the_title_is_told_what_each_ray_meets() {
        let _one = crate::softdevice::one();
        static SMALL: [&[u8]; 2] = [include_bytes!(concat!(env!("OUT_DIR"), "/title_walk_small.dxil")), include_bytes!(concat!(env!("OUT_DIR"), "/title_take_small.dxil"))];
        if SMALL[0].is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        each_ray_is_told(super::super::worldcache::tests::Card::software(), SMALL, false);
    }
    /// The same for a probe on a person: whoever stands about it is not there for its rays, and nobody else is left out.
    #[test]
    fn a_person_does_not_stand_in_its_own_light() {
        let _one = crate::softdevice::one();
        static SMALL: [&[u8]; 2] = [include_bytes!(concat!(env!("OUT_DIR"), "/title_walk_small.dxil")), include_bytes!(concat!(env!("OUT_DIR"), "/title_take_small.dxil"))];
        if SMALL[0].is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        each_ray_is_told(super::super::worldcache::tests::Card::software(), SMALL, true);
    }
    /// The same on the card, by the programs of play.
    #[test]
    #[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored the_card_tells_the_title"]
    fn the_card_tells_the_title_what_each_ray_meets() {
        static CODE: [&[u8]; 2] = [include_bytes!(concat!(env!("OUT_DIR"), "/title_walk.dxil")), include_bytes!(concat!(env!("OUT_DIR"), "/title_take.dxil"))];
        each_ray_is_told(super::super::worldcache::tests::Card::new(), CODE, false);
        each_ray_is_told(super::super::worldcache::tests::Card::new(), CODE, true);
    }
    /// More probes in the trace's list than the title's light has room for: as many as there is, and nothing behind the records' end.
    #[test]
    fn a_long_list_ends_where_the_room_for_it_does() {
        let _one = crate::softdevice::one();
        static SMALL: [&[u8]; 2] = [include_bytes!(concat!(env!("OUT_DIR"), "/title_walk_small.dxil")), include_bytes!(concat!(env!("OUT_DIR"), "/title_take_small.dxil"))];
        if SMALL[0].is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        a_long_list(super::super::worldcache::tests::Card::software(), SMALL);
    }
    /// The same on the card, by the programs of play.
    #[test]
    #[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored the_cards_long_list"]
    fn the_cards_long_list_ends_where_the_room_for_it_does() {
        static CODE: [&[u8]; 2] = [include_bytes!(concat!(env!("OUT_DIR"), "/title_walk.dxil")), include_bytes!(concat!(env!("OUT_DIR"), "/title_take.dxil"))];
        a_long_list(super::super::worldcache::tests::Card::new(), CODE);
    }
    fn a_long_list(card: super::super::worldcache::tests::Card, code: [&[u8]; 2]) {
        const ASKED: u32 = crate::swrttitle::PROBES + 952;
        let AProbe { tree: all, mut views, words, .. } = a_probe_in_a_room();
        let bytes = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_le_bytes()).collect() };
        // (The list names the one probe there is, over and over.)
        let sky = &mut views.iter_mut().find(|v| v.0 == P_SKY).expect("bound").1;
        sky.resize(SKY_BYTES as usize / 4, 0);
        sky[(SKY_BYTES - 16 - traced::LISTED * 4) as usize / 4] = ASKED;
        let (cpu, table) = card.pass.table(&card.device);
        let stencil = card.texture(64, 64, DXGI_FORMAT_R32G32_UINT, 8, &bytes(&[0, 8].repeat(64 * 64)), false);
        // SAFETY: a slot of the pass's heap; a live texture.
        unsafe { card.device.CreateShaderResourceView(&stencil, Some(&srv(DXGI_FORMAT_R32G32_UINT, 0)), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + card.pass.step as usize }) };
        let buffers: Vec<_> = views.iter().map(|(at, words)| (*at, card.buffer(&bytes(words)))).collect();
        let mut hits = vec![0u8; title::BYTES as usize];
        hits.resize(hits.len() + 16384, 0xAB);
        let (hits, target, tree_at) = (card.buffer(&hits), card.buffer(&bytes(&words)), card.buffer(&bytes(&all)));
        for code in code {
            let pso = crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, code).expect("the program");
            // SAFETY: an open list; live buffers.
            unsafe {
                let mut views: Vec<(u32, u64)> = buffers.iter().map(|b| (b.0, b.1.GetGPUVirtualAddress())).collect();
                views.extend([(P_WORDS, target.GetGPUVirtualAddress()), (worldcache::P_TARGET, tree_at.GetGPUVirtualAddress()), (P_MEANS, hits.GetGPUVirtualAddress())]);
                bind(&card.list, &card.pass, table, &views);
                let mut constants = [0u32; CONSTANTS as usize];
                (constants[2], constants[3], constants[4]) = (64, 64, 1);
                (constants[18], constants[C_BYTES as usize]) = (1, all.len() as u32 * 4);
                (constants[7], constants[12]) = (1, 8);
                card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, constants.as_ptr().cast(), 0);
                card.list.SetComputeRoot32BitConstant(P_G4, 0, G4_FILL);
                card.list.SetPipelineState(&pso);
                card.list.Dispatch(ASKED, 1, 1);
            }
            card.run();
        }
        let now: Vec<u32> = card.read(&hits, title::COUNTS_AT, title::COUNTS * 4).chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        assert_eq!((now[0], now[4], now[24]), (crate::swrttitle::PROBES * 64, crate::swrttitle::PROBES, ASKED), "as many as there is room for, of those asked");
        assert!(card.read(&hits, title::BYTES, 16384).iter().all(|&b| b == 0xAB), "written behind the end");
    }
    /// Every probe's own rays (`swrt_every.hlsli`), 5 probes in rooms and 30 outside: whatever stood there before does not show, light that is the same
    /// on every ray comes out the same on all 64 parts of every probe, also where half the rays have no answer, and rooms' probes share no tile
    /// with the others.
    #[test]
    fn every_probe_has_the_light_of_its_own_rays() {
        every_probe_of(30, &[4, 8, 16, 32, 64], 0);
    }
    /// More tiles than there is room for go in turns: the second has the probes the first had no room for, and those alone.
    #[test]
    fn what_there_is_no_room_for_comes_in_the_next_turn() {
        every_probe_of(2100, &[64], 1);
    }
    fn every_probe_of(others: u32, asked: &[u32], turn: u32) {
        let _one = crate::softdevice::one();
        static SMwhole: [&[u8]; 4] = [include_bytes!(concat!(env!("OUT_DIR"), "/every_args.dxil")), include_bytes!(concat!(env!("OUT_DIR"), "/every_walk_small.dxil")), include_bytes!(concat!(env!("OUT_DIR"), "/every_take_small.dxil")), include_bytes!(concat!(env!("OUT_DIR"), "/every_keep_small.dxil"))];
        if SMwhole[0].is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        const ROOMS: u32 = 5;
        // (Two more that stand nowhere, in no list.)
        let whole = ROOMS + others + 2;
        // (At 64 rays a tile is a probe's.)
        let before = turn * crate::swrttitle::PROBES;
        const LIGHT: f32 = 1.5;
        const HAD: u32 = 0x7fff_ffff;
        let card = super::super::worldcache::tests::Card::software();
        let AProbe { tree: all, mut views, .. } = a_probe_in_a_room();
        let bytes = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_le_bytes()).collect() };
        let words_of = |b: Vec<u8>| -> Vec<u32> { b.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect() };
        let one = views.iter().find(|v| v.0 == P_RECORDS).expect("bound").1[..3].to_vec();
        for (at, words) in &mut views {
            match *at {
                P_RECORDS => *words = (0..whole).flat_map(|p| [one[0], if p < ROOMS + others { one[1] } else { (-1f32).to_bits() }, one[2]]).collect(),
                P_K_NOW => *words = [1f32.to_bits(); 4].to_vec(),
                P_SKY => {
                    words.resize(SKY_BYTES as usize / 4, 0);
                    let lists = (SKY_BYTES - 16 - traced::LISTED * 4) as usize / 4;
                    (words[lists], words[lists + 1], words[lists + 2]) = (ROOMS, 0, others);
                    (0..ROOMS).for_each(|i| words[lists + 4 + i as usize] = i);
                    (0..others).for_each(|i| words[lists + 4 + (whole - 1 - i) as usize] = ROOMS + i);
                }
                _ => {}
            }
        }
        let (cpu, table) = card.pass.table(&card.device);
        let stencil = card.texture(64, 64, DXGI_FORMAT_R32G32_UINT, 8, &vec![0u8; 64 * 64 * 8], false);
        // SAFETY: a slot of the pass's heap; a live texture.
        unsafe { card.device.CreateShaderResourceView(&stencil, Some(&srv(DXGI_FORMAT_R32G32_UINT, 0)), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + card.pass.step as usize }) };
        let made = SMwhole.map(|code| crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, code).expect("the program"));
        let (args, flags, tree_at) = (card.buffer(&[0u8; 256]), card.buffer(&vec![0u8; whole as usize * 4]), card.buffer(&bytes(&all)));
        let buffers: Vec<_> = views.iter().map(|(at, words)| (*at, card.buffer(&bytes(words)))).collect();
        for &rays in asked {
            for half in [false, true] {
                let hits = card.buffer(&vec![0xABu8; title::BYTES as usize]);
                let words = card.buffer(&bytes(&vec![HAD; whole as usize * 128]));
                let run = |k: usize, groups: u32| {
                    // SAFETY: an open list; live buffers.
                    unsafe {
                        let mut views: Vec<(u32, u64)> = buffers.iter().map(|b| (b.0, b.1.GetGPUVirtualAddress())).collect();
                        views.extend([(P_WORDS, if k == 0 { &args } else { &words }.GetGPUVirtualAddress()), (worldcache::P_TARGET, tree_at.GetGPUVirtualAddress()), (P_MEANS, hits.GetGPUVirtualAddress()), (P_FLAGS, flags.GetGPUVirtualAddress())]);
                        bind(&card.list, &card.pass, table, &views);
                        let mut c = [0u32; CONSTANTS as usize];
                        (c[0], c[C_LAMPS as usize], c[2], c[3], c[4], c[7], c[8], c[12]) = (rays, crate::swrtevery::told(rays, false, turn), 64, 64, whole, 1, STEPS, 8);
                        (c[18], c[C_BYTES as usize]) = (1, all.len() as u32 * 4);
                        card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, c.as_ptr().cast(), 0);
                        card.list.SetComputeRoot32BitConstant(P_G4, 0, G4_FILL);
                        card.list.SetPipelineState(&made[k]);
                        card.list.Dispatch(groups, 1, 1);
                    }
                    card.run();
                };
                run(0, 1);
                let tiles = words_of(card.read(&args, 0, 12));
                let inside = (ROOMS * rays).div_ceil(64).saturating_sub(before);
                assert_eq!(tiles, [(ROOMS * rays).div_ceil(64) + (others * rays).div_ceil(64) - before, 1, 1], "{rays} rays");
                run(1, tiles[0]);
                let mut h = words_of(card.read(&hits, 0, u64::from(tiles[0]) * 64 * 48));
                let (mut met, mut nobody) = (0, 0);
                for (i, r) in h.chunks_exact_mut(12).enumerate() {
                    let outside = i as u32 / 64 >= inside;
                    match r[9] {
                        0 => nobody += 1,
                        // (Lit as by a world probe: the title's own program is not here.)
                        c @ (1 | 5) => {
                            assert_eq!(c == 5, outside, "a tile is of one kind");
                            met += 1;
                            r[..3].fill(LIGHT.to_bits());
                            r[9] = if half && i % 2 == 0 { if outside { 8 } else { 3 } } else { c.max(3) + if c == 1 { 1 } else { 2 } };
                            r[10] = 2f32.to_bits();
                        }
                        c => panic!("a room is closed: {c}"),
                    }
                }
                assert_eq!((met, met + nobody), ((ROOMS + others - before) * rays, tiles[0] * 64), "{rays} rays a probe and none twice");
                let list = words_of(card.read(&hits, title::LIST_AT, u64::from(tiles[0]) * 8));
                assert!(list.chunks_exact(2).enumerate().all(|(t, l)| *l == [if (t as u32) < inside { 1 << 17 } else { 0 }, t as u32]));
                let up = card.input(&bytes(&h));
                // SAFETY: an open list; live buffers.
                unsafe { card.list.CopyBufferRegion(&hits, 0, &up, 0, u64::from(tiles[0]) * 64 * 48) };
                card.run();
                run(2, tiles[0]);
                let got = words_of(card.read(&words, 0, u64::from(whole) * 512));
                for (p, w) in got.chunks_exact(128).enumerate() {
                    for (e, w) in w.chunks_exact(2).enumerate() {
                        if p as u32 >= ROOMS + others || (p as u32) < before {
                            assert_eq!(w, [HAD, HAD], "no probe there");
                            continue;
                        }
                        let light = (w[0] & 511) as f32 * 2f32.powi((w[0] >> 27) as i32 - 24);
                        assert!((light - LIGHT).abs() < 0.01, "{rays} rays, half {half}, probe {p}, part {e}: {light}");
                    }
                }
                // And as they are kept for the title's filter: a ray a place, those without an answer marked so, nothing left behind them.
                run(3, tiles[0]);
                let got = words_of(card.read(&words, 0, u64::from(whole) * 512));
                let mut answered = 0;
                for (p, w) in got.chunks_exact(128).enumerate().filter(|(p, _)| (before..ROOMS + others).contains(&(*p as u32))) {
                    for (e, w) in w.chunks_exact(2).enumerate() {
                        let has = w[1] & 0x7fff != 0;
                        assert!(if has { (e as u32) < rays && w[1] & 0xffff == 0x4000 } else { *w == [0, 0] }, "{rays} rays, probe {p}, place {e}: {w:x?}");
                        answered += u32::from(has);
                    }
                }
                assert_eq!(answered, if half { met / 2 } else { met }, "{rays} rays, half {half}");
            }
        }
    }
    fn each_ray_is_told(card: super::super::worldcache::tests::Card, code: [&[u8]; 2], on_a_person: bool) {
        let AProbe { tree: all, views, words, x, shift, .. } = a_probe_in_a_room();
        let world = trees::room(7).world;
        let shell = world.len() - 39 * 600;
        // The instances (every other one a person) by their number: the way into each.
        let mut ways = [None; 40];
        let mut nodes = vec![all[0]];
        while let Some(n) = nodes.pop() {
            let at = (n >> 3) as usize * 4;
            match n & 7 {
                5 => nodes.extend(all[at..at + 4].iter().filter(|&&c| c != 0)),
                6 => ways[(all[at + 13] & ((1 << tree::MASK_AT) - 1)) as usize] = Some((std::array::from_fn::<f32, 12, _>(|k| f32::from_bits(all[at + k])), all[at + 13] & tree::PERSON != 0)),
                _ => {}
            }
        }
        let stands_about = |i: usize, o: [f32; 3]| -> bool {
            let (m, person) = ways[i].expect("each instance is in the tree");
            let p: [f32; 3] = std::array::from_fn(|k| m[4 * k] * o[0] + m[4 * k + 1] * o[1] + m[4 * k + 2] * o[2] + m[4 * k + 3]);
            person && p[0] * p[0] + p[1] * p[1] < 0.64 && p[2].abs() < 1.4
        };
        // What the picture says of the probe's place: in a room, and on what moves or not.
        let stencil: Vec<u32> = (0..64 * 64).flat_map(|_| [0u32, 8 | u32::from(on_a_person)]).collect();
        let bytes = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_le_bytes()).collect() };
        let words_of = |b: Vec<u8>| -> Vec<u32> { b.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect() };
        let [walk, take] = code.map(|code| crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, code).expect("the program"));
        let (cpu, table) = card.pass.table(&card.device);
        let stencil = card.texture(64, 64, DXGI_FORMAT_R32G32_UINT, 8, &bytes(&stencil), false);
        // SAFETY: a slot of the pass's heap; a live texture.
        unsafe { card.device.CreateShaderResourceView(&stencil, Some(&srv(DXGI_FORMAT_R32G32_UINT, 0)), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + card.pass.step as usize }) };
        let mut views = views;
        // The exposure's words apart: the light is taken by the second and third.
        views.iter_mut().find(|v| v.0 == P_K_NOW).expect("bound").1 = [1.0f32, 0.5, 8.0, 1.0].map(f32::to_bits).to_vec();
        let buffers: Vec<_> = views.iter().map(|(at, words)| (*at, card.buffer(&bytes(words)))).collect();
        // A picture of light with another value in each texel of the first tile: powers of two by column, sixteenths more by row.
        let light = title::light(&card.device).expect("a texture");
        let value = |x: u32, y: u32| 2f32.powi(x as i32 - 5) * (1.0 + y as f32 / 16.0);
        let small = |v: f32, bits: u32| (v.to_bits() >> (23 - bits)) - (112 << bits);
        let texels: Vec<u32> = (0..10u32)
            .flat_map(|y| (0..64u32).map(move |x| if x < 10 { value(x, y) } else { 0.0 }))
            .map(|v| if v == 0.0 { 0 } else { small(v, 6) | small(v, 6) << 11 | small(v, 5) << 22 })
            .collect();
        let picture = card.buffer(&bytes(&texels));
        // SAFETY: an open list; live resources; a slot of the pass's heap.
        unsafe {
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(Some(light.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let footprint = D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R11G11B10_FLOAT, Width: 64, Height: 10, Depth: 1, RowPitch: 256 };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(Some(picture.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT { Offset: 0, Footprint: footprint } },
            };
            card.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            drop(std::mem::ManuallyDrop::into_inner(to.pResource));
            drop(std::mem::ManuallyDrop::into_inner(from.pResource));
            let at = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + (11 * card.pass.step) as usize };
            card.device.CreateShaderResourceView(&light, Some(&srv(DXGI_FORMAT_R11G11B10_FLOAT, 0)), at);
        }
        card.run();
        let hits = card.buffer(&vec![0u8; title::BYTES as usize]);
        let target = card.buffer(&bytes(&words));
        // One ray as the pass between the two leaves it where a world probe answered.
        const WORLD: usize = 5;
        let far = [0.25f32, 0.5, 1.0, 0.0, 0.0, 1.0, 10000.0, 0.0, 0.0, 0.0, 3.464, 0.0];
        let mut far = far.map(f32::to_bits).to_vec();
        far[9] = 4;
        let far = card.buffer(&bytes(&far));
        let mut counted = [0u32; title::COUNTS as usize];
        for whole in [24.0f32, 3.0] {
            let mut all = all.clone();
            all[tree::WHOLE] = whole.to_bits();
            let tree_at = card.buffer(&bytes(&all));
            for (k, pso) in [&walk, &take].into_iter().enumerate() {
                // SAFETY: an open list; live buffers.
                unsafe {
                    let mut views: Vec<(u32, u64)> = buffers.iter().map(|b| (b.0, b.1.GetGPUVirtualAddress())).collect();
                    views.extend([(P_WORDS, target.GetGPUVirtualAddress()), (worldcache::P_TARGET, tree_at.GetGPUVirtualAddress()), (P_MEANS, hits.GetGPUVirtualAddress())]);
                    bind(&card.list, &card.pass, table, &views);
                    let mut constants = [0u32; CONSTANTS as usize];
                    (constants[2], constants[3], constants[4]) = (64, 64, 1);
                    (constants[18], constants[C_BYTES as usize]) = (1, all.len() as u32 * 4);
                    (constants[7], constants[12]) = (1, 8);
                    card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, constants.as_ptr().cast(), 0);
                    card.list.SetComputeRoot32BitConstant(P_G4, 0, G4_FILL);
                    card.list.SetPipelineState(pso);
                    card.list.Dispatch(1, 1, 1);
                }
                card.run();
                if k == 0 {
                    // SAFETY: an open list; live buffers, the ranges inside them.
                    unsafe { card.list.CopyBufferRegion(&hits, WORLD as u64 * 48, &far, 0, 48) };
                    card.run();
                }
            }
            let records = words_of(card.read(&hits, 0, 64 * 48));
            let took = words_of(card.read(&target, 0, 512));
            {
                let e = took[2 * WORLD];
                let light: [f32; 3] = std::array::from_fn(|k| (e >> (9 * k) & 511) as f32 * 2f32.powi((e >> 27) as i32 - 24));
                assert!(light.iter().zip([1.0, 2.0, 4.0]).all(|(a, b): (&f32, f32)| (a / b - 1.0).abs() < 0.02), "the world probe's light, in the scene's units: {light:?}");
                assert!((f32::from_bits(took[2 * WORLD + 1]) - 3.464).abs() < 1e-3, "at the title's length");
            }
            let (mut met, mut ended, mut furniture) = (0, 0, 0);
            for i in (0..64usize).filter(|&i| i != WORLD) {
                let r = &records[i * 12..][..12];
                let f = |k: usize| f32::from_bits(r[k]);
                let (start, dir, t) = ([f(0), f(1), f(2)], [f(3), f(4), f(5)], f(6));
                let off: [f32; 3] = std::array::from_fn(|k| start[k] - x[k]);
                assert!((trees::dot(off, off).sqrt() - 0.028).abs() < 0.001, "ray {i} starts at the probe, seen from the camera: {start:?}");
                assert!((trees::dot(dir, dir) - 1.0).abs() < 1e-3);
                let o: [f32; 3] = std::array::from_fn(|k| start[k] + shift[k]);
                let left_out: Vec<bool> = (0..40).map(|k| stands_about(k, o)).collect();
                assert!(left_out.contains(&true) && ways.iter().flatten().filter(|w| w.1).count() == 20, "somebody stands about the probe");
                let mut near = (f32::MAX, 0, [0.0f32; 3]);
                for (k, tri) in world.iter().enumerate() {
                    if on_a_person && k >= shell && left_out[1 + (k - shell) / 600] {
                        continue;
                    }
                    let e = |j: usize| -> [f32; 3] { std::array::from_fn(|c| tri[j][c] - tri[0][c]) };
                    let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
                    let (a, b) = (e(1), e(2));
                    let p = cross(dir, b);
                    let d = trees::dot(a, p);
                    if d.abs() < 1e-12 {
                        continue;
                    }
                    let s: [f32; 3] = std::array::from_fn(|c| o[c] - tri[0][c]);
                    let q = cross(s, a);
                    let (u, v, t) = (trees::dot(s, p) / d, trees::dot(dir, q) / d, trees::dot(b, q) / d);
                    if u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 1e-4 && t < near.0 {
                        near = (t, k, cross(a, b));
                    }
                }
                let answer = r[9];
                // (The camera looks along +y.)
                let way = t + (start[1] + dir[1] * t).max(0.0);
                assert!(answer != 1 || (f(10) - way).abs() < 0.01, "ray {i}: the light's way {} of {way}", f(10));
                let bounce = ((t - 0.5) * 4.0).clamp(0.0, 1.0);
                assert!(answer != 1 || (f(11) * f(11) - bounce).abs() < 1e-3, "ray {i}: the cache's share {} of {bounce} at {t}", f(11));
                if answer == 1 {
                    met += 1;
                    assert!((t - near.0).abs() < 0.002 + 0.002 * t, "ray {i}: {t}, the processor {}", near.0);
                    let instance = if near.1 < shell { 0 } else { 1 + (near.1 - shell) as u32 / 600 };
                    furniture += u32::from(instance > 0);
                    assert_eq!((r[8] & 63) | (r[8] >> 8) << 6, 100 + instance, "ray {i}: the room's number of what it meets");
                    assert_eq!(r[7] >> 16, 0x8000 | 10 << 10 | 12 << 5 | 14, "ray {i}: a surface of no known colour");
                    // The normal as the title unfolds it, on the side the ray comes from.
                    let part = |b: u32| ((r[7] >> b & 31) as f32 + 0.5 - 16.0) / 15.5;
                    let (a, b) = (part(11), part(6));
                    let c = 1.0 - a.abs() - b.abs();
                    let under = (-c).max(0.0);
                    let n = [a - under.copysign(a), b - under.copysign(b), c];
                    let length = |v: [f32; 3]| trees::dot(v, v).sqrt();
                    let surface = near.2.map(|v| v / length(near.2) * -trees::dot(near.2, dir).signum());
                    assert!(trees::dot(n, surface) / length(n) > 0.98, "ray {i}: the surface's normal, on the ray's side: {n:?}, {surface:?}");
                    // (None past what the pieces have room for.)
                    let (e, texel) = (took[2 * i], (value(1 + i as u32 % 8, 1 + i as u32 / 8) * 4.0).min(2000.0 / 64.0));
                    let red = (e & 511) as f32 * 2f32.powi((e >> 27) as i32 - 24);
                    assert!((red / texel - 1.0).abs() < 0.03, "ray {i}: its own texel's light {texel}: {red}");
                    assert!((f32::from_bits(took[2 * i + 1]) - t).abs() < 1e-3);
                } else {
                    ended += 1;
                    assert_eq!((answer, t, r[7]), (3, 10000.0, 0), "ray {i} ends where the tree does");
                    assert_eq!((took[2 * i] & 0x07ff_ffff, f32::from_bits(took[2 * i + 1])), (0, 1000.0), "ray {i} is dark");
                }
            }
            println!("whole to {whole} m: {met} met, {furniture} of them furniture, {ended} without an answer");
            assert!(if whole > 20.0 { met == 63 && furniture > 3 } else { met > 5 && ended > 5 });
            assert_eq!(words_of(card.read(&hits, title::LIST_AT, 8)), [1 << 17, 0], "the title's list: inside, the first tile");
            let now = words_of(card.read(&hits, title::COUNTS_AT, title::COUNTS * 4));
            let since: Vec<u32> = now.iter().zip(counted).map(|(a, b)| a - b).collect();
            // (The walk counts the ray that the world probe took over by what it met itself.)
            assert_eq!((since[0], since[1] + since[3], since[2], since[4], since[5], since[7]), (64, 64, 0, 1, 0, 0));
            assert!(since[1] - met <= 1 && since[3] - ended <= 1, "{since:?}");
            assert_eq!((since[6], since[19], since[22]), (met, 1, 0), "lit by the title, by a world probe, dark");
            counted.copy_from_slice(&now);
        }
    }

    /// One probe in a room of 8 x 10 x 3 m whose rays all reached nothing: each takes the distance of the surface it meets
    /// and a grey surface's light, over what it had, with one lamp where no wall is between. The camera is not where the
    /// tree is about.
    #[test]
    #[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored a_rooms_rays"]
    fn a_rooms_rays_take_the_light_of_what_they_meet() {
        let card = super::super::worldcache::tests::Card::new();
        let AProbe { root, tree: all, views, words, x, c, shift, had, one } = a_probe_in_a_room();
        let bytes = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_le_bytes()).collect() };
        let mut buffers: Vec<_> = views.iter().map(|(at, words)| (*at, card.buffer(&bytes(words)))).collect();
        buffers.extend([(P_WORDS, card.buffer(&bytes(&words))), (worldcache::P_TARGET, card.buffer(&bytes(&all)))]);
        // (The software device has no waves of 32.)
        let room = if std::env::var("LARP_BENCH_WARP").is_ok_and(|v| v == "1") { SMALL[0] } else { ROOM };
        let pso = crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, room).expect("the program");
        let (_, table) = card.pass.table(&card.device);
        let run = |lamps: u32, fill: u32| -> Vec<u32> {
            let target = card.buffer(&bytes(&words));
            // SAFETY: an open list; live buffers.
            unsafe {
                let views: Vec<(u32, u64)> = buffers.iter().map(|b| (b.0, if b.0 == P_WORDS { target.GetGPUVirtualAddress() } else { b.1.GetGPUVirtualAddress() })).collect();
                bind(&card.list, &card.pass, table, &views);
                let mut constants = [0u32; CONSTANTS as usize];
                (constants[C_LAMPS as usize], constants[2], constants[3], constants[4]) = (lamps, 64, 64, 1);
                (constants[18], constants[C_BYTES as usize]) = (1, all.len() as u32 * 4);
                card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, constants.as_ptr().cast(), 0);
                card.list.SetComputeRoot32BitConstant(P_G4, fill, G4_FILL);
                card.list.SetPipelineState(&pso);
                card.list.Dispatch(1, 1, 1);
            }
            card.run();
            card.read(&target, 0, 512).chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
        };
        let light = |w: u32| (w & 511) as f32 * 2f32.powi((w >> 27) as i32 - 24);
        let (dark, lit) = (run(0, 0), run(1, 0));
        let add = |a: [f32; 3], b: [f32; 3], s: f32| -> [f32; 3] { std::array::from_fn(|k| a[k] + b[k] * s) };
        // The normal as its bytes hold it: a hair off straight up.
        let n = [128.0f32 / 127.5 - 1.0, 128.0 / 127.5 - 1.0, 1.0];
        let n = n.map(|v| v / trees::dot(n, n).sqrt());
        let (mut shaded, mut given, mut through, mut dark_though_clear, mut off) = (0, 0, 0, 0, Vec::new());
        for i in 0..64 {
            let (u, v) = ((i % 8) as f32, (i / 8) as f32);
            if i == 63 {
                assert_eq!((dark[126], dark[127]), (one, words[127]), "a ray with an answer is left alone");
                continue;
            }
            let (px, py) = ((u + 0.5) / 4.0 - 1.0, (v + 0.5) / 4.0 - 1.0);
            let (a, b) = ((px + py) / 2.0, (px - py) / 2.0);
            let d = 1.0 - a.abs() - b.abs();
            let q = 1.0 - d.abs();
            let f = std::f32::consts::FRAC_PI_4 * ((b.abs() - a.abs()) / q + 1.0);
            let k = q * (2.0 - q * q).sqrt();
            // The texel's direction about the normal, as the shader's `texel_direction_at`.
            let local = [a.signum() * f.cos() * k, b.signum() * f.sin() * k, 1.0 - q * q];
            let w = 1.0 / (1.0 + n[2]);
            let (tx, bx) = ([n[0] * n[0] * w - 1.0, n[0] * n[1] * w, n[0]], [n[0] * n[1] * w, n[1] * n[1] * w - 1.0, n[1]]);
            let dir = add(add(add([0.0; 3], tx, local[0]), bx, local[1]), n, local[2]);
            let o = add(add(x, n, 0.028), shift, 1.0);
            let t = trees::walk(&all, root, o, dir, 24.0).expect("a room is closed");
            let got = f32::from_bits(dark[2 * i + 1]);
            if (got - t).abs() > 0.02 + 0.02 * t {
                off.push((i, got, t));
                continue;
            }
            assert!((light(dark[2 * i]) - 0.3 * had).abs() < 0.004, "{i}: {}", light(dark[2 * i]));
            let hit = add(o, dir, t - 0.02);
            let to = add(add(c, shift, 1.0), hit, -1.0);
            let far = trees::dot(to, to).sqrt();
            let clear = trees::walk(&all, root, hit, to.map(|v| v / far), far - 0.35).is_none();
            let more = light(lit[2 * i]) - 0.3 * had;
            // At most as a surface that faces the lamp.
            let most = 0.3 * 0.2766 * 1000.0 * 0.125 * 0.125 / (far * far);
            if more > 0.004 {
                given += 1;
                through += u32::from(!clear);
                assert!(more < 1.1 * most, "{i}: {more} of {most}");
            } else {
                shaded += 1;
                dark_though_clear += u32::from(clear);
            }
        }
        println!(
            "{given} rays with the lamp's light ({through} where the processor sees something between), {shaded} without \
             ({dark_though_clear} with nothing between: surfaces that face away), other distances: {off:?}"
        );
        // (The heaps are loose triangles a few centimetres apart: from a hair beside the same place the way can be another.)
        assert!(off.len() <= 1 && given > 10 && shaded > 2 && through * 5 <= given);
    }

    /// A probe of the near street by night: half its rays end in a world probe, the others go all the way and keep the trace's light. (Those
    /// that stop where the tree is not whole have no answer: the pieces take the others' light alone, and nothing of a look with few.) Its
    /// pieces come in as they are lit, both sizes where both are read; the light fades out from 12 m to 16; by day and past that the
    /// trace's stands, and the trace's own list is not touched.
    #[test]
    fn the_near_street_goes_over_to_its_pieces() {
        let _one = crate::softdevice::one();
        static STREET: [&[u8]; 6] = [
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_pick_street.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_list_street.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/title_take_street_small.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_add_street.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_settle_street.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_read_street.dxil")),
        ];
        if STREET[0].is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        let card = super::super::worldcache::tests::Card::software();
        let bytes = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_le_bytes()).collect() };
        let at = |buffer: &mut [u32], byte: usize, v: &[f32]| v.iter().enumerate().for_each(|(k, v)| buffer[byte / 4 + k] = v.to_bits());
        let made = STREET.map(|code| crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, code).expect("the program"));
        let mut camera = vec![0u32; 72];
        at(&mut camera, 8, &[0.1, 0.0]);
        at(&mut camera, 16, &[1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0]);
        at(&mut camera, 68, &[64.0, 64.0]);
        let mut globals = vec![0u32; 256];
        at(&mut globals, 944, &[100.1, 50.1, 3.1]);
        let (cpu, table) = card.pass.table(&card.device);
        // (Outdoors: no bit of a room.)
        let stencil = card.texture(64, 64, DXGI_FORMAT_R32G32_UINT, 8, &vec![0u8; 64 * 64 * 8], false);
        let light = title::light(&card.device).expect("a texture");
        // SAFETY: slots of the pass's heap; live textures.
        unsafe {
            card.device.CreateShaderResourceView(&stencil, Some(&srv(DXGI_FORMAT_R32G32_UINT, 0)), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + card.pass.step as usize });
            card.device.CreateShaderResourceView(&light, Some(&srv(DXGI_FORMAT_R11G11B10_FLOAT, 0)), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + (11 * card.pass.step) as usize });
        }
        let e5 = |v: f32| -> u32 { (v * 64.0) as u32 * (1 | 1 << 9 | 1 << 18) | 18 << 27 };
        let of = |w: u32| (w & 511) as f32 * 2f32.powi((w >> 27) as i32 - 24);
        let answers = |of: &dyn Fn(usize) -> u32| -> Vec<u32> {
            let mut hits = vec![0u32; title::BYTES as usize / 4];
            for i in 0..64 {
                at(&mut hits, i * 48, &[6.0, 6.0, 6.0]);
                hits[i * 12 + 9] = of(i);
                hits[i * 12 + 10] = 3.464f32.to_bits();
            }
            hits
        };
        let hits = std::cell::RefCell::new(answers(&|i| if (i % 8 + i / 8) % 2 == 0 { 7 } else { 6 }));
        let lists = (SKY_BYTES - 16 - traced::LISTED * 4) as usize / 4;
        // The probe's light after each of twelve frames, `z` metres off, the camera moving at `speed` metres a second.
        let at_speed = |z: f32, night: f32, speed: f32| -> Vec<f32> {
            let mut sky = vec![0u32; SKY_BYTES as usize / 4];
            at(&mut sky, 2048 + 52, &[1000.0]);
            at(&mut sky, 2048 + 80, &[night]);
            at(&mut sky, 128 + 36, &[100.1 - speed / 30.0, 50.1, 3.1]);
            sky[(128 + 56) / 4] = 1;
            // (One probe in the night's list, whose place in the trace's list says something else than the rays' would.)
            sky[lists + 2] = 1;
            sky[lists + 4] = 77;
            let sky = card.buffer(&bytes(&sky));
            let buffers = [
                (P_CAMERA, card.buffer(&bytes(&camera))),
                (P_K_NOW, card.buffer(&bytes(&[1f32.to_bits(); 4]))),
                (P_RECORDS, card.buffer(&bytes(&[32 | 32 << 13, z.to_bits(), 128 | 128 << 8 | 255 << 16]))),
                (P_GLOBALS, card.buffer(&bytes(&globals))),
                (P_SKY, sky.clone()),
                (worldcache::P_TARGET, card.buffer(&vec![0u8; 12 << 20])),
                (P_MEANS, card.buffer(&bytes(&hits.borrow()))),
            ];
            (0..12)
                .map(|_| {
                    let words: Vec<u32> = (0..64).flat_map(|_| [e5(2.0), 3f32.to_bits()]).collect();
                    let target = card.buffer(&bytes(&words));
                    for (k, pso) in made.iter().enumerate() {
                        // SAFETY: an open list; live buffers.
                        unsafe {
                            let mut views: Vec<(u32, u64)> = buffers.iter().map(|b| (b.0, b.1.GetGPUVirtualAddress())).collect();
                            views.push((P_WORDS, target.GetGPUVirtualAddress()));
                            bind(&card.list, &card.pass, table, &views);
                            let mut c = [0u32; CONSTANTS as usize];
                            (c[C_LAMPS as usize], c[2], c[3], c[4], c[7], c[12], c[18]) = (1, 64, 64, 1, 1, 8, 1);
                            c[C_BYTES as usize] = 12 << 20;
                            (c[24], c[27]) = (HY_EYE, 1f32.to_bits());
                            card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, c.as_ptr().cast(), 0);
                            card.list.SetComputeRoot32BitConstant(P_G4, 0, G4_FILL);
                            card.list.SetPipelineState(pso);
                            card.list.Dispatch(if k == 4 { 2 * PIECES } else { 1 }, 1, 1);
                        }
                        card.run();
                    }
                    let word = |b: &ID3D12Resource, at: u64| u32::from_le_bytes(card.read(b, at, 4).try_into().expect("four bytes"));
                    assert_eq!(word(&sky, lists as u64 * 4 + 16), 77, "the trace's list");
                    let told = bounce::tests::by_night(Vec::new(), 1.0).iter().position(|&w| w == 1f32.to_bits()).expect("its place");
                    assert_eq!(word(&buffers[5].1, told as u64 * 4), night.to_bits(), "the other passes are told of the night");
                    let b = card.read(&target, 0, 512);
                    if z == 14.0 {
                        assert!(b.chunks_exact(8).all(|b| b[4..] == 3f32.to_le_bytes()), "the trace's distances stay");
                    }
                    let light: Vec<f32> = b.chunks_exact(8).map(|b| of(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))).collect();
                    light.iter().sum::<f32>() / 64.0
                })
                .collect()
        };
        let frames = |z: f32, night: f32| at_speed(z, night, 0.0);
        for z in [2.0f32, 8.0, 10.0] {
            let got = frames(z, 1.0);
            println!("{z} m: {got:?}");
            assert!(got[..3].iter().all(|v| (v - 2.0).abs() < 0.05), "{z} m: the first lightings do not count: {got:?}");
            assert!(got.windows(2).all(|w| w[1] > w[0] - 0.1 && w[1] - w[0] < 0.7), "{z} m: it comes in without a jump: {got:?}");
            assert!((got[11] - 4.0).abs() < 0.25, "{z} m: half the probe's light, half the trace's: {got:?}");
        }
        let half = frames(14.0, 1.0)[11];
        assert!((half - 3.0).abs() < 0.2, "at 14 m half of it: {half}");
        assert!((frames(2.0, 0.5)[11] - 3.0).abs() < 0.2, "at dusk too");
        for (z, night) in [(17.0, 1.0), (2.0, 0.0)] {
            assert!(frames(z, night).iter().all(|v| (v - 2.0).abs() < 0.02), "{z} m, night {night}: the trace's light stands");
        }
        assert!((at_speed(2.0, 1.0, 7.0)[11] - 4.0).abs() < 0.1, "on foot all of it");
        let car = at_speed(2.0, 1.0, 25.0);
        assert!((car[11] - 2.0).abs() < 0.02 && car.windows(2).all(|w| (w[1] - w[0]).abs() < 0.9), "in a car the trace's light, without a jump: {car:?}");
        *hits.borrow_mut() = answers(&|i| if (i % 8 + i / 8) % 2 == 0 { 7 } else { 8 });
        let got = frames(2.0, 1.0);
        assert!((got[11] - 6.0).abs() < 0.25, "of what has no answer the pieces hold nothing: {got:?}");
        *hits.borrow_mut() = answers(&|i| if i < 8 { 7 } else { 8 });
        assert!(frames(2.0, 1.0).iter().all(|v| (v - 2.0).abs() < 0.02), "few answers are none");
    }

    /// A drive by night over a wide plain with a lamp's pool of light every 25 m, at the picture of play (1920 x 1088, 8,160 probes): how much of the
    /// near ground has the rays' light, how far the light shown is from what a standing camera shows there, how rough it is from probe to probe
    /// and from frame to frame. `LARP_BENCH_DRIVES` names the speeds in km/h, with commas; without it one short drive at 80.
    /// `LARP_BENCH_FRAMES` and `LARP_BENCH_HZ`: how many and how fast. The second half is judged.
    #[test]
    fn the_street_keeps_its_light_in_a_car() {
        let _one = crate::softdevice::one();
        static STREET: [&[u8]; 6] = [
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_pick_street.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_list_street.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/title_take_street_small.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_add_street.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_settle_street.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_read_street.dxil")),
        ];
        if STREET[0].is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        let card = super::super::worldcache::tests::Card::software();
        let made = STREET.map(|code| crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, code).expect("the program"));
        let bytes = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_le_bytes()).collect() };
        let e5 = |v: f32| -> u32 {
            let e = v.max(1e-5).log2().floor() as i32 + 1;
            let m = ((v / 2f32.powi(e - 9)) as u32).min(511);
            m * (1 | 1 << 9 | 1 << 18) | ((e + 15) as u32) << 27
        };
        let of = |w: u32| (w & 511) as f32 * 2f32.powi((w >> 27) as i32 - 24);
        const W: u32 = 1920;
        const H: u32 = 1088;
        let (cpu, table) = card.pass.table(&card.device);
        let stencil = card.texture(W, H, DXGI_FORMAT_R32G32_UINT, 8, &vec![0u8; (W * H * 8) as usize], false);
        let light = title::light(&card.device).expect("a texture");
        // SAFETY: slots of the pass's heap; live textures.
        unsafe {
            card.device.CreateShaderResourceView(&stencil, Some(&srv(DXGI_FORMAT_R32G32_UINT, 0)), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + card.pass.step as usize });
            card.device.CreateShaderResourceView(&light, Some(&srv(DXGI_FORMAT_R11G11B10_FLOAT, 0)), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + (11 * card.pass.step) as usize });
        }
        // The light other surfaces send to the ground at `x`: from 1 between two lamps to 4 below one.
        let truth = |x: f32| 1.0 + 3.0 * (-((x.rem_euclid(25.0) - 12.5) / 5.0).powi(2)).exp();
        const TRACE: f32 = 0.5;
        // Looking along x from 2.4 m up, 60 degrees wide: the probes that see the ground, four a tile of 32 pixels.
        let (wide, high) = (0.8f32, 0.8 * H as f32 / W as f32);
        let mut probes = Vec::new();
        for ty in 0..H / 32 {
            for tx in 0..W / 32 {
                for k in 0..4 {
                    probes.push([tx * 32 + 8 + (k & 1) * 16, ty * 32 + 8 + (k >> 1) * 16]);
                }
            }
        }
        let place = |[px, py]: [u32; 2]| -> Option<[f32; 3]> {
            let (u, v) = (2.0 * (px as f32 + 0.5) / W as f32 - 1.0, 1.0 - 2.0 * (py as f32 + 0.5) / H as f32);
            let z = -2.4 / (v * high);
            (v < 0.0 && z < 60.0).then_some([z, -u * wide * z, z])
        };
        let count = probes.len();
        let mut camera = vec![0u32; 72];
        let at = |b: &mut [u32], byte: usize, v: &[f32]| v.iter().enumerate().for_each(|(k, v)| b[byte / 4 + k] = v.to_bits());
        at(&mut camera, 8, &[0.1, 0.0]);
        // (Rows of the way from the picture to the world: x is ahead, y to the left, z up.)
        at(&mut camera, 16, &[0.0, 0.0, 1.0, -wide, 0.0, 0.0, 0.0, high, 0.0]);
        at(&mut camera, 68, &[W as f32, H as f32]);
        let records: Vec<u32> = probes.iter().flat_map(|&p| [p[0] | p[1] << 13, place(p).map_or(-1.0f32, |g| g[2]).to_bits(), 128 | 128 << 8 | 255 << 16]).collect();
        let lists = (SKY_BYTES - 16 - traced::LISTED * 4) as usize / 4;
        let street = lists * 4 + 16 + count * 4;
        struct Seen {
            lit: f64,
            off: f64,
            worst: f64,
            rough: f64,
            step: f64,
            step_most: f64,
        }
        // `speeds` a frame in metres a second, `hz` frames a second. The second half is judged.
        let drive = |speeds: &[f32], hz: f32, fill: u32| -> Seen {
            let mut sky = vec![0u32; SKY_BYTES as usize / 4];
            at(&mut sky, 2048 + 52, &[1000.0]);
            at(&mut sky, 2048 + 80, &[1.0]);
            sky[(128 + 56) / 4] = 1;
            let sky = card.buffer(&bytes(&sky));
            let globals = card.buffer(&vec![0u8; 1024]);
            let (hits, words) = (card.buffer(&vec![0u8; title::BYTES as usize]), card.buffer(&vec![0u8; count * 512]));
            // In play `title::light_rays` leaves the title's own means bound, four bytes a probe, for all of [`keep`]. Here what lies behind them is
            // ours too, and says whether a pass writes there: a root view has no end.
            const GUARD: u8 = 0xa5;
            let means = card.buffer(&vec![GUARD; title::BYTES as usize + 65536]);
            let buffers = [
                (P_CAMERA, card.buffer(&bytes(&camera))),
                (P_K_NOW, card.buffer(&bytes(&[1f32.to_bits(); 4]))),
                (P_RECORDS, card.buffer(&bytes(&records))),
                (P_GLOBALS, globals.clone()),
                (P_SKY, sky.clone()),
                (worldcache::P_TARGET, card.buffer(&vec![0u8; 12 << 20])),
                (P_MEANS, hits.clone()),
                (P_WORDS, words.clone()),
            ];
            let trace = card.buffer(&bytes(&(0..count * 64).flat_map(|_| [e5(TRACE), 3f32.to_bits()]).collect::<Vec<u32>>()));
            let (mut x, mut last): (f32, Vec<(f32, f32)>) = (100.0, Vec::new());
            let (mut n, mut sums, mut worst, mut steps, mut rough, mut most) = (0f64, [0f64; 2], Vec::new(), Vec::new(), Vec::new(), 0f64);
            for (frame, speed) in speeds.iter().enumerate() {
                let before = x;
                x += speed / hz;
                let (now, then) = (card.buffer(&bytes(&[x, 50.0, 2.4].map(f32::to_bits))), card.buffer(&bytes(&[before, 50.0, 2.4].map(f32::to_bits))));
                // SAFETY: an open list; live buffers.
                unsafe {
                    card.list.CopyBufferRegion(&globals, 944, &now, 0, 12);
                    card.list.CopyBufferRegion(&sky, 128 + 36, &then, 0, 12);
                    card.list.CopyBufferRegion(&words, 0, &trace, 0, count as u64 * 512);
                }
                card.run();
                let pass = |k: usize, groups: [u32; 2]| {
                    // SAFETY: an open list; live buffers.
                    unsafe {
                        let views: Vec<(u32, u64)> = buffers.iter().map(|b| (b.0, if b.0 == P_MEANS && k != 2 { &means } else { &b.1 }.GetGPUVirtualAddress())).collect();
                        bind(&card.list, &card.pass, table, &views);
                        let mut c = [0u32; CONSTANTS as usize];
                        (c[0], c[C_LAMPS as usize], c[2], c[3], c[4], c[7], c[12], c[16], c[18]) = (frame as u32, 640, W, H, count as u32, 1, 8, 32, 1);
                        c[C_BYTES as usize] = 12 << 20;
                        (c[24], c[27]) = (HY_EYE, (30.0 / hz).to_bits());
                        card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, c.as_ptr().cast(), 0);
                        card.list.SetComputeRoot32BitConstant(P_G4, fill, G4_FILL);
                        card.list.SetPipelineState(&made[k]);
                        card.list.Dispatch(groups[0], groups[1], 1);
                    }
                    card.run();
                };
                let (gx, gy) = probe_groups(count as u64);
                pass(0, [count.div_ceil(64) as u32, 1]);
                pass(1, [count.div_ceil(64) as u32, 1]);
                // What the rays bring: the light at the probe's place, in few bright rays and many dark ones.
                let word = |b: &[u8], k: usize| u32::from_le_bytes([b[k * 4], b[k * 4 + 1], b[k * 4 + 2], b[k * 4 + 3]]);
                let picked = (word(&card.read(&sky, lists as u64 * 4, 4), 0) as usize).min(2048);
                if picked != 0 {
                    let list = card.read(&sky, street as u64, picked as u64 * 4);
                    let mut h = vec![0u32; picked * 64 * 12];
                    for i in 0..picked {
                        let g = place(probes[word(&list, i) as usize]).expect("one on the ground");
                        for r in 0..64 {
                            let chance = ((i * 64 + r + frame * 7919) as u32).wrapping_mul(2_654_435_761) >> 16;
                            let l = truth(x + g[0]) * if chance < 16_384 { 3.4 } else { 0.2 };
                            h[(i * 64 + r) * 12..][..3].fill(l.to_bits());
                            (h[(i * 64 + r) * 12 + 9], h[(i * 64 + r) * 12 + 10]) = (7, 3.464f32.to_bits());
                        }
                    }
                    let h = card.buffer(&bytes(&h));
                    // SAFETY: an open list; live buffers.
                    unsafe { card.list.CopyBufferRegion(&hits, 0, &h, 0, picked as u64 * 64 * 48) };
                    card.run();
                    pass(2, [picked as u32, 1]);
                    pass(3, [picked as u32, 1]);
                }
                pass(4, [2 * PIECES, 1]);
                pass(5, [gx, gy]);
                if frame < (speeds.len() / 2).max(20) {
                    continue;
                }
                let out = card.read(&words, 0, count as u64 * 512);
                let shown: Vec<Option<(f32, f32, f32)>> = probes
                    .iter()
                    .enumerate()
                    .map(|(p, &at)| {
                        let g = place(at)?;
                        // (Within 12 m of the camera, where a standing one shows all of it.)
                        (g[0].hypot(g[1]).hypot(2.4) < 12.0).then(|| (x + g[0], g[1], (0..64).map(|r| of(word(&out, (p * 64 + r) * 2))).sum::<f32>() / 64.0))
                    })
                    .collect();
                let mut now_seen = Vec::new();
                for (p, s) in shown.iter().enumerate() {
                    let Some((gx, _, l)) = *s else { continue };
                    let t = truth(gx);
                    n += 1.0;
                    sums[0] += f64::from(((l - TRACE) / (t - TRACE)).clamp(0.0, 1.0));
                    let off = f64::from((l / t).log2().abs());
                    sums[1] += off;
                    worst.push(off);
                    // (The next probe to the right in its tile: the ground there is as far along the road, and has the same light.)
                    if p % 4 % 2 == 0 && let Some((_, _, other)) = shown[p + 1] {
                        rough.push(f64::from((l / other).log2().abs()));
                    }
                    now_seen.push((p as f32, (l / t).log2()));
                }
                if last.len() == now_seen.len() {
                    for (a, b) in last.iter().zip(&now_seen) {
                        steps.push(f64::from((a.1 - b.1).abs()));
                    }
                    let mean = |v: &[(f32, f32)]| v.iter().map(|a| f64::from(a.1)).sum::<f64>() / v.len() as f64;
                    most = most.max((mean(&last) - mean(&now_seen)).abs());
                }
                last = now_seen;
            }
            let behind = card.read(&means, count as u64 * 4, title::BYTES + 65536 - count as u64 * 4);
            assert_eq!(behind.iter().position(|&b| b != GUARD), None, "a pass wrote behind the title's means");
            // The counts for the log, where `title::counts` takes them from: they grow with what is near and lit.
            let told: Vec<u32> = card.read(&buffers[5].1, title::street_counts_at(12 << 20), 16).chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
            let (near, share) = (told[0] / speeds.len() as u32, f64::from(told[1]) / f64::from(told[0].max(1)));
            assert!(near > 500 && told[1] <= told[0] && (share > 0.5) == (sums[0] / n > 0.5), "{told:?}, shown {}", sums[0] / n);
            assert!((f32::from_bits(told[2]) - speeds[speeds.len() - 1]).abs() < 3.0 && f32::from_bits(told[3]) == 1.0, "the speed and the night: {told:?}");
            let p95 = |v: &mut Vec<f64>| {
                v.sort_by(f64::total_cmp);
                v.get(v.len() * 95 / 100).copied().unwrap_or(0.0)
            };
            Seen { lit: sums[0] / n, off: sums[1] / n, worst: p95(&mut worst), rough: p95(&mut rough), step: p95(&mut steps), step_most: most }
        };
        let asked = std::env::var("LARP_BENCH_DRIVES").ok();
        let kmh: Vec<f32> = asked.as_deref().unwrap_or("80").split(',').filter_map(|v| v.trim().parse().ok()).collect();
        let long = std::env::var("LARP_BENCH_FRAMES").ok().and_then(|v| v.parse().ok()).unwrap_or(if asked.is_some() { 160 } else { 45 });
        let (hz, drives) = (std::env::var("LARP_BENCH_HZ").ok().and_then(|v| v.parse().ok()).unwrap_or(30.0f32), crate::swrtstreet::DRIVES);
        println!("km/h: share of the rays' light shown; off from standing still, mean and 95 of 100 (stops); from probe to probe; from frame to frame; the whole picture's largest step");
        for v in kmh {
            // (0: traffic between 25 and 55, up and down in eight seconds.)
            let speeds: Vec<f32> = (0..long)
                .map(|f| if v == 0.0 { (40.0 + 15.0 * (f as f32 / hz / 8.0 * std::f32::consts::TAU * 2.0).sin()) / 3.6 } else { v / 3.6 })
                .collect();
            let mut got = Vec::new();
            for (name, fill) in [("as today", 0), ("drives", drives)] {
                let s = drive(&speeds, hz, fill);
                println!("{v:>4} {name:>9}: {:.2}; {:.2} {:.2}; {:.2}; {:.2}; {:.3}", s.lit, s.off, s.worst, s.rough, s.step, s.step_most);
                got.push(s);
            }
            if asked.is_none() {
                assert!(got[0].lit < 0.05, "today none of it at this speed");
                assert!(got[1].lit > 0.85 && got[1].off < 0.4, "with the switch most of it: {} {}", got[1].lit, got[1].off);
            }
        }
    }

    /// The street beside a room, its table full: the room's pieces all have their places and their rays come first; the street has what is
    /// left of them, and places once those that hold them have not been lit for two seconds.
    #[test]
    fn a_full_street_leaves_the_room_its_places_and_rays() {
        let _one = crate::softdevice::one();
        static STREET: [&[u8]; 5] = [
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_pick_street.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_list_street.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_add_street.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_settle_street.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_read_street.dxil")),
        ];
        if STREET[0].is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        const BYTES: usize = 12 << 20;
        const ROOM_AT: usize = BYTES - (5 << 20);
        const STREET_AT: usize = ROOM_AT - 4_456_448;
        const LIGHT_AT: usize = STREET_AT + 32768 * 128;
        const LOST_AT: u64 = BYTES as u64 - PICKS_BACK + FIGURE_BEHIND - 16;
        // A probe a pixel, each on a piece of its own: 640 of a room, 2,048 outdoors.
        const PROBES: u32 = 64 * 64;
        const ROWS: u32 = 20;
        let card = super::super::worldcache::tests::Card::software();
        let bytes = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_le_bytes()).collect() };
        let words = |b: &ID3D12Resource, at: u64, n: u64| -> Vec<u32> { card.read(b, at, n * 4).chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect() };
        let at = |buffer: &mut [u32], byte: usize, v: &[f32]| v.iter().enumerate().for_each(|(k, v)| buffer[byte / 4 + k] = v.to_bits());
        let made = STREET.map(|code| crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, code).expect("the program"));
        let mut camera = vec![0u32; 72];
        at(&mut camera, 8, &[0.1, 0.0]);
        at(&mut camera, 16, &[1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0]);
        at(&mut camera, 68, &[64.0, 64.0]);
        let mut globals = vec![0u32; 256];
        at(&mut globals, 944, &[100.1, 50.1, 3.1]);
        let (cpu, table) = card.pass.table(&card.device);
        let inside: Vec<u32> = (0..PROBES).flat_map(|p| [0, if p % 64 < 32 { 8 } else { 0 }]).collect();
        let stencil = card.texture(64, 64, DXGI_FORMAT_R32G32_UINT, 8, &bytes(&inside), false);
        // SAFETY: a slot of the pass's heap; a live texture.
        unsafe { card.device.CreateShaderResourceView(&stencil, Some(&srv(DXGI_FORMAT_R32G32_UINT, 0)), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + card.pass.step as usize }) };
        let e5 = |v: f32| -> u32 { (v * 64.0) as u32 * (1 | 1 << 9 | 1 << 18) | 18 << 27 };
        let lists = SKY_BYTES - 16 - traced::LISTED * 4;
        // A few frames, with the street or without: each one's list, and at the end the keys in both tables and the probes without a place.
        let frames = |street: bool| {
            let records: Vec<u32> = (0..PROBES)
                .flat_map(|p| {
                    let there = if p % 64 < 32 { p / 64 < ROWS } else { street };
                    [p % 64 | (p / 64) << 13, if there { 8f32 } else { -1.0 }.to_bits(), 128 | 128 << 8 | 255 << 16]
                })
                .collect();
            let mut tree = vec![0u32; BYTES / 4];
            for s in 0..32768 {
                // (Lit just now, each by a name of its own.)
                (tree[STREET_AT / 4 + s * 12 + 6], tree[STREET_AT / 4 + s * 12 + 7]) = (1 << 31 | s as u32, 126 << 12 | 8);
            }
            let tree = card.buffer(&bytes(&tree));
            let mut sky = vec![0u32; SKY_BYTES as usize / 4];
            at(&mut sky, 2048 + 52, &[1000.0]);
            at(&mut sky, 2048 + 80, &[1.0]);
            let sky = card.buffer(&bytes(&sky));
            let light = card.input(&bytes(&vec![!e5(3.0); 256 * 64]));
            let later = card.input(&bytes(&[1100f32.to_bits()]));
            let target = card.buffer(&bytes(&[e5(1.0), 3f32.to_bits()].repeat(PROBES as usize * 64)));
            let buffers = [
                (P_CAMERA, card.buffer(&bytes(&camera))),
                (P_K_NOW, card.buffer(&bytes(&[1f32.to_bits(); 4]))),
                (P_RECORDS, card.buffer(&bytes(&records))),
                (P_GLOBALS, card.buffer(&bytes(&globals))),
                (P_SKY, sky.clone()),
                (worldcache::P_TARGET, tree.clone()),
                (P_WORDS, target),
            ];
            let mut picked = Vec::new();
            let mut lost = Vec::new();
            for frame in 0..8u32 {
                // SAFETY: an open list; live buffers.
                unsafe {
                    card.list.CopyBufferRegion(&tree, LIGHT_AT as u64, &light, 0, 256 * 64 * 4);
                    if frame == 4 {
                        card.list.CopyBufferRegion(&sky, 2048 + 52, &later, 0, 4);
                    }
                }
                card.run();
                // SAFETY: as above.
                unsafe {
                    let views: Vec<(u32, u64)> = buffers.iter().map(|b| (b.0, b.1.GetGPUVirtualAddress())).collect();
                    bind(&card.list, &card.pass, table, &views);
                    let mut c = [0u32; CONSTANTS as usize];
                    (c[0], c[C_LAMPS as usize], c[2], c[3], c[4], c[7], c[12], c[18]) = (frame, 320, 64, 64, PROBES, 1, 8, 1);
                    c[C_BYTES as usize] = BYTES as u32;
                    card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, c.as_ptr().cast(), 0);
                    card.list.SetComputeRoot32BitConstant(P_G4, 0, G4_FILL);
                    for (pso, groups) in made.iter().zip([PROBES / 64, PROBES / 64, 2048, 2 * PIECES, PROBES]) {
                        card.list.SetPipelineState(pso);
                        card.list.Dispatch(groups, 1, 1);
                        card.uav_barrier();
                    }
                }
                card.run();
                let n = words(&sky, lists, 1)[0];
                picked.push(words(&sky, lists + 16 + u64::from(PROBES) * 4, u64::from(n)));
                lost.push(words(&tree, LOST_AT, 4));
            }
            let keys = |at: usize| -> Vec<u32> { words(&tree, at as u64, 32768 * 12).chunks_exact(12).map(|p| p[6]).filter(|&k| k != 0).collect() };
            (picked, keys(ROOM_AT), keys(STREET_AT), lost)
        };
        let (alone, both) = (frames(false), frames(true));
        let room = |p: &u32| p % 64 < 32;
        println!("in the list: {:?}, of the room {:?}", both.0.iter().map(Vec::len).collect::<Vec<_>>(), both.0.iter().map(|l| l.iter().filter(|p| room(p)).count()).collect::<Vec<_>>());
        println!("without a place, and places taken: {:?}", both.3);
        assert_eq!(both.0[0].iter().filter(|p| room(p)).count(), 640, "every probe of the new room at once");
        assert_eq!(both.0[0].len(), 640, "and the street waits");
        for (with, without) in both.0.iter().zip(&alone.0) {
            let (mut a, mut b): (Vec<u32>, Vec<u32>) = (with.iter().copied().filter(room).collect(), without.clone());
            assert!(with[..a.len()].iter().all(room), "the room's come first");
            a.sort_unstable();
            b.sort_unstable();
            assert_eq!(a, b, "the room has the rays it has without a street");
            assert!(with.len() - a.len() <= 256);
        }
        // (As fewer are due, a turn may come short.)
        assert!(both.0[1..7].iter().all(|l| l.iter().filter(|p| !room(p)).count() == 256), "then it has its own");
        let sorted = |mut k: Vec<u32>| {
            k.sort_unstable();
            k
        };
        assert!(both.1.len() > 500);
        assert_eq!(sorted(both.1), sorted(alone.1), "the room's pieces");
        assert!(both.3.iter().all(|l| l[0] == 0), "none of the room's is without a place");
        assert!(both.3[3][1] == 3 * 256, "no place in the street's full table");
        assert_eq!(both.3[7][1], both.3[3][1], "until those there are old");
        let new = both.2.iter().filter(|&&k| k >> 31 == 0).count();
        println!("{new} pieces of the street have the place of an old one");
        assert!(new > 400, "then its new pieces have theirs: {new}");
        assert_eq!(both.2.len(), 32768);
    }

    /// A new room comes into view while every place in the table was lit just now: no surface of it is black, in the first frame or later,
    /// traced or not. As those places are two seconds old the room has them, and each surface its own light again; and where nine in
    /// ten stay taken, a surface without a place has the light of what is next to it, not of the whole room.
    #[test]
    fn a_full_table_leaves_no_surface_black() {
        let _one = crate::softdevice::one();
        a_full_table(super::super::worldcache::tests::Card::software());
    }
    /// The same on the card.
    #[test]
    #[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored the_cards_full_table"]
    fn the_cards_full_table_leaves_no_surface_black() {
        a_full_table(super::super::worldcache::tests::Card::new());
    }
    fn a_full_table(card: super::super::worldcache::tests::Card) {
        static TITLE: [&[u8]; 5] = [
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_pick_title.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_list.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_add_title.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_settle_title.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_read_title.dxil")),
        ];
        if TITLE[0].is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        const BYTES: usize = 6 << 20;
        const TABLE_AT: usize = BYTES - (5 << 20);
        const LOST_AT: u64 = BYTES as u64 - PICKS_BACK + FIGURE_BEHIND - 16;
        const PROBES: u32 = 64 * 64;
        let bytes = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_le_bytes()).collect() };
        let at = |buffer: &mut [u32], byte: usize, v: &[f32]| v.iter().enumerate().for_each(|(k, v)| buffer[byte / 4 + k] = v.to_bits());
        let made = TITLE.map(|code| crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, code).expect("the program"));
        let mut camera = vec![0u32; 72];
        at(&mut camera, 8, &[0.1, 0.0]);
        at(&mut camera, 16, &[1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0]);
        at(&mut camera, 68, &[64.0, 64.0]);
        let mut globals = vec![0u32; 256];
        at(&mut globals, 944, &[100.1, 50.1, 3.1]);
        let (cpu, table) = card.pass.table(&card.device);
        let stencil = card.texture(64, 64, DXGI_FORMAT_R32G32_UINT, 8, &bytes(&(0..PROBES).flat_map(|_| [0, 8]).collect::<Vec<u32>>()), false);
        // SAFETY: a slot of the pass's heap; a live texture.
        unsafe { card.device.CreateShaderResourceView(&stencil, Some(&srv(DXGI_FORMAT_R32G32_UINT, 0)), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + card.pass.step as usize }) };
        let e5 = |v: f32| -> u32 { (v * 64.0) as u32 * (1 | 1 << 9 | 1 << 18) | 18 << 27 };
        let light = |w: u32| (w & 511) as f32 * 2f32.powi((w >> 27) as i32 - 24);
        // The left half of the picture is lit with 1, the right one with 3.
        let gives = card.input(&bytes(&(0..PROBES).flat_map(|p| [e5(if p % 64 < 32 { 1.0 } else { 3.0 }), 1f32.to_bits()].repeat(64)).collect::<Vec<u32>>()));
        let later = card.input(&bytes(&[1100f32.to_bits()]));
        // (The clock a step on, and nothing from before it to be read: a light seems to be switched, `kept_means`.)
        let switched = card.input(&bytes(&[1108f32.to_bits(), 139]));
        let frames = |kept: &dyn Fn(usize) -> bool, switch: u32| -> Vec<(Vec<f32>, u32)> {
            let records: Vec<u32> = (0..PROBES).flat_map(|p| [p % 64 | (p / 64) << 13, 2.5f32.to_bits(), 128 | 128 << 8 | 255 << 16]).collect();
            let mut tree = vec![0u32; BYTES / 4];
            for s in 0..32768 {
                // (A name of its own each: lit just now, or so long from now on that nobody has its place.)
                (tree[TABLE_AT / 4 + s * 12 + 6], tree[TABLE_AT / 4 + s * 12 + 7]) = (1 << 31 | s as u32, if kept(s) { 4000 } else { 126 } << 12 | 8);
            }
            let mut sky = vec![0u32; SKY_BYTES as usize / 4];
            at(&mut sky, 2048 + 52, &[1000.0]);
            let (tree, sky, target) = (card.buffer(&bytes(&tree)), card.buffer(&bytes(&sky)), card.buffer(&vec![0u8; PROBES as usize * 512]));
            let buffers = [
                (P_CAMERA, card.buffer(&bytes(&camera))),
                (P_K_NOW, card.buffer(&bytes(&[1f32.to_bits(); 4]))),
                (P_RECORDS, card.buffer(&bytes(&records))),
                (P_GLOBALS, card.buffer(&bytes(&globals))),
                (P_SKY, sky.clone()),
                (worldcache::P_TARGET, tree.clone()),
                (P_WORDS, target.clone()),
            ];
            (0..20u32)
                .map(|frame| {
                    // SAFETY: an open list; live buffers.
                    unsafe {
                        card.list.CopyBufferRegion(&target, 0, &gives, 0, u64::from(PROBES) * 512);
                        if frame == 3 {
                            card.list.CopyBufferRegion(&sky, 2048 + 52, &later, 0, 4);
                        }
                        if frame == switch {
                            card.list.CopyBufferRegion(&sky, 2048 + 52, &switched, 0, 8);
                        }
                    }
                    card.run();
                    // SAFETY: as above.
                    unsafe {
                        let views: Vec<(u32, u64)> = buffers.iter().map(|b| (b.0, b.1.GetGPUVirtualAddress())).collect();
                        bind(&card.list, &card.pass, table, &views);
                        let mut c = [0u32; CONSTANTS as usize];
                        (c[0], c[C_LAMPS as usize], c[2], c[3], c[4], c[7], c[12], c[18]) = (frame, 320, 64, 64, PROBES, 1, 8, 1);
                        c[C_BYTES as usize] = BYTES as u32;
                        card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, c.as_ptr().cast(), 0);
                        card.list.SetComputeRoot32BitConstant(P_G4, 0, G4_FILL);
                        for (pso, groups) in made.iter().zip([PROBES / 64, PROBES / 64, 2048, PIECES, PROBES]) {
                            card.list.SetPipelineState(pso);
                            card.list.Dispatch(groups, 1, 1);
                            card.uav_barrier();
                        }
                    }
                    card.run();
                    let has = card.read(&target, 0, u64::from(PROBES) * 512);
                    let has = has.chunks_exact(512).map(|p| p.chunks_exact(8).map(|b| light(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))).sum::<f32>() / 64.0).collect();
                    (has, u32::from_le_bytes(card.read(&tree, LOST_AT, 4).try_into().expect("a word")))
                })
                .collect()
        };
        let own = |p: usize| if p % 64 < 32 { 1.0 } else { 3.0 };
        let right = |has: &[f32]| (0..PROBES as usize).filter(|p| (p % 64 < 28 || p % 64 > 36) && (has[*p] / own(*p) - 1.0).abs() < 0.15).count();

        let all = frames(&|_| false, 14);
        for (k, (has, lost)) in all.iter().enumerate() {
            let (least, most) = has.iter().fold((f32::MAX, 0f32), |a, v| (a.0.min(*v), a.1.max(*v)));
            println!("frame {k}: {least:.2} to {most:.2}, {} have their own light, {lost} without a place so far", right(has));
            assert!(least > 0.8 && most < 3.6, "frame {k}: none is black, or lighter than what there is: {least} to {most}");
        }
        assert!(all[2].1 > 1000, "the table was full: {}", all[2].1);
        assert_eq!(all[19].1, all[2].1, "then all have their place");
        assert_eq!(right(&all[19].0), 64 * (28 + 27), "and their own light");
        for (k, (has, _)) in all.iter().enumerate().skip(13) {
            assert_eq!(right(has), right(&all[13].0), "frame {k}: none loses its light where the picture says that a light was switched");
        }

        let most = frames(&|s| s.wrapping_mul(2_654_435_761) >> 7 & 15 != 0, u32::MAX);
        let (has, lost) = &most[19];
        println!("nine in ten taken: {} of {} have their own light or that beside them, {lost} without a place", right(has), 64 * (28 + 27));
        assert!(*lost > most[4].1 + 100 && has.iter().all(|v| (0.8..3.6).contains(v)), "none is black");
        assert!(right(has) > 64 * 55 * 9 / 10, "nearly all have the light about them");
    }

    /// A lamp goes off for good: the walls in view have the new light within some frames, and those seen again later from the first
    /// frames on, not the light of before as it fades. And a camera that only turns between a dark and a bright wall loses and changes
    /// nothing, however uneven the single rays are.
    #[test]
    fn a_lamp_goes_off_and_a_turn_is_none() {
        let _one = crate::softdevice::one();
        a_lamp_goes_off(super::super::worldcache::tests::Card::software(), 500, false);
    }
    /// The same on the card.
    #[test]
    #[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored the_card_sees_a_lamp_go_off"]
    fn the_card_sees_a_lamp_go_off() {
        a_lamp_goes_off(super::super::worldcache::tests::Card::new(), 1500, false);
    }
    /// After a camera cut (`aftercut`), with probes that stand on another pixel of their tile in every frame, as the title's do: a wall
    /// that comes back with another light on a part of it is right within some frames; and a far wall in a black room with one small far
    /// lamp, in view for ten seconds, is as even as without the switch.
    #[test]
    fn after_a_cut_a_wall_has_its_light_of_now() {
        let _one = crate::softdevice::one();
        a_lamp_goes_off(super::super::worldcache::tests::Card::software(), 0, true);
    }
    /// The same on the card.
    #[test]
    #[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored the_card_after_a_cut"]
    fn the_card_after_a_cut() {
        a_lamp_goes_off(super::super::worldcache::tests::Card::new(), 0, true);
    }
    fn a_lamp_goes_off(card: super::super::worldcache::tests::Card, still: usize, after_a_cut: bool) {
        static TITLE: [&[u8]; 5] = [
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_pick_title.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_list.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_add_title.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_settle_title.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_read_title.dxil")),
        ];
        if TITLE[0].is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        // (Tiles of a pixel, or of sixteen with the probe on another of them in each frame.)
        const TILE: u32 = 16;
        const BYTES: usize = 6 << 20;
        const SWITCH_AT: u64 = BYTES as u64 - 262_144 - 4;
        const PROBES: u32 = 48 * 32;
        let bytes = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_le_bytes()).collect() };
        let at = |buffer: &mut [u32], byte: usize, v: &[f32]| v.iter().enumerate().for_each(|(k, v)| buffer[byte / 4 + k] = v.to_bits());
        let made = TITLE.map(|code| crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, code).expect("the program"));
        let mut camera = vec![0u32; 72];
        at(&mut camera, 8, &[0.1, 0.0]);
        at(&mut camera, 16, &[1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0]);
        at(&mut camera, 68, &[48.0, 32.0]);
        let mut camera_of_tiles = camera.clone();
        at(&mut camera_of_tiles, 68, &[48.0 * TILE as f32, 32.0 * TILE as f32]);
        // Two walls, forty metres apart: the camera looks at one or the other.
        let eyes = [100.1f32, 140.1].map(|x| {
            let mut globals = vec![0u32; 256];
            at(&mut globals, 944, &[x, 50.1, 3.1]);
            card.buffer(&bytes(&globals))
        });
        let (cpu, table) = card.pass.table(&card.device);
        let stencil = card.texture(48, 32, DXGI_FORMAT_R32G32_UINT, 8, &bytes(&(0..PROBES).flat_map(|_| [0, 8]).collect::<Vec<u32>>()), false);
        // SAFETY: a slot of the pass's heap; a live texture.
        unsafe { card.device.CreateShaderResourceView(&stencil, Some(&srv(DXGI_FORMAT_R32G32_UINT, 0)), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + card.pass.step as usize }) };
        let tiles_stencil = card.texture(48 * TILE, 32 * TILE, DXGI_FORMAT_R32G32_UINT, 8, &bytes(&[0, 8].repeat((PROBES * TILE * TILE) as usize)), false);
        let (cpu_of_tiles, table_of_tiles) = card.pass.table(&card.device);
        // SAFETY: as above.
        unsafe { card.device.CreateShaderResourceView(&tiles_stencil, Some(&srv(DXGI_FORMAT_R32G32_UINT, 0)), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu_of_tiles + card.pass.step as usize }) };
        let e5 = |v: f32| -> u32 { (v * 32.0) as u32 * (1 | 1 << 9 | 1 << 18) | 19 << 27 };
        let light = |w: u32| (w & 511) as f32 * 2f32.powi((w >> 27) as i32 - 24);
        // What the rays bring from a wall of such light: a probe's as a whole half to one and a half times it, by the frame too.
        let brings = |level: f32| -> Vec<ID3D12Resource> {
            (0..7u32)
                .map(|k| card.input(&bytes(&(0..PROBES).flat_map(|p| [e5(level * (0.5 + ((p * 37 + k * 101) % 64) as f32 / 63.0)), 1f32.to_bits()].repeat(64)).collect::<Vec<u32>>())))
                .collect()
        };
        // (Close by some four probes share a piece; twelve metres off each has its own, and a look at a piece is 64 rays.)
        let records = |away: f32| -> Vec<u32> { (0..PROBES).flat_map(|p| [p % 48 | (p / 48) << 13, away.to_bits(), 128 | 128 << 8 | 255 << 16]).collect() };
        // The same with a few bright rays among many dark ones in each probe, for the weight a ray has by the exposure.
        let fine = |v: f32| -> u32 {
            let x = v.log2().floor() as i32 + 1;
            ((v * 2f32.powi(9 - x)).round() as u32).min(511) * (1 | 1 << 9 | 1 << 18) | ((x + 15) as u32) << 27
        };
        let uneven = |level: f32| card.input(&bytes(&(0..PROBES * 64).flat_map(|r| [fine(level * if r % 8 == 0 { 5.5 } else { 0.357 }), 1f32.to_bits()]).collect::<Vec<u32>>()));
        let weighed = crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, rayweight::CODE[0]).expect("the program");
        // A frame: which wall is in view, whether the lamp is on, the clock (in thirtieths of a second), and for the uneven rays the
        // exposure and the scale the light is kept in (as `k_now`).
        type Frame = (usize, bool, f32, Option<(f32, f32)>);
        struct Has {
            // The light over what it should be: the median and the worst.
            mid: f32,
            worst: f32,
            // From when on light is of now, in steps of the clock; how often a switch was counted; the probes that were due.
            from: u32,
            times: u32,
            due: u32,
            // How far the probes' light lies from its mean (the root of the mean square), over that mean.
            spread: f32,
        }
        // Probes that move, so far off; whether the program is that of `aftercut`; and the frames a cut's sign is up in, for either program.
        struct Cuts<'a> {
            away: f32,
            program: bool,
            told: &'a [usize],
        }
        let cutting = crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, aftercut::CODE[0]).expect("the program");
        let run_cut = |frames: &[Frame], fill: u32, rays: &[ID3D12Resource], cuts: Option<&Cuts>| -> Vec<Has> {
            let (cpu, table) = if cuts.is_some() { (cpu_of_tiles, table_of_tiles) } else { (cpu, table) };
            let side = if cuts.is_some() { TILE } else { 1 };
            let lights = [1.0f32, 4.0];
            let on = lights.map(brings);
            let off = lights.map(|l| brings(l * 0.25));
            let (tree, sky, target) = (card.buffer(&vec![0u8; BYTES]), card.buffer(&vec![0u8; SKY_BYTES as usize]), card.buffer(&vec![0u8; PROBES as usize * 512]));
            let fixed = [
                (P_CAMERA, card.buffer(&bytes(if cuts.is_some() { &camera_of_tiles } else { &camera }))),
                (P_RECORDS, card.buffer(&bytes(&records(if rays.is_empty() { 2.5 } else { 12.0 })))),
                (P_SKY, sky.clone()),
                (worldcache::P_TARGET, tree.clone()),
                (P_WORDS, target.clone()),
            ];
            let (mut signs, start) = (aftercut::Cuts::NONE, std::time::Instant::now());
            frames
                .iter()
                .enumerate()
                .map(|(frame, &(wall, lit, clock, eye))| {
                    let clock = card.input(&bytes(&[clock.to_bits()]));
                    let k = eye.map_or(1.0, |e| e.1);
                    let scale = card.buffer(&bytes(&[k, 1.0 / k, 1.0, 1.0].map(f32::to_bits)));
                    let own = eye.map(|_| uneven(lights[wall] * if lit { 1.0 } else { 0.25 } / k));
                    let exposure = eye.map(|e| card.texture(1, 1, rayweight::FORMAT, 16, &bytes(&[e.0.to_bits(); 4]), false));
                    let gives = rays.get(frame % rays.len().max(1)).or(own.as_ref()).unwrap_or(if lit { &on[wall][frame % 7] } else { &off[wall][frame % 7] });
                    // SAFETY: an open list; live buffers.
                    unsafe {
                        card.list.CopyBufferRegion(&target, 0, gives, 0, u64::from(PROBES) * 512);
                        card.list.CopyBufferRegion(&sky, 2048 + 52, &clock, 0, 4);
                    }
                    card.run();
                    // (Read by the card until the list has run.)
                    let stand = cuts.map(|c| {
                        let at = |p: u32| {
                            let mut h = (p << 12 ^ frame as u32).wrapping_mul(0x9e37_79b1);
                            h = (h ^ h >> 15).wrapping_mul(0x85eb_ca77);
                            [p % 48 * TILE + (h >> 8) % TILE, p / 48 * TILE + (h >> 20) % TILE]
                        };
                        card.input(&bytes(&(0..PROBES).flat_map(|p| [at(p)[0] | at(p)[1] << 13, c.away.to_bits(), 128 | 128 << 8 | 255 << 16]).collect::<Vec<u32>>()))
                    });
                    // SAFETY: as above.
                    unsafe {
                        let at = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + (rayweight::SLOT * card.pass.step) as usize };
                        card.device.CreateShaderResourceView(exposure.as_ref(), Some(&srv(rayweight::FORMAT, 0)), at);
                        let mut views: Vec<(u32, u64)> = fixed.iter().map(|b| (b.0, b.1.GetGPUVirtualAddress())).collect();
                        if let Some(stand) = &stand {
                            views.retain(|v| v.0 != P_RECORDS);
                            views.push((P_RECORDS, stand.GetGPUVirtualAddress()));
                        }
                        views.push((P_GLOBALS, eyes[wall].GetGPUVirtualAddress()));
                        views.push((P_K_NOW, scale.GetGPUVirtualAddress()));
                        bind(&card.list, &card.pass, table, &views);
                        let mut c = [0u32; CONSTANTS as usize];
                        (c[0], c[C_LAMPS as usize], c[2], c[3], c[4], c[7], c[12], c[18]) = (frame as u32, 320, 48 * side, 32 * side, PROBES, 1, 8, 1);
                        c[C_BYTES as usize] = BYTES as u32;
                        // (Fifty frames a second.)
                        let now = start + std::time::Duration::from_millis(20 * frame as u64);
                        if cuts.is_some_and(|c| c.told.contains(&frame)) {
                            signs.told(frame as u32, now, aftercut::By::Picture);
                            c[24] = HY_RESET;
                        }
                        let told = signs.counts(now);
                        card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, c.as_ptr().cast(), 0);
                        card.list.SetComputeRoot32BitConstant(P_G4, fill, G4_FILL);
                        card.list.SetComputeRoot32BitConstant(P_G4, told, aftercut::G4_CUT);
                        for (pso, groups) in made.iter().zip([PROBES.div_ceil(64), PROBES.div_ceil(64), 2048, PIECES, PROBES]) {
                            let pso = if cuts.is_some_and(|c| c.program) && std::ptr::eq(pso, &made[3]) { &cutting } else { pso };
                            card.list.SetPipelineState(if eye.is_some() && std::ptr::eq(pso, &made[2]) { &weighed } else { pso });
                            card.list.Dispatch(groups, 1, 1);
                            card.uav_barrier();
                        }
                    }
                    card.run();
                    let has = card.read(&target, 0, u64::from(PROBES) * 512);
                    let goal = lights[wall] * if lit { 1.0 } else { 0.25 } / k;
                    let mut over: Vec<f32> = has.chunks_exact(512).map(|p| p.chunks_exact(8).map(|b| light(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))).sum::<f32>() / 64.0 / goal).collect();
                    over.sort_by(f32::total_cmp);
                    let mean = over.iter().sum::<f32>() / over.len() as f32;
                    let spread = (over.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / over.len() as f32).sqrt() / mean.max(1e-6);
                    let mid = over[over.len() / 2];
                    let ends = [over[over.len() / 20], over[over.len() * 19 / 20]];
                    let worst = if (ends[1] - 1.0).abs() > (ends[0] - 1.0).abs() { ends[1] } else { ends[0] };
                    let word = |at: u64| u32::from_le_bytes(card.read(&tree, at, 4).try_into().expect("a word"));
                    Has { mid, worst, from: word(SWITCH_AT) & 0xf_ffff, times: word(SWITCH_AT - 4) >> 26, due: word(SWITCH_AT - 60 + 40), spread }
                })
                .collect()
        };
        let run = |frames: &[Frame], fill: u32, rays: &[ID3D12Resource]| run_cut(frames, fill, rays, None);
        let near = |v: f32, by: f32| (v - 1.0).abs() < by;
        // (Fifty frames a second in thirtieths.)
        let clock = |f: usize| 1000.0 + f as f32 * 0.6;
        if after_a_cut {
            // A cut to the other wall and one back, each told a frame late. A fifth of the first wall has another light then than when it was
            // last seen: too little for a switch.
            let there_and_back: Vec<Frame> = (0..260).map(|f| (usize::from((60..160).contains(&f)), true, clock(f), None)).collect();
            for (then, name) in [(4.0f32, "darker"), (0.25, "brighter")] {
                let parts = |part: f32, level: f32| -> Vec<ID3D12Resource> {
                    (0..7u32)
                        .map(|k| card.input(&bytes(&(0..PROBES).flat_map(|p| [e5(level * if p % 48 < 10 { part } else { 1.0 } * (0.8 + 0.4 * ((p * 37 + k * 101) % 64) as f32 / 63.0)), 1f32.to_bits()].repeat(64)).collect::<Vec<u32>>())))
                        .collect()
                };
                let looks = [parts(then, 1.0), parts(1.0, 4.0), parts(1.0, 1.0)];
                let rays: Vec<ID3D12Resource> = (0..260).map(|f| looks[if f < 60 { 0 } else if f < 160 { 1 } else { 2 }][f % 7].clone()).collect();
                for away in [4.0f32, 10.0] {
                    let of = |program: bool, told: &[usize]| run_cut(&there_and_back, 0, &rays, Some(&Cuts { away, program, told }));
                    let (steps, once) = (of(false, &[61, 161]), of(true, &[61, 161]));
                    let line = |has: &[Has]| [0, 1, 2, 4, 8, 12, 20, 30, 50, 80].map(|k| format!("{k}: {:.2}", has[160 + k].worst)).join("  ");
                    let right = |has: &[Has]| (160..260).find(|&f| has[f..].iter().all(|h| near(h.mid, 0.15) && near(h.worst, 0.25))).map_or(100, |f| f - 160);
                    println!("a fifth of a wall {away} m off comes back {name}, that part over what it should be\n  in steps: {}\n  after a cut: {}\n  right after {} frames in steps, {} with it", line(&steps), line(&once), right(&steps), right(&once));
                    assert!(right(&once) * 2 <= right(&steps));
                    // A cut nobody tells of is as before.
                    let (missed, before) = (of(true, &[]), of(false, &[]));
// (Which probe has its turn hangs on the order of the card's threads: over all frames.)
                    let apart = missed.iter().zip(&before).map(|(a, b)| (a.worst - b.worst).abs()).sum::<f32>() / before.len() as f32;
                    println!("  with it and no word of the cut: {apart:.3} from the light in steps, a frame");
                    assert!(apart < 0.05, "without a word of a cut nothing changes");
                }
            }
            // One small far lamp in a black room, seen from far off for ten seconds and more: a hundredth of the ways end on it. Each frame has
            // rays of its own. A cut is told of in the second second, though there was none: in one frame, or in ten on end.
            let mut seed = 0x9e37_79b9u32;
            let looks: Vec<ID3D12Resource> = (0..61)
                .map(|_| {
                    let mut one = || {
                        seed ^= seed << 13;
                        seed ^= seed >> 17;
                        seed ^= seed << 5;
                        if (seed >> 8) as f32 / 16_777_216.0 < 0.01 { fine(10.0) } else { 0 }
                    };
                    card.input(&bytes(&(0..PROBES * 64).flat_map(|_| [one(), 1f32.to_bits()]).collect::<Vec<u32>>()))
                })
                .collect();
            let stand: Vec<Frame> = (0..660).map(|f| (0, true, clock(f), None)).collect();
            for away in [4.0f32, 12.0] {
                let of = |program: bool, told: &[usize]| run_cut(&stand, 0, &looks, Some(&Cuts { away, program, told }));
                let calm = [false, true].map(|program| of(program, &[]));
                let spread = |has: &[Has], of: std::ops::Range<usize>| has[of.clone()].iter().map(|h| h.spread).sum::<f32>() / of.len() as f32;
                let rows = [60..110, 110..160, 160..260, 260..310, 310..660];
                let said = |has: &[Has]| rows.clone().map(|r| format!("{:.1} %", 100.0 * spread(has, r))).join(", ");
                println!("one small far lamp, a black room, a wall {away} m off: spread in the first second after a cut that was none, the next, the two after, the fifth, and the seven from there on");
                let held: Vec<usize> = (60..70).collect();
                let mut firsts = Vec::new();
                for (name, told) in [("in one frame", &[60][..]), ("in ten frames on end", &held)] {
                    let (without, with) = (of(false, told), of(true, told));
                    println!("  told {name}\n    without: {}\n    with it: {}", said(&without), said(&with));
                    for r in &rows[..3] {
                        let (a, b) = (spread(&without, r.clone()), spread(&with, r.clone()));
                        assert!(b <= 1.5 * a, "told {name}, frames {r:?}: {b} against {a}");
                    }
                    firsts.push(spread(&with, 60..110));
                    let (a, b) = (spread(&without, 260..660), spread(&with, 260..660));
                    assert!((b / a - 1.0).abs() < 0.05, "told {name}, after its four seconds it is as even: {a}, {b}");
                }
                // (Were each frame of it a cut, four metres off it would be a fifth more.)
                assert!(firsts[1] <= 1.1 * firsts[0], "a sign that stays up is one cut: {firsts:?}");
                let [a, b] = calm.each_ref().map(|h| spread(h, 160..660));
                println!("  ten seconds without any cut: {:.1} % without, {:.1} % with it", 100.0 * a, 100.0 * b);
                assert!((b / a - 1.0).abs() < 0.02, "standing still it is as even: {a}, {b}");
            }
            return;
        }
        // A turn, at once and slowly: from the bright wall to the dark one and back, over and over.
        let turn: Vec<Frame> = (0..240).map(|f| (if f < 120 { f / 60 } else { f / 12 % 2 }, true, clock(f), None)).collect();
        for (f, h) in run(&turn, 0, &[]).iter().enumerate() {
            assert!(f < 130 || near(h.mid, 0.1) && near(h.worst, 0.35), "frame {f} of the turn: {:.2}, worst {:.2}", h.mid, h.worst);
            assert_eq!((h.from, h.times), (0, 0), "frame {f}: a turn is no switch");
        }
        // The eye turns with it, from a window to a dark corner: the exposure twenty times as much and back, and the light's scale. A
        // piece's own light changes by that, for the title's filter weighs its rays so; it is no switch.
        let eyes_turn: Vec<Frame> = (0..240).map(|f| if f / 40 % 2 == 0 { (f / 80 % 2, true, clock(f), Some((0.05, 1.0))) } else { (f / 80 % 2, true, clock(f), Some((20.0, 4.0))) }).collect();
        let has = run(&eyes_turn, 0, &[]);
        println!("the exposure alone: light {:.2} and {:.2}", has[199].mid, has[239].mid);
        assert!(has[239].mid < 0.7 * has[199].mid, "the exposure does change a piece's light");
        assert!(has.iter().all(|h| (h.from, h.times) == (0, 0)), "and is no switch");
        // The lamp goes off while the second wall is in view; the first comes back a second later. Then the clock begins anew, as where
        // the light is changed while the game runs.
        let lamp: Vec<Frame> = (0..280).map(|f| (if f < 60 || f >= 170 { 0 } else { 1 }, f < 120, if f < 220 { clock(f) } else { (f - 220) as f32 * 0.6 }, None)).collect();
        for (fill, name) in [(0, "by the pieces"), (1 << 22, "LARP_SWRT_SWITCH=0")] {
            let has = run(&lamp, fill, &[]);
            let line = |from: usize| [0, 1, 2, 4, 8, 12, 20, 30].map(|k| format!("{k}: {:.2} ({:.2})", has[from + k].mid, has[from + k].worst)).join("  ");
            println!("{name}\n  in view, over what it should be: {}\n  seen again: {}", line(120), line(170));
            if fill == 0 {
                assert!(has[..120].iter().all(|h| h.times == 0) && has[169].from != 0 && has[169].times == 1, "the switch is found, once, and not before it is");
                assert!((140..170).all(|f| near(has[f].mid, 0.15)), "in view the light is right after 20 frames");
                assert!((174..220).all(|f| near(has[f].mid, 0.15) && near(has[f].worst, 0.6)), "seen again it is right after 4");
                println!("  probes due: {} at rest, {} as the clock begins anew, {} at the end", has[219].due, has[221].due, has[279].due);
                assert!(has[220..].iter().all(|h| h.from == 0), "a switch that lies ahead of the clock is dropped");
                assert!(has[250..].iter().all(|h| h.due < PROBES / 2) && near(has[279].mid, 0.15), "and the light comes to rest");
            }
        }
        // A lamp that flickers for eight seconds, a third of a second on and off, while the first wall is out of view, and stays off.
        let flicker: Vec<Frame> = (0..620).map(|f| (if f < 60 || f >= 560 { 0 } else { 1 }, f < 100 || f < 500 && (f - 100) / 16 % 2 == 1, clock(f), None)).collect();
        let has = run(&flicker, 0, &[]);
        let all_due = has[110..560].iter().filter(|h| h.due > PROBES * 3 / 4).count();
        println!("flicker: {} switches, all probes due in {all_due} frames of 450, seen again {:.2} at first, {:.2} in the fifth frame", has[619].times, has[560].mid, has[564].mid);
        assert!(has[559].times > 3, "it is noticed again and again");
        assert!(all_due <= 20, "but asks for more rays once, not for as long as it goes on: {all_due}");
        assert!(near(has[564].mid, 0.15), "what comes back has the light of now");
        // Standing still in a dim room, with rays of their own in each look: a fifth of them end in the dark, the others on surfaces of
        // uneven light, and few on something small and bright, which most looks at a wall miss. No look is as the one before, and none
        // of it is a switch. (61 frames' rays in turns: a turn of all pieces is some five frames, so a piece has 61 looks.)
        let mut seed = 0x9e37_79b9u32;
        let mut chance = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed >> 8) as f32 / 16_777_216.0
        };
        // (How often a ray meets the bright thing, how bright it is over the surfaces, and how often a ray ends in the dark.)
        let rooms = [
            ("a small far lamp", 0.005, 300.0, 0.2),
            ("a lamp", 0.015, 100.0, 0.2),
            ("a small window by day", 0.05, 60.0, 0.2),
            ("a window by day", 0.15, 30.0, 0.2),
            ("a wall of windows", 0.3, 20.0, 0.2),
            ("half of it bright", 0.5, 10.0, 0.2),
            ("a lamp, and half of it dark", 0.015, 100.0, 0.55),
            ("nearly all dark", 0.03, 100.0, 0.85),
            ("nearly all dark, with a window", 0.05, 300.0, 0.85),
        ];
        let mut bad = 0;
        for (name, often, bright, black) in rooms {
            let mut looks = |level: f32| -> Vec<ID3D12Resource> {
                (0..61)
                    .map(|_| {
                        let mut one = || if chance() < often { bright } else if chance() < black { 0.0 } else { 0.3 + 1.4 * chance() };
                        let word = |v: f32| if v > 0.0 { fine(v * level) } else { 0 };
                        card.input(&bytes(&(0..PROBES * 64).flat_map(|_| [word(one()), 1f32.to_bits()]).collect::<Vec<u32>>()))
                    })
                    .collect()
            };
            let (lit, dark) = (looks(0.1), looks(0.025));
            // (The whole time for the two that are asked for by name.)
            let still = if ["a small far lamp", "a small window by day"].contains(&name) { still } else { 500 };
            let rest: Vec<Frame> = (0..still).map(|f| (0, true, clock(f), None)).collect();
            let has = run(&rest, 0, &lit);
            let first = has.iter().position(|h| h.times != 0);
            let few = (still / 2..still).map(|f| has[f].due).max();
            println!("{name}: {} switches in {still} frames at rest, the first in frame {first:?}; at most {few:?} probes due of {PROBES}", has[still - 1].times);
            bad += usize::from(first.is_some());
            // And the light of all of it down to a quarter.
            let off: Vec<Frame> = rest[..200].to_vec();
            let has = run(&off, 0, &lit.iter().cycle().take(120).chain(dark.iter().cycle().take(80)).cloned().collect::<Vec<_>>());
            let found = has.iter().position(|h| h.times != 0);
            println!("{name} goes off in frame 120: found in frame {found:?}, {} switches by frame 200", has[199].times);
            assert!(found.is_some_and(|f| (121..150).contains(&f)), "{name}: its switch is found");
        }
        assert_eq!(bad, 0, "a room at rest has no switch");
    }

    /// The pieces keep all the light the title's program gives, however dark the rooms' own mean is: a few bright rays among dark ones
    /// come back as their mean. By our own law most of it is cut there.
    #[test]
    fn the_pieces_keep_the_few_bright_rays() {
        let _one = crate::softdevice::one();
        static TITLE: [&[u8]; 5] = [
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_pick_title.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_list.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_add_title.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_settle_title.dxil")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cache_read_title.dxil")),
        ];
        if TITLE[0].is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        let card = super::super::worldcache::tests::Card::software();
        let bytes = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_le_bytes()).collect() };
        let at = |buffer: &mut [u32], byte: usize, v: &[f32]| v.iter().enumerate().for_each(|(k, v)| buffer[byte / 4 + k] = v.to_bits());
        let mut camera = vec![0u32; 72];
        at(&mut camera, 8, &[0.1, 0.0]);
        at(&mut camera, 16, &[1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0]);
        at(&mut camera, 68, &[64.0, 64.0]);
        let mut globals = vec![0u32; 256];
        at(&mut globals, 944, &[100.1, 50.1, 3.1]);
        let records = [32 | 32 << 13, 2.0f32.to_bits(), 128 | 128 << 8 | 255 << 16];
        let mut sky = vec![0u32; SKY_BYTES as usize / 4];
        // The rooms' mean: a hundredth of what the rays bring.
        at(&mut sky, 2048 + 16, &[0.01, 0.01, 0.01, 1.0]);
        at(&mut sky, 2048 + 52, &[1000.0]);
        let stencil: Vec<u32> = (0..64 * 64).flat_map(|_| [0u32, 8]).collect();
        let stencil = card.texture(64, 64, DXGI_FORMAT_R32G32_UINT, 8, &bytes(&stencil), false);
        let inputs = [(P_CAMERA, bytes(&camera)), (P_K_NOW, bytes(&[4f32, 0.25, 4.0, 0.25].map(f32::to_bits))), (P_RECORDS, bytes(&records)), (P_GLOBALS, bytes(&globals)), (P_SKY, bytes(&sky))];
        let (cpu, table) = card.pass.table(&card.device);
        let word = |v: f32| (v * 64.0) as u32 * (1 | 1 << 9 | 1 << 18) | 18 << 27;
        let light = |w: u32| (w & 511) as f32 * 2f32.powi((w >> 27) as i32 - 24);
        // One ray in eight brings 7, the others a sixteenth.
        let words: Vec<u32> = (0..64).flat_map(|i| [word(if (i + i / 8) % 8 == 0 { 7.0 } else { 0.0625 }), 1f32.to_bits()]).collect();
        let brought = (0..64).map(|i| light(words[2 * i])).sum::<f32>() / 64.0;
        // (`exposure`: the picture the title's filter reads, for the weight; none: a null view.)
        let kept = |code: [&[u8]; 5], exposure: Option<[f32; 4]>| -> f32 {
            let exposure = exposure.map(|v| card.texture(1, 1, rayweight::FORMAT, 16, &bytes(&v.map(f32::to_bits)), false));
            let buffers: Vec<_> = inputs.iter().map(|(p, b)| (*p, card.buffer(b))).collect();
            let (tree, target) = (card.buffer(&vec![0u8; 6 << 20]), card.buffer(&bytes(&words)));
            let passes = code.map(|c| crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, c).expect("the program"));
            // SAFETY: an open list; live buffers.
            unsafe {
                card.device.CreateShaderResourceView(&stencil, Some(&srv(DXGI_FORMAT_R32G32_UINT, 0)), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + card.pass.step as usize });
                let at = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + (rayweight::SLOT * card.pass.step) as usize };
                card.device.CreateShaderResourceView(exposure.as_ref(), Some(&srv(rayweight::FORMAT, 0)), at);
                let mut views: Vec<(u32, u64)> = buffers.iter().map(|b| (b.0, b.1.GetGPUVirtualAddress())).collect();
                views.extend([(P_WORDS, target.GetGPUVirtualAddress()), (worldcache::P_TARGET, tree.GetGPUVirtualAddress())]);
                bind(&card.list, &card.pass, table, &views);
                let mut c = [0u32; CONSTANTS as usize];
                (c[C_LAMPS as usize], c[2], c[3], c[4], c[7], c[12], c[18]) = (1, 64, 64, 1, 1, 8, 1);
                c[C_BYTES as usize] = 6 << 20;
                card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, c.as_ptr().cast(), 0);
                card.list.SetComputeRoot32BitConstant(P_G4, 0, G4_FILL);
                for (pass, groups) in passes.iter().zip([1, 1, 1, PIECES, 1]) {
                    card.list.SetPipelineState(pass);
                    card.list.Dispatch(groups, 1, 1);
                    card.uav_barrier();
                }
            }
            card.run();
            card.read(&target, 0, 512).chunks_exact(8).map(|b| light(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))).sum::<f32>() / 64.0
        };
        let (title, ours) = (kept(TITLE, None), kept([CACHE[0], CACHE[1], CACHE[2], CACHE[3], CACHE[4]], None));
        println!("{brought} a ray: the pieces give {title} back with the title's light, {ours} by our own law");
        assert!((title / brought - 1.0).abs() < 0.1 && ours < 0.5 * brought, "{title} and {ours} of {brought}");
        // With `LARP_SWRT_RAY_WEIGHT` as the title's filter has it: the picture's first float, in the scene's units.
        for code in rayweight::CODE {
            let weighed = |exposure| kept([TITLE[0], TITLE[1], code, TITLE[3], TITLE[4]], exposure);
            for nothing in [None, Some([0.0, 2.0, 2.0, 2.0]), Some([f32::NAN, 2.0, 2.0, 2.0]), Some([f32::INFINITY, 2.0, 2.0, 2.0]), Some([-2.0, 2.0, 2.0, 2.0])] {
                assert_eq!(weighed(nothing), title, "every ray counts the same: {nothing:?}");
            }
            let k = 0.05 * 2.0 * 4.0;
            let sums = (0..64).map(|i| light(words[2 * i])).fold((0.0, 0.0), |s, l| (s.0 + l / (1.0 + k * l), s.1 + 1.0 / (1.0 + k * l)));
            let has = weighed(Some([2.0, 0.0, -7.0, 900.0]));
            println!("weighed: {has}, by the filter's rule {}", sums.0 / sums.1);
            assert!((has / (sums.0 / sums.1) - 1.0).abs() < 0.12 && has < 0.5 * title, "{has} for {}", sums.0 / sums.1);
        }
    }

    /// On the card: two probes on one piece of a room's floor give it their light, and both take the mean of it; in the frames that
    /// are not the piece's turn neither is traced and what the rays' buffer holds for them does not count.
    #[test]
    #[ignore = "needs a card"]
    fn the_surfaces_keep_the_rooms_light() {
        let card = super::super::worldcache::tests::Card::new();
        let bytes = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_le_bytes()).collect() };
        let at = |buffer: &mut [u32], byte: usize, v: &[f32]| v.iter().enumerate().for_each(|(k, v)| buffer[byte / 4 + k] = v.to_bits());
        let mut camera = vec![0u32; 72];
        at(&mut camera, 8, &[0.1, 0.0]);
        at(&mut camera, 16, &[1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0]);
        at(&mut camera, 68, &[64.0, 64.0]);
        let mut globals = vec![0u32; 256];
        at(&mut globals, 944, &[100.1, 50.1, 3.1]);
        let up = 128 | 128 << 8 | 255 << 16;
        let records = [32 | 32 << 13, 2.0f32.to_bits(), up, 33 | 32 << 13, 2.0f32.to_bits(), up];
        let mut sky = vec![0u32; SKY_BYTES as usize / 4];
        at(&mut sky, 2048 + 52, &[1000.0]);
        let sky = card.buffer(&bytes(&sky));
        let tree = card.buffer(&vec![0u8; 6 << 20]);
        let inside = 8u32;
        let stencil: Vec<u32> = (0..64 * 64).flat_map(|_| [0u32, inside]).collect();
        let stencil = card.texture(64, 64, DXGI_FORMAT_R32G32_UINT, 8, &bytes(&stencil), false);
        let buffers = [
            (P_CAMERA, card.buffer(&bytes(&camera))),
            (P_K_NOW, card.buffer(&bytes(&[1f32.to_bits(); 4]))),
            (P_RECORDS, card.buffer(&bytes(&records))),
            (P_GLOBALS, card.buffer(&bytes(&globals))),
        ];
        let passes = CACHE.map(|code| crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, code).expect("the program"));
        let (cpu, table) = card.pass.table(&card.device);
        let e5 = |v: f32| -> u32 { (v * 64.0) as u32 * (1 | 1 << 9 | 1 << 18) | 18 << 27 };
        let light = |w: u32| (w & 511) as f32 * 2f32.powi((w >> 27) as i32 - 24);
        // A frame, the probes' rays all with the light given: how many were picked, and what each probe's first ray has after it.
        let filled = |value: u32, gives: [f32; 2], stencil: &ID3D12Resource, fill: u32| -> (u32, Vec<f32>) {
            let words: Vec<u32> = gives.iter().flat_map(|&v| (0..64).flat_map(move |_| [e5(v), 1000f32.to_bits()])).collect();
            let target = card.buffer(&bytes(&words));
            // SAFETY: an open list; live buffers.
            unsafe {
                card.device.CreateShaderResourceView(stencil, Some(&srv(DXGI_FORMAT_R32G32_UINT, 0)), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + card.pass.step as usize });
                let mut views: Vec<(u32, u64)> = buffers.iter().map(|b| (b.0, b.1.GetGPUVirtualAddress())).collect();
                views.extend([(P_WORDS, target.GetGPUVirtualAddress()), (P_SKY, sky.GetGPUVirtualAddress()), (worldcache::P_TARGET, tree.GetGPUVirtualAddress())]);
                bind(&card.list, &card.pass, table, &views);
                let mut c = [0u32; CONSTANTS as usize];
                (c[0], c[C_LAMPS as usize], c[2], c[3], c[4], c[7], c[12], c[18]) = (value, 1, 64, 64, 2, 1, inside, 1);
                c[C_BYTES as usize] = 6 << 20;
                card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, c.as_ptr().cast(), 0);
                card.list.SetComputeRoot32BitConstant(P_G4, fill, G4_FILL);
                for (pass, groups) in passes.iter().zip([1, 1, 2, PIECES, 2]) {
                    card.list.SetPipelineState(pass);
                    card.list.Dispatch(groups, 1, 1);
                    card.uav_barrier();
                }
            }
            card.run();
            let word = |b: Vec<u8>, k: usize| u32::from_le_bytes([b[k], b[k + 1], b[k + 2], b[k + 3]]);
            let picked = word(card.read(&sky, SKY_BYTES - 16 - traced::LISTED * 4, 4), 0);
            let after = card.read(&target, 0, 1024);
            (picked, [0, 21, 64, 127].map(|k| light(word(after.clone(), k * 8))).to_vec())
        };
        let frame_of = |value: u32, gives: [f32; 2], stencil: &ID3D12Resource| filled(value, gives, stencil, 0);
        let frame = |value: u32, gives: [f32; 2]| frame_of(value, gives, &stencil);
        let near = |got: &[f32], want: f32| assert!(got.iter().all(|v| (v - want).abs() < 0.03 * want), "{got:?}, not {want}");
        let (picked, got) = frame(0, [1.0, 3.0]);
        assert_eq!(picked, 2, "a piece that holds nothing is traced at once");
        near(&got, 2.0);
        // A ray budget of one probe for two: a turn is two frames.
        let (a, b) = (frame(1, [6.0, 6.0]), frame(2, [6.0, 6.0]));
        assert_eq!(a.0 + b.0, 2, "in one of two frames both are traced: {a:?} {b:?}");
        near(&b.1, 4.0);
        if a.0 == 0 {
            near(&a.1, 2.0);
        }
        let moving_of = || card.texture(64, 64, DXGI_FORMAT_R32G32_UINT, 8, &bytes(&(0..64 * 64).flat_map(|_| [0u32, inside | 1]).collect::<Vec<_>>()), false);
        // A share of a half, asked for.
        let held = b.1[0];
        let got: Vec<_> = (6..8).map(|v| filled(v, [6.0, 6.0], &stencil, 2)).collect();
        near(&got[1].1, (held + 6.0) / 2.0);
        // On something that moves both have places beside the one of the surfaces, and their own light.
        let (picked, got) = frame_of(8, [2.0, 6.0], &moving_of());
        assert_eq!(picked, 2);
        assert_eq!(got, [2.0, 2.0, 6.0, 6.0]);
    }

    /// The places' programs that walk the tree, for waves of 4.
    static FIGURE_SMALL: [&[u8]; 2] = [include_bytes!(concat!(env!("OUT_DIR"), "/figure_home_small.dxil")), include_bytes!(concat!(env!("OUT_DIR"), "/figure_join_small.dxil"))];

    /// What moves in a room, and surfaces beside it, over frames: a probe is its pixel, whether it moves, and its light.
    struct Moving {
        card: super::super::worldcache::tests::Card,
        cache: [ID3D12PipelineState; 5],
        figure: [ID3D12PipelineState; 9],
        table: u64,
        views: Vec<(u32, ID3D12Resource)>,
        _stencil: ID3D12Resource,
        sky: ID3D12Resource,
        tree: ID3D12Resource,
        bytes: u32,
        probes: u32,
        way: Figure,
    }
    impl Moving {
        fn new(probes: &[(u32, u32, bool)], walls: &[f32]) -> Moving {
            Moving::whole_to(24.0, probes, walls)
        }
        /// The tree's words of [`Moving::new`] with nothing missing within `whole` metres. `walls`: planes across x, so far from the
        /// camera; they reach a metre to every side of what stands two metres off.
        fn tree(whole: f32, walls: &[f32]) -> Vec<u32> {
            // The tree is about a place a quarter of a metre beside the camera; a wall far behind it is always there.
            let quad = |x: f32| {
                let p = |y: f32, z: f32| [x + 0.25, y, z];
                [[p(1.0, -1.0), p(3.0, -1.0), p(3.0, 1.0)], [p(1.0, -1.0), p(3.0, 1.0), p(1.0, 1.0)]]
            };
            let walls: Vec<tree::Triangle> = walls.iter().chain(&[-20.0]).flat_map(|&x| quad(x)).collect();
            let mut w = tree::structure(&walls, true).expect("a tree");
            let mut all = vec![0u32; (crate::swrt::TOP_AT + crate::swrt::TOP_BYTES) as usize / 4];
            all.resize(all.len().next_multiple_of(64), 0);
            let root = w.placed(all.len() as u64 * 4);
            let one = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
            let mut t = tree::top(&[tree::Instance { bounds: w.bounds, into: one, root, room: 0, run: 0, mask: tree::EVERY, person: false, car: false }]).expect("a top level");
            let mut head = tree::header(t.placed(crate::swrt::TOP_AT), walls.len() as u32, 1, [99.85, 50.1, 3.1], 24.0);
            head[tree::WHOLE] = whole.to_bits();
            all[..head.len()].copy_from_slice(&head);
            all[crate::swrt::TOP_AT as usize / 4..][..t.words.len()].copy_from_slice(&t.words);
            all.extend(w.words);
            all
        }
        fn whole_to(whole: f32, probes: &[(u32, u32, bool)], walls: &[f32]) -> Moving {
            Moving::on(super::super::worldcache::tests::Card::software(), FIGURE_SMALL, whole, probes, walls)
        }
        /// With the programs of the title's light, `away` metres off, and what moves lit by `way`.
        fn titles(way: Figure, away: f32, probes: &[(u32, u32, bool)], walls: &[f32]) -> Moving {
            let mut one = Moving::whole_to(24.0, probes, walls);
            let pso = |k: usize| crate::pipeline::ours_compute(&one.card.device, &one.card.pass.root, &one.card.pass.root_bytes, title::CODE[k]).expect("the program");
            let (pick, places, read, light, add, settle, told, settled) = (pso(2), pso(3), pso(4), pso(5), pso(6), pso(7), pso(8), pso(9));
            (one.cache[0], one.cache[4], one.cache[2], one.cache[3]) = (pick, read, add, settle);
            (one.figure[0], one.figure[8], one.figure[5], one.figure[6]) = (places, light, told, settled);
            one.way = way;
            let records: Vec<u8> = probes.iter().flat_map(|&(x, y, _)| [x | y << 13, away.to_bits(), 128 | 90 << 8 | 128 << 16]).flat_map(u32::to_le_bytes).collect();
            one.views.iter_mut().find(|v| v.0 == P_RECORDS).expect("the records").1 = one.card.buffer(&records);
            one
        }
        /// `walks`: the two programs that walk the tree, for the waves `card` has.
        fn on(card: super::super::worldcache::tests::Card, walks: [&[u8]; 2], whole: f32, probes: &[(u32, u32, bool)], walls: &[f32]) -> Moving {
            let bytes = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_le_bytes()).collect() };
            let at = |buffer: &mut [u32], byte: usize, v: &[f32]| v.iter().enumerate().for_each(|(k, v)| buffer[byte / 4 + k] = v.to_bits());
            let mut camera = vec![0u32; 72];
            at(&mut camera, 8, &[0.1, 0.0]);
            at(&mut camera, 16, &[1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0]);
            at(&mut camera, 68, &[64.0, 64.0]);
            let mut globals = vec![0u32; 256];
            at(&mut globals, 944, &[100.1, 50.1, 3.1]);
            let mut sky = vec![0u32; SKY_BYTES as usize / 4];
            at(&mut sky, 2048 + 52, &[1000.0]);
            // Towards the camera, and by turns a little to either side.
            let records: Vec<u32> = probes.iter().flat_map(|&(x, y, _)| [x | y << 13, 2.0f32.to_bits(), [128, 90, 166][(x % 3) as usize] | 5 << 8 | 128 << 16]).collect();
            let mut marks = vec![0u32; 64 * 64 * 2];
            for &(x, y, moves) in probes {
                marks[(y * 64 + x) as usize * 2 + 1] = 8 | u32::from(moves);
            }
            let mut all = Moving::tree(whole, walls);
            all.resize(8 << 18, 0);
            let stencil = card.texture(64, 64, DXGI_FORMAT_R32G32_UINT, 8, &bytes(&marks), false);
            let (cpu, table) = card.pass.table(&card.device);
            // SAFETY: the table's second view; a live texture.
            unsafe { card.device.CreateShaderResourceView(&stencil, Some(&srv(DXGI_FORMAT_R32G32_UINT, 0)), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + card.pass.step as usize }) };
            let pso = |code: &[u8]| crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, code).expect("the program");
            let mut figure = FIGURE;
            (figure[1], figure[7]) = (walks[0], walks[1]);
            Moving {
                cache: [CACHE[0], CACHE[1], CACHE[2], CACHE[3], CACHE[4]].map(pso),
                figure: figure.map(pso),
                table,
                views: vec![(P_CAMERA, card.buffer(&bytes(&camera))), (P_K_NOW, card.buffer(&bytes(&[1f32.to_bits(); 4]))), (P_RECORDS, card.buffer(&bytes(&records))), (P_GLOBALS, card.buffer(&bytes(&globals)))],
                _stencil: stencil,
                sky: card.buffer(&bytes(&sky)),
                tree: card.buffer(&bytes(&all)),
                bytes: all.len() as u32 * 4,
                probes: probes.len() as u32,
                way: Figure::Places,
                card,
            }
        }
        fn set(&self, frame: u32, words: &ID3D12Resource) {
            let l = &self.card.list;
            // SAFETY: an open list; live buffers.
            unsafe {
                let mut views: Vec<(u32, u64)> = self.views.iter().map(|b| (b.0, b.1.GetGPUVirtualAddress())).collect();
                views.extend([(P_WORDS, words.GetGPUVirtualAddress()), (P_SKY, self.sky.GetGPUVirtualAddress()), (worldcache::P_TARGET, self.tree.GetGPUVirtualAddress())]);
                bind(l, &self.card.pass, self.table, &views);
                let mut c = [0u32; CONSTANTS as usize];
                (c[0], c[C_LAMPS as usize], c[2], c[3], c[4], c[7], c[12], c[18], c[C_BYTES as usize]) = (frame, 1, 64, 64, self.probes, 1, 8, 1, self.bytes);
                l.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, c.as_ptr().cast(), 0);
                l.SetComputeRoot32BitConstant(P_G4, 0, G4_FILL);
            }
        }
        /// A frame with a budget of one probe for the surfaces: the probes traced, which alone got the light of `gives`, and what each
        /// has in the end in its first and last ray.
        fn frame(&self, frame: u32, gives: &dyn Fn(u32) -> f32) -> (Vec<u32>, Vec<[f32; 2]>) {
            let (card, pass) = (&self.card, &self.card.pass);
            let l = &card.list;
            let list7: ID3D12GraphicsCommandList7 = l.cast().expect("barriers");
            let wait = || wait(&list7, SHADED, SHADED);
            let word = |b: &[u8], k: usize| u32::from_le_bytes([b[k], b[k + 1], b[k + 2], b[k + 3]]);
            let bytes = |w: Vec<u32>| -> Vec<u8> { w.iter().flat_map(|w| w.to_le_bytes()).collect() };
            let none = card.buffer(&vec![0u8; self.probes as usize * 512]);
            self.set(frame, &none);
            // SAFETY: an open list with all bound.
            unsafe {
                if self.way == Figure::Places {
                    picks(l, &self.figure, (&self.figure[0], &self.figure[3]), (1, u64::from(self.probes)), Figure::Places, (&pass.trace.args, none.GetGPUVirtualAddress()), &wait, &|read| histfill::use_list(&list7, &pass.trace.args, read));
                } else {
                    for k in [0, 1] {
                        l.SetPipelineState(&self.cache[k]);
                        l.Dispatch(self.probes.div_ceil(64), 1, 1);
                        wait();
                    }
                }
            }
            card.run();
            let lists = SKY_BYTES - 16 - traced::LISTED * 4;
            let n = word(&card.read(&self.sky, lists, 4), 0);
            let traced: Vec<u32> = card.read(&self.sky, lists + 16, u64::from(n) * 4).chunks_exact(4).map(|b| word(b, 0)).collect();
            // (R9G9B9E5. What was not traced holds what no one may take.)
            let e5 = |v: f32| -> u32 {
                let e = v.log2().floor() as i32 + 1;
                (v / 2f32.powi(e - 9)).round().min(511.0) as u32 * (1 | 1 << 9 | 1 << 18) | ((e + 15) as u32) << 27
            };
            let words = (0..self.probes).flat_map(|p| [if traced.contains(&p) { e5(gives(p)) } else { e5(30000.0) }, 1000f32.to_bits()].repeat(64)).collect();
            let words = card.buffer(&bytes(words));
            self.set(frame, &words);
            // SAFETY: as above.
            unsafe {
                l.SetPipelineState(&self.cache[2]);
                l.Dispatch(n, 1, 1);
                let of_figure = |k: usize, at: u64| {
                    l.SetPipelineState(&self.figure[k]);
                    l.ExecuteIndirect(&pass.trace.dispatch, 1, &pass.trace.args, at, None, 0);
                };
                let places = self.way == Figure::Places;
                if places {
                    of_figure(5, FIGURE_ARGS[0]);
                }
                wait();
                l.SetPipelineState(&self.cache[3]);
                l.Dispatch(PIECES, 1, 1);
                if places {
                    l.SetPipelineState(&self.figure[6]);
                    l.Dispatch(PLACES / 64, 1, 1);
                }
                wait();
                l.SetPipelineState(&self.cache[4]);
                l.Dispatch(self.probes, 1, 1);
                if places {
                    of_figure(7, FIGURE_ARGS[1]);
                    wait();
                    of_figure(8, FIGURE_ARGS[2]);
                }
            }
            card.run();
            let got = card.read(&words, 0, u64::from(self.probes) * 512);
            let light = |w: u32| (w & 511) as f32 * 2f32.powi((w >> 27) as i32 - 24);
            (traced, (0..self.probes as usize).map(|p| [0, 63].map(|r| light(word(&got, p * 512 + r * 8)))).collect())
        }
    }
    impl Moving {
        /// Another tree in the place of the one there; what is kept behind it stays.
        fn built(&self, whole: f32, walls: &[f32]) {
            let new: Vec<u8> = Moving::tree(whole, walls).iter().flat_map(|w| w.to_le_bytes()).collect();
            assert!(new.len() as u64 <= u64::from(self.bytes) - crate::swrt::KEPT_BYTES);
            let up = self.card.input(&new);
            let list7: ID3D12GraphicsCommandList7 = self.card.list.cast().expect("barriers");
            wait(&list7, SHADED, COPIED_TO);
            // SAFETY: an open list; both live until it has run, and as long as is copied.
            unsafe { self.card.list.CopyBufferRegion(&self.tree, 0, &up, 0, new.len() as u64) };
            wait(&list7, COPIED_TO, SHADED);
            self.card.run();
        }
        /// A frame in which our rays do not run (`ease`), after a trace that gave every probe the light `gives`: every ray's words
        /// before and after it, and all the figures' words in the tree's buffer.
        fn eased(&self, frame: u32, step: Step, gives: u32) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
            let had: Vec<u8> = [gives, 7f32.to_bits()].repeat(64 * self.probes as usize).iter().flat_map(|w| w.to_le_bytes()).collect();
            let words = self.card.buffer(&had);
            let list7: ID3D12GraphicsCommandList7 = self.card.list.cast().expect("barriers");
            self.set(frame, &words);
            // SAFETY: an open list with all bound.
            unsafe {
                ease::passes(&self.card.list, &self.cache, step, u64::from(self.probes), &|| self.card.list.Dispatch(self.probes, 1, 1), &|| wait(&list7, SHADED, SHADED));
            }
            self.card.run();
            let places = self.card.read(&self.tree, u64::from(self.bytes) - PICKS_BACK + FIGURE_BEHIND, 64 + u64::from(MOVERS + 384 + 256) * 4 + u64::from(PLACES) * 236);
            (had, self.card.read(&words, 0, u64::from(self.probes) * 512), places)
        }
    }
    /// Probes on what moves, two metres off: columns a sixteenth of a metre apart, six rows, four columns in a cell of a quarter of a metre.
    fn a_crowd(columns: std::ops::Range<u32>) -> Vec<(u32, u32, bool)> {
        (27..33).flat_map(|y| columns.clone().map(move |x| (x, y, true))).collect()
    }

    /// On the software device: a wall through a place's cell, and what stands on its two sides with thirty times the light on one.
    /// Each has the light of its own side from the first frame on, those not traced too; without the wall the two are mixed.
    #[test]
    fn no_light_goes_through_a_wall_between_places() {
        let _one = crate::softdevice::one();
        if FIGURE.iter().chain(&FIGURE_SMALL).any(|c| c.is_empty()) {
            eprintln!("built without a dxc; skipped");
            return;
        }
        walls_part_places(&|crowd, walls| Moving::new(crowd, walls));
    }
    /// The same with the cards' own programs, for waves of 32, which the software device cannot run; and the wall that comes later.
    #[test]
    #[ignore = "needs a card with waves of 32: cargo test --release -p larp-gpu --lib -- --ignored the_cards_places"]
    fn the_cards_places_are_parted_by_walls() {
        let on = |whole: f32, crowd: &[(u32, u32, bool)], walls: &[f32]| Moving::on(super::super::worldcache::tests::Card::new(), [FIGURE[1], FIGURE[7]], whole, crowd, walls);
        walls_part_places(&|crowd, walls| on(24.0, crowd, walls));
        a_wall_comes_later(&|crowd| on(1.0, crowd, &[]));
    }
    fn walls_part_places(new: &dyn Fn(&[(u32, u32, bool)], &[f32]) -> Moving) {
        let crowd = a_crowd(24..46);
        // (The wall stands at the 34th column's far edge.)
        let gives = |p: u32| if crowd[p as usize].0 < 34 { 1.0 } else { 30.0 };
        let walled = new(&crowd, &[0.13]);
        for frame in 200..206 {
            let (traced, got) = walled.frame(frame, &gives);
            println!("frame {frame}: {} of {} traced", traced.len(), crowd.len());
            assert!(frame == 200 || traced.len() < crowd.len() / 3, "{}", traced.len());
            for (p, got) in got.iter().enumerate() {
                let want = gives(p as u32);
                assert!(got.iter().all(|v| (v - want).abs() < 0.03 * want), "frame {frame}, probe {p} at {:?}: {got:?}, not {want}", crowd[p]);
            }
        }
        let open = new(&crowd, &[]);
        let (_, got) = open.frame(200, &gives);
        let near = crowd.iter().position(|c| c.0 == 33).expect("a probe beside where the wall was");
        assert!(got[near][0] > 3.0, "the test sees light that is let through: {:?}", got[near]);
    }

    /// On the software device: the wall is not built yet, and the tree says so by how far it is whole. No probe takes another's light
    /// then, those behind the wall's place least of all; and with the wall there the places are as in a tree that was whole at once.
    #[test]
    fn places_do_not_see_through_what_is_not_built_yet() {
        let _one = crate::softdevice::one();
        if FIGURE.iter().chain(&FIGURE_SMALL).any(|c| c.is_empty()) {
            eprintln!("built without a dxc; skipped");
            return;
        }
        a_wall_comes_later(&|crowd| Moving::whole_to(1.0, crowd, &[]));
    }
    /// `new`: a room whose tree is whole to a metre and has no wall yet.
    fn a_wall_comes_later(new: &dyn Fn(&[(u32, u32, bool)]) -> Moving) {
        let crowd = a_crowd(24..46);
        let gives = |p: u32| if crowd[p as usize].0 < 34 { 1.0 } else { 30.0 };
        let own = |frame: u32, got: &[[f32; 2]]| {
            for (p, got) in got.iter().enumerate() {
                let want = gives(p as u32);
                assert!(got.iter().all(|v| (v - want).abs() < 0.03 * want), "frame {frame}, probe {p} at {:?}: {got:?}, not {want}", crowd[p]);
            }
        };
        // (They stand two metres off: whole to one, nothing is known about them.)
        let room = new(&crowd);
        for frame in 200..206 {
            let (traced, got) = room.frame(frame, &gives);
            println!("frame {frame}: {} of {} traced", traced.len(), crowd.len());
            own(frame, &got);
        }
        room.built(24.0, &[0.13]);
        let mut last = 0;
        for frame in (206..344).step_by(6) {
            let (traced, got) = room.frame(frame, &gives);
            own(frame, &got);
            last = traced.len();
        }
        println!("whole, 132 frames later: {last} of {} traced", crowd.len());
        assert!(last < crowd.len() / 3, "each side found its place again: {last} traced");
    }

    /// On the software device: in the frames before our rays start and after they stopped what moves has the trace's light to the bit,
    /// as with the rays off, and the places are not touched; when the rays are back the places give their light again.
    #[test]
    fn without_the_rays_what_moves_is_as_with_them_off() {
        let _one = crate::softdevice::one();
        if FIGURE.iter().chain(&FIGURE_SMALL).any(|c| c.is_empty()) {
            eprintln!("built without a dxc; skipped");
            return;
        }
        let still = [(4, 30, false), (8, 30, false)];
        let probes: Vec<_> = a_crowd(31..38).into_iter().chain(still).collect();
        let moving = (probes.len() - still.len()) * 512;
        let room = Moving::new(&probes, &[]);
        // (R9G9B9E5: 0.75 and 6.)
        let (low, high) = (384 * (1 | 1 << 9 | 1 << 18) | 15 << 27, 384 * (1 | 1 << 9 | 1 << 18) | 18 << 27);
        for step in [Step::Plain, Step::Seed, Step::Seed] {
            let (had, got, places) = room.eased(190, step, low);
            assert!(had == got, "{step:?}: the trace's light stays");
            assert!(places.iter().all(|b| *b == 0), "{step:?}: no place before the rays run");
        }
        for frame in 200..206 {
            room.frame(frame, &|_| 1.0);
        }
        let before = room.eased(206, Step::Plain, high).2;
        for step in [Step::Fade(255), Step::Fade(128), Step::Fade(1), Step::Seed] {
            let (had, got, places) = room.eased(207, step, high);
            assert!(had[..moving] == got[..moving], "{step:?}: what moves has the trace's light");
            assert_eq!(had[moving..] == got[moving..], step == Step::Seed, "{step:?}: the surfaces fade");
            assert!(places == before, "{step:?}: the places are left alone");
        }
        // (The surfaces' pieces took the trace's light meanwhile; the places their own again.)
        for frame in 208..214 {
            let (traced, got) = room.frame(frame, &|_| 1.0);
            assert!(!traced.is_empty());
            assert!(got[..moving / 512].iter().flatten().all(|v| (v - 1.0).abs() < 0.03), "frame {frame}: {got:?}");
        }
    }

    /// On the software device: more partitions in a cell than it has places. What finds none keeps rays of its own, never another's light.
    #[test]
    fn what_has_no_place_keeps_its_own_rays() {
        let _one = crate::softdevice::one();
        if FIGURE.iter().chain(&FIGURE_SMALL).any(|c| c.is_empty()) {
            return;
        }
        let crowd = a_crowd(26..46);
        // (Six in a cell.)
        let away = 1.25;
        let walls: Vec<f32> = (26..45).map(|x| ((x as f32 + 1.0) / 32.0 - 1.0) * away).collect();
        let one = Moving::titles(Figure::Places, away, &crowd, &walls);
        let gives = |p: u32| 2f32.powi(crowd[p as usize].0 as i32 % 5);
        // (From the first frame on, in which not every side of the cell has its place yet.)
        for frame in 200..205 {
            let (traced, got) = one.frame(frame, &gives);
            for (p, got) in got.iter().enumerate() {
                let want = gives(p as u32);
                assert!(got.iter().all(|v| (v - want).abs() < 0.03 * want), "frame {frame}, {:?}: {got:?}, not {want}", crowd[p]);
            }
            println!("frame {frame}: {} of {} traced", traced.len(), crowd.len());
            assert!(traced.len() >= 3 * 6, "three columns without a place: {} traced", traced.len());
        }
    }

    /// On the software device, with the title's light: more probes on what moves than have rays of their own in a frame, by either way.
    /// They take turns: none is black meanwhile, and after a round each has had its own light.
    #[test]
    fn what_moves_takes_turns_and_none_stays_black() {
        let _one = crate::softdevice::one();
        if title::CODE.iter().chain(&FIGURE).chain(&FIGURE_SMALL).any(|c| c.is_empty()) {
            return;
        }
        let crowd: Vec<_> = (14..50).flat_map(|y| (14..50).map(move |x| (x, y, true))).collect();
        let gives = |p: u32| 2f32.powi(crowd[p as usize].0 as i32 % 5);
        // (A wall behind each column, five or six in a cell: more than it has places.)
        let away = 1.5;
        let walls: Vec<f32> = (14..50).map(|x| ((x as f32 + 1.0) / 32.0 - 1.0) * away).collect();
        for (way, walls, most) in [(Figure::Own, vec![], 1024), (Figure::Places, walls, 384)] {
            let one = Moving::titles(way, away, &crowd, &walls);
            let mut had = vec![false; crowd.len()];
            let mut frames = 0;
            for frame in 200..212 {
                let (traced, got) = one.frame(frame, &gives);
                assert!(traced.len() <= most, "{way:?}, frame {frame}: {} traced", traced.len());
                for (p, got) in got.iter().enumerate() {
                    let kept = got.iter().all(|v| *v > 20000.0);
                    assert!(kept || got.iter().all(|v| (v - gives(p as u32)).abs() < 0.03 * gives(p as u32)), "{way:?}, frame {frame}, {:?}: {got:?}", crowd[p]);
                    had[p] |= !kept;
                }
                frames += 1;
                println!("{way:?}, frame {frame}: {} of {} traced, {} have had light", traced.len(), crowd.len(), had.iter().filter(|h| **h).count());
                if had.iter().all(|h| *h) {
                    break;
                }
            }
            assert!(had.iter().all(|h| *h), "{way:?}: {} still wait after {frames} frames", had.iter().filter(|h| !**h).count());
        }
    }

    /// On the software device: a lamp's switch shows on what moves as fast as on the surfaces, whose turn is four frames here; and
    /// with nothing that moves nothing is dispatched for it.
    #[test]
    fn what_moves_follows_a_lamp_as_the_surfaces_do() {
        let _one = crate::softdevice::one();
        if FIGURE.iter().chain(&FIGURE_SMALL).any(|c| c.is_empty()) {
            return;
        }
        let still = [(4, 30, false), (8, 30, false), (12, 30, false), (16, 30, false)];
        let probes: Vec<_> = a_crowd(31..38).into_iter().chain(still).collect();
        let room = Moving::new(&probes, &[]);
        let mean = |got: &[[f32; 2]]| got.iter().map(|g| g[0]).sum::<f32>() / got.len() as f32;
        for frame in 200..260 {
            room.frame(frame, &|_| 1.0);
        }
        for frame in 260..284 {
            let (_, got) = room.frame(frame, &|_| 3.0);
            let (moving, surfaces) = got.split_at(probes.len() - 4);
            let (moving, surfaces) = (mean(moving), mean(surfaces));
            println!("frame {frame}: {moving:.3} on what moves, {surfaces:.3} on surfaces");
            assert!((moving - surfaces).abs() < 0.12 * surfaces, "frame {frame}: {moving} against {surfaces}");
        }
        let empty = Moving::new(&still, &[]);
        empty.frame(200, &|_| 1.0);
        let args = empty.card.read(&empty.card.pass.trace.args, 64, 36);
        let groups: Vec<u32> = args.chunks_exact(12).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        assert_eq!(groups, [0, 0, 0]);
    }

    /// The places' words lie between the surfaces' picks and the records of how even the light is.
    #[test]
    fn the_places_fit_where_nothing_else_is() {
        let text = include_str!("../swrt_figure.hlsli");
        assert!(text.contains("FIGURE_SLOTS = 1024;") && text.contains("FIGURE_SLOT = 236;") && text.contains("FIGURE_USED = 256;"));
        assert!(include_str!("../swrt_cache.hlsli").contains("FIGURE_PICKED = 384;") && MOVERS == 4096);
        let end = 32768 * 128 + FIGURE_BEHIND + 64 + u64::from(MOVERS) * 4 + 384 * 4 + 256 * 4 + u64::from(PLACES) * 236;
        // (And the spare words behind them, `SPARE_AT`.)
        assert!(end <= crate::swrt::KEPT_BYTES - crate::swrt::EVEN_BYTES - 64, "{end}");
    }
}
