//! The shade of vehicles and, with `2`, people on what is about them, by formula (`LARP_BODY_SHADE`, off): with the normal and
//! the simple light alike, by day and by night, in rooms and outside.
//!
//! No ray of ours meets a vehicle but on its side in view, and the simple light meets none. Here the title's own list says
//! where each stands this frame and how large it is (`crate::bodies`), and the share of its surroundings that it hides from
//! a surface is worked out in one go. No ray and no frame before has a part in it, so it neither grains nor trails.
//!
//! It joins at one place, behind the title's resolve and our history fill: the light that the picture is lit by next. The
//! title takes the same picture as its history in the frame after, so what was there before the shade is kept and put back
//! right before that frame's resolve: no shade ever gets into the history.
//!
//! With it our probes' rays from other surfaces pass what throws its shade here (`BODY_PASS` in the trace), and the grid they look through
//! is told where a body stands ([`known`]), for as long as it does, so that it is not counted twice.

use super::*;

use crate::bodies::{Body, Found};

pub(super) const SOURCE: &str = include_str!("../screenprobes_bodies.hlsl");
/// The camera's words before the bodies (the shader's `CAMERA`), and a body's bytes.
#[cfg(test)]
const CAMERA: usize = 64;
#[cfg(test)]
const BODY: usize = 64;

/// 0: off, 1: vehicles, 2: people too.
fn asked(value: Option<&str>) -> u8 {
    match value.map(str::trim) {
        Some("1") => 1,
        Some("2") => 2,
        _ => 0,
    }
}
fn level() -> u8 {
    static ON: OnceLock<u8> = OnceLock::new();
    *ON.get_or_init(|| {
        let asked = asked(std::env::var("LARP_BODY_SHADE").ok().as_deref());
        if asked == 0 {
            return 0;
        }
        let why = if !fast() {
            Some("the title's own rays light the picture here")
        } else if !crate::bodies::are_known() {
            Some("not known where this build of the title keeps them")
        } else {
            None
        };
        match why {
            Some(why) => tracing::warn!("bodies' shade: LARP_BODY_SHADE={asked} does nothing: {why}"),
            None => tracing::info!("bodies' shade: vehicles{} shade what is about them by formula (LARP_BODY_SHADE={asked})", if asked == 2 { " and people" } else { "" }),
        }
        if why.is_some() { 0 } else { asked }
    })
}
pub(super) fn on() -> bool {
    level() != 0
}
/// What the trace's text is told: whose picture its rays pass.
pub(super) fn passes() -> impl Iterator<Item = &'static str> {
    ["BODY_PASS", "BODY_PASS_PEOPLE"].into_iter().take(usize::from(level()))
}
/// Whether a dispatch of `hash` is one to put the light back before and to shade behind.
pub(crate) fn wanted(hash: &str) -> bool {
    crate::ambient::PROBES.contains(&hash) && level() != 0 && !simple::flat::on()
}

pub(super) struct Made {
    shade: ID3D12PipelineState,
    back: ID3D12PipelineState,
    known: ID3D12PipelineState,
    forget: ID3D12PipelineState,
}
impl Made {
    pub(super) fn new(device: &ID3D12Device, pass: &Pass) -> windows::core::Result<Made> {
        use windows::core::s;
        let codes = crate::ours::codes(SOURCE, &[s!("shade"), s!("back"), s!("known"), s!("forget")], s!("cs_5_1"))?;
        let pso = |code: &[u8]| crate::pipeline::ours_compute(device, &pass.root, &pass.root_bytes, code);
        Ok(Made { shade: pso(&codes[0])?, back: pso(&codes[1])?, known: pso(&codes[2])?, forget: pso(&codes[3])? })
    }
}
static MADE: OnceLock<Option<Made>> = OnceLock::new();
fn made(device: &ID3D12Device, pass: &Pass) -> Option<&'static Made> {
    MADE.get_or_init(|| Made::new(device, pass).map_err(|e| tracing::error!("bodies' shade: its programs could not be made ({e}); none")).ok()).as_ref()
}
pub(super) fn warm(device: &ID3D12Device, pass: &Pass) {
    if level() != 0 {
        made(device, pass);
    }
}

/// The bytes of what is kept of a picture: a word a tile and a word a pixel.
pub(super) fn kept_bytes(width: u32, height: u32) -> u64 {
    4 * (u64::from(width.div_ceil(8)) * u64::from(height.div_ceil(8)) + u64::from(width) * u64::from(height))
}

/// The resolved light as it was left behind the last resolve.
struct Last {
    light: std::sync::Weak<crate::resource::HostTexture>,
    size: (u32, u32),
    /// Its shade is still in it.
    shaded: bool,
    at: u64,
}
#[derive(Default)]
struct Kept {
    /// The layout that the title has a resolved light in when it reads it as its history: seen first, before anything is shaded.
    read_in: Option<u32>,
    last: Option<Last>,
    /// What was there before the shade, remade as the picture grows.
    buffer: Option<(u64, ID3D12Resource)>,
}
static KEPT: Mutex<Kept> = Mutex::new(Kept { read_in: None, last: None, buffer: None });

/// The layout to take a resolved light from and leave it in. `now`: what the lists so far say; one that no shader reads it in is of a list
/// not submitted yet, and the one seen before holds.
pub(super) fn read_layout(now: Option<u32>, seen: Option<u32>) -> Option<u32> {
    now.filter(|&l| crate::barriers::holds(l, crate::barriers::ACCESS_SHADER_RESOURCE)).or(seen)
}
/// How often the lists said each layout of the light that a resolve was about to read, since the last line of the log.
static LAYOUTS: Mutex<std::collections::BTreeMap<Option<u32>, u32>> = Mutex::new(std::collections::BTreeMap::new());

/// For the log, with the memory's lines; none where nothing is shaded.
pub(crate) fn line() -> Option<String> {
    if !on() {
        return None;
    }
    let looks = crate::bodies::line()?;
    let layouts = std::mem::take(&mut *LAYOUTS.lock().unwrap_or_else(|e| e.into_inner()));
    Some(format!("bodies' shade: {looks}; the light before its resolve was in {}", layouts_said(&layouts)))
}
fn layouts_said(layouts: &std::collections::BTreeMap<Option<u32>, u32>) -> String {
    let each: Vec<String> = layouts.iter().map(|(l, n)| format!("{} ({n} times)", l.map_or("none known".to_owned(), |l| format!("layout {}", l as i32)))).collect();
    if each.is_empty() { "no layout seen".to_owned() } else { each.join(", ") }
}

/// `light` from one layout to another, every shader before it done.
pub(super) fn turned(list7: &ID3D12GraphicsCommandList7, light: &ID3D12Resource, from: u32, to: u32) {
    let access = |l: u32| if l == crate::barriers::LAYOUT_UNORDERED_ACCESS { D3D12_BARRIER_ACCESS_UNORDERED_ACCESS } else { D3D12_BARRIER_ACCESS_SHADER_RESOURCE };
    let t = D3D12_TEXTURE_BARRIER {
        SyncBefore: D3D12_BARRIER_SYNC_ALL_SHADING,
        SyncAfter: D3D12_BARRIER_SYNC_ALL_SHADING,
        AccessBefore: access(from),
        AccessAfter: access(to),
        LayoutBefore: D3D12_BARRIER_LAYOUT(from as i32),
        LayoutAfter: D3D12_BARRIER_LAYOUT(to as i32),
        // SAFETY: borrowed for the call below; not released.
        pResource: unsafe { std::mem::transmute_copy(light) },
        Subresources: D3D12_BARRIER_SUBRESOURCE_RANGE { IndexOrFirstMipLevel: u32::MAX, ..Default::default() },
        Flags: D3D12_TEXTURE_BARRIER_FLAG_NONE,
    };
    let group = D3D12_BARRIER_GROUP { Type: D3D12_BARRIER_TYPE_TEXTURE, NumBarriers: 1, Anonymous: D3D12_BARRIER_GROUP_0 { pTextureBarriers: &t } };
    // SAFETY: an open list; a group pointing at a live barrier of a live texture.
    unsafe { list7.Barrier(&[group]) };
}

fn size_of(light: &ID3D12Resource) -> Option<(u32, u32)> {
    // SAFETY: a live resource.
    let d = unsafe { light.GetDesc() };
    let fits = d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && d.SampleDesc.Count == 1
        && d.Flags.0 & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0 != 0
        && matches!(d.Format, DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_R32_UINT);
    fits.then_some((d.Width as u32, d.Height))
}

/// Before a resolve ([`wanted`]): the light of the frame before as it was without its shade. Whether anything was recorded.
pub(crate) fn before(list: &HostList, views: &Views) -> bool {
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let Some(light) = kept.last.as_ref().and_then(|l| l.light.upgrade()) else { return false };
    let read = views.iter().any(|v| !matches!(v.3, View::Unordered(..) | View::Placed(true, ..)) && texture_of(&v.3).is_some_and(|(_, t)| Arc::ptr_eq(&t, &light)));
    if !read {
        return false;
    }
    let now = list.layout_now(&light);
    *LAYOUTS.lock().unwrap_or_else(|e| e.into_inner()).entry(now).or_default() += 1;
    let layout = read_layout(now, kept.read_in);
    kept.read_in = layout;
    let (Some(layout), Some(last)) = (layout, kept.last.as_mut()) else { return false };
    if !std::mem::take(&mut last.shaded) {
        return false;
    }
    let size = last.size;
    let Some(host) = crate::host::host() else { return false };
    let Some(pass) = pass(&host.device) else { return false };
    let (Some(made), Some((_, buffer)), Ok(list7)) = (made(&host.device, pass), kept.buffer.as_ref(), list.list().cast::<ID3D12GraphicsCommandList7>()) else { return false };
    crate::cardzones::own(list, "layer: bodies' shade, put back");
    let (cpu, table) = pass.table_for(list, &host.device);
    turned(&list7, &light.texture, layout, crate::barriers::LAYOUT_UNORDERED_ACCESS);
    // SAFETY: an open list; the light in the layout just given it; our heap, root signature, program and buffer, live or held by the list.
    unsafe { put_back(&list.list(), &host.device, pass, made, (cpu, table), &light.texture, buffer, size) };
    turned(&list7, &light.texture, crate::barriers::LAYOUT_UNORDERED_ACCESS, layout);
    list.keep(&light.texture);
    list.keep(buffer);
    true
}

/// # Safety
/// An open list; `light` writable by it and `kept` of [`kept_bytes`]; the table one of ours that nothing uses.
#[allow(clippy::too_many_arguments)]
pub(super) unsafe fn put_back(l: &ID3D12GraphicsCommandList, device: &ID3D12Device, pass: &Pass, made: &Made, (cpu, table): (usize, u64), light: &ID3D12Resource, kept: &ID3D12Resource, (width, height): (u32, u32)) {
    // SAFETY: as the function's.
    unsafe {
        device.CreateUnorderedAccessView(light, None::<&ID3D12Resource>, Some(&uav(DXGI_FORMAT_R32_UINT)), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + (3 * pass.step) as usize });
        bind(l, pass, table, &[(P_WORDS, kept.GetGPUVirtualAddress())]);
        l.SetComputeRoot32BitConstants(P_CONSTANTS, 4, [width, height, 0, 0].as_ptr().cast(), 0);
        l.SetPipelineState(&made.back);
        l.Dispatch(width.div_ceil(8), height.div_ceil(8), 1);
    }
}

/// What [`shade`] reads and writes.
pub(super) struct Shaded<'a> {
    pub light: &'a ID3D12Resource,
    pub depth: (&'a ID3D12Resource, DXGI_FORMAT),
    pub stencil: Option<DXGI_FORMAT>,
    pub kept: &'a ID3D12Resource,
    /// The address of [`words`].
    pub given: u64,
    pub bodies: u32,
    pub size: (u32, u32),
}
/// # Safety
/// As [`put_back`]; the depth readable.
pub(super) unsafe fn shade(l: &ID3D12GraphicsCommandList, device: &ID3D12Device, pass: &Pass, made: &Made, (cpu, table): (usize, u64), s: &Shaded) {
    let at = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + (k * pass.step) as usize };
    let (width, height) = s.size;
    // SAFETY: as the function's.
    unsafe {
        device.CreateShaderResourceView(s.depth.0, Some(&srv(s.depth.1, 0)), at(0));
        if let Some(stencil) = s.stencil {
            device.CreateShaderResourceView(s.depth.0, Some(&srv(stencil, 1)), at(1));
        }
        device.CreateUnorderedAccessView(s.light, None::<&ID3D12Resource>, Some(&uav(DXGI_FORMAT_R32_UINT)), at(3));
        bind(l, pass, table, &[(P_WORDS, s.kept.GetGPUVirtualAddress()), (P_CAMERA, s.given)]);
        l.SetComputeRoot32BitConstants(P_CONSTANTS, 4, [width, height, s.bodies, u32::from(s.stencil.is_some())].as_ptr().cast(), 0);
        l.SetPipelineState(&made.shade);
        l.Dispatch(width.div_ceil(8), height.div_ceil(8), 1);
    }
}

/// The grid of the probes' ways, just filled from the picture, told where bodies stand (the shader's `known`): before the trace or the simple
/// light, with their root signature and views bound; what comes behind waits for it. `lamps`: what root view t6 holds, which this takes and
/// gives back.
pub(super) fn known(list: &HostList, list7: &ID3D12GraphicsCommandList7, device: &ID3D12Device, pass: &Pass, eye: [f32; 3], lamps: u64) {
    if !on() {
        return;
    }
    let now = crate::bodies::look(eye, level() == 2).map_or_else(Vec::new, |f| f.bodies.clone());
    let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    if now.is_empty() && told.0.is_empty() {
        return;
    }
    let Some(made) = made(device, pass) else { return };
    let turn = told.1 ^ 1;
    let give = |bodies: &[Body]| {
        let given = standing(eye, turn, bodies);
        let (address, to) = list.scratch(given.len() as u64)?;
        // SAFETY: the list's mapped memory of at least that many bytes.
        unsafe { std::ptr::copy_nonoverlapping(given.as_ptr(), to, given.len()) };
        Some((address, bodies.len() as u32))
    };
    let (Some(stand), Some(stood)) = (give(&now), give(&told.0)) else { return };
    // SAFETY: an open list with our root signature and views bound.
    unsafe {
        tell(&list.list(), made, stand, stood, || barrier(list7, D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_BARRIER_SYNC_COMPUTE_SHADING));
        list.list().SetComputeRootShaderResourceView(P_LAMPS, lamps);
    }
    *told = (now, turn);
}
/// The bodies the grid was told of last, and which of the two values they have there.
static TOLD: Mutex<(Vec<Body>, u32)> = Mutex::new((Vec::new(), 0));

/// What the grid is told by: the camera's place, the turn (0 or 1), then the bodies in the world.
pub(super) fn standing(eye: [f32; 3], turn: u32, bodies: &[Body]) -> Vec<u8> {
    let head = Camera { terms: [eye[0], eye[1]], size: [eye[2], f32::from_bits(turn)], rows: [[0.0; 3]; 3] };
    words(&head, [0.0; 3], bodies)
}
/// The bodies that stand and those that stood the time before: the address of [`standing`] with them, and how many. `wait` is recorded behind each.
///
/// # Safety
/// An open list with our root signature, the trace's camera, depth and stencil and the grid bound.
pub(super) unsafe fn tell(l: &ID3D12GraphicsCommandList, made: &Made, stand: (u64, u32), stood: (u64, u32), wait: impl Fn()) {
    for (pipe, (given, bodies)) in [(&made.known, stand), (&made.forget, stood)] {
        if bodies != 0 {
            // SAFETY: as the function's.
            unsafe {
                l.SetComputeRootShaderResourceView(P_LAMPS, given);
                l.SetPipelineState(pipe);
                l.Dispatch(bodies, 1, 1);
            }
            wait();
        }
    }
}

/// The camera as the title gives it to its resolve: the depth's two terms, the size and three rows.
#[derive(Clone, Copy, Debug)]
pub(super) struct Camera {
    pub terms: [f32; 2],
    pub size: [f32; 2],
    pub rows: [[f32; 3]; 3],
}
impl Camera {
    /// From the constants at t1+0 of the resolve (the block the trace reads as its camera), if they are of a picture of `size`.
    fn of(b: &[u8; 80], (width, height): (u32, u32)) -> Option<Camera> {
        let f = |at: usize| f32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
        let c = Camera { terms: [f(8), f(12)], size: [f(68), f(72)], rows: std::array::from_fn(|r| std::array::from_fn(|k| f(16 + 12 * r + 4 * k))) };
        let sound = c.rows.iter().flatten().chain(&c.terms).all(|v| v.is_finite() && v.abs() < 1e6) && c.terms[0] > 0.0 && c.rows.iter().all(|r| r.iter().any(|v| *v != 0.0));
        (sound && c.size == [width as f32, height as f32]).then_some(c)
    }
}
fn read<const N: usize>(address: u64) -> Option<[u8; N]> {
    let from = crate::pieces::readable(address, N as u64, crate::pieces::Reader::Constants);
    let mut b = [0u8; N];
    crate::safecopy::copy_known(from as *const u8, b.as_mut_ptr(), N).then_some(b)
}

/// What the shader is given: the camera, then the bodies from `eye`.
pub(super) fn words(c: &Camera, eye: [f32; 3], bodies: &[Body]) -> Vec<u8> {
    let mut w: Vec<u32> = [c.terms[0], c.terms[1], c.size[0], c.size[1]].map(f32::to_bits).into();
    for r in &c.rows {
        w.extend(r.map(f32::to_bits));
        w.push(0);
    }
    for b in bodies {
        let mut row = |v: [f32; 3], last: u32| {
            w.extend(v.map(f32::to_bits));
            w.push(last);
        };
        row(std::array::from_fn(|k| b.at[k] - eye[k]), u32::from(b.person) | u32::from(b.in_room) << 1);
        row(b.ahead, b.half[0].to_bits());
        row(b.right, b.half[1].to_bits());
        row(b.up, b.height.to_bits());
    }
    w.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// Behind a resolve ([`wanted`]) and the history fill: its light with the bodies' shade in it, and what was there kept. Whether anything was
/// recorded (the caller then sets the title's pipeline and roots again).
pub(crate) fn dispatched(list: &HostList, views: &Views) -> bool {
    let _light = crate::lighting::hold();
    let Some((_, light)) = texture(views, 1, 22) else { return missing("its light") };
    let Some(size) = size_of(&light.texture).filter(|_| light.shape() == [1, 1, 1]) else { return missing("a light of a kind we know") };
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let now = crate::frame::current();
    // (Another picture's light still has its shade in it and is read next: one picture a frame.)
    if kept.last.as_ref().is_some_and(|l| l.shaded && now.saturating_sub(l.at) < 2 && l.light.strong_count() > 0) {
        return missing("the light of the resolve before among what it reads");
    }
    kept.last = Some(Last { light: Arc::downgrade(&light), size, shaded: false, at: now });
    if kept.read_in.is_none() {
        return false;
    }
    let constants = |v: Option<&View>, most: u32| match v {
        Some(View::Constant(address, len)) if *address != 0 && *len >= most => Some(*address),
        _ => None,
    };
    let Some(camera) = constants(view(views, 1, 0), 80).and_then(read::<80>).and_then(|b| Camera::of(&b, size)) else { return missing("its camera") };
    let globals = view(views, GLOBALS_AT.0, GLOBALS_AT.1).and_then(|v| constants(Some(v), 956).or_else(|| words_of(v).map(|w| w.address)));
    let Some(eye) = globals.and_then(|a| read::<12>(a + 944)).map(|b| [0, 4, 8].map(|k| f32::from_le_bytes([b[k], b[k + 1], b[k + 2], b[k + 3]]))) else { return missing("the camera's place") };
    let Some(depth) = sky::depth_noted() else { return missing("the picture's depth") };
    // SAFETY: a live resource.
    let d = unsafe { depth.texture.GetDesc() };
    let Some((format, stencil)) = depth_views(d.Format).filter(|_| d.SampleDesc.Count == 1 && d.Width == u64::from(size.0) && d.Height >= size.1) else { return missing("a depth of its size") };
    let Some(found) = crate::bodies::look(eye, level() == 2) else { return missing("the title's vehicles and people") };
    say(&found, eye);
    if found.bodies.is_empty() {
        return false;
    }
    let Some(host) = crate::host::host() else { return false };
    let Some(pass) = pass(&host.device) else { return false };
    let Some(made) = made(&host.device, pass) else { return false };
    let bytes = kept_bytes(size.0, size.1);
    if kept.buffer.as_ref().is_none_or(|(have, _)| *have < bytes) {
        kept.buffer = buffer_for(&host.device, "bodies' shade, the light before it", bytes).ok().map(|b| (bytes, b));
    }
    let Some((_, buffer)) = kept.buffer.clone() else { return false };
    let given = words(&camera, eye, &found.bodies);
    let Some((address, to)) = list.scratch(given.len() as u64) else { return false };
    // SAFETY: the list's mapped memory of at least that many bytes.
    unsafe { std::ptr::copy_nonoverlapping(given.as_ptr(), to, given.len()) };
    let Ok(list7) = list.list().cast::<ID3D12GraphicsCommandList7>() else { return false };
    crate::cardzones::own(list, "layer: bodies' shade");
    crate::list::reads_kept(list, &depth);
    let table = pass.table_for(list, &host.device);
    barrier(&list7, D3D12_BARRIER_SYNC_ALL_SHADING, D3D12_BARRIER_SYNC_COMPUTE_SHADING);
    let s = Shaded { light: &light.texture, depth: (&depth.texture, format), stencil, kept: &buffer, given: address, bodies: found.bodies.len() as u32, size };
    // SAFETY: an open list; the resolve's light, which it has just written as unordered access; the depth this frame's trace read; the rest ours,
    // live for the process or held by the list.
    unsafe { shade(&list.list(), &host.device, pass, made, table, &s) };
    barrier(&list7, D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_BARRIER_SYNC_ALL_SHADING);
    for r in [&light.texture, &depth.texture, &buffer, &pass.spare] {
        list.keep(r);
    }
    if let Some(l) = kept.last.as_mut() {
        l.shaded = true;
    }
    true
}

/// Said once a reason.
fn missing(what: &'static str) -> bool {
    static SAID: Mutex<Vec<&str>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if !said.contains(&what) {
        said.push(what);
        tracing::warn!("bodies' shade: a resolve without {what}: no shade there");
    }
    false
}

/// What the look found: the first time there is one, then every half minute while it changes, some twenty times. The nearest three with their sizes and
/// places, by which one sees whether a box fits.
fn say(f: &Found, eye: [f32; 3]) {
    static SAID: Mutex<(Option<std::time::Instant>, u32, Found)> = Mutex::new((None, 0, Found { bodies: Vec::new(), near: [0; 2], drawn: [0; 2], odd: [0; 2], seated: 0 }));
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if f.near == [0; 2] || said.1 >= 20 || said.0.is_some_and(|t| t.elapsed().as_secs() < 30) || (said.2.near, said.2.drawn) == (f.near, f.drawn) {
        return;
    }
    let nearest: Vec<String> = f
        .bodies
        .iter()
        .take(3)
        .map(|b| {
            let v: [f32; 3] = std::array::from_fn(|k| b.at[k] - eye[k]);
            let away = crate::bodies::dot(v, v).sqrt();
            format!("{} {:.2} x {:.2} x {:.2} m, {away:.1} m off, its foot {:.2} m under the camera{}", if b.person { "a person" } else { "a vehicle" }, b.half[0] * 2.0, b.half[1] * 2.0, b.height, -v[2], if b.in_room { ", in a room" } else { "" })
        })
        .collect();
    tracing::info!("bodies' shade: {} shade ({} vehicles and {} people near, {} and {} drawn, {} and {} of no shape we take, {} people seated); {}", f.bodies.len(), f.near[0], f.near[1], f.drawn[0], f.drawn[1], f.odd[0], f.odd[1], f.seated, nearest.join("; "));
    *said = (Some(std::time::Instant::now()), said.1 + 1, Found { bodies: Vec::new(), ..f.clone() });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_unless_asked_and_people_with_two() {
        assert_eq!([None, Some("0"), Some("yes"), Some(" 1 "), Some("2")].map(asked), [0, 0, 0, 1, 2]);
    }

    /// A light is taken from the layout the title reads it in; what the lists not yet submitted leave unsaid is what was seen before.
    #[test]
    fn a_light_is_turned_from_the_layout_it_is_read_in() {
        const READ: u32 = 1;
        let written = crate::barriers::LAYOUT_UNORDERED_ACCESS;
        assert_eq!(read_layout(Some(READ), None), Some(READ));
        assert_eq!(read_layout(Some(written), Some(READ)), Some(READ));
        // (Undefined, the writing layouts of one queue, the copies' and a resolve's.)
        for other in [u32::MAX, 20, 26, 7, 8, 2, 23] {
            assert_eq!((read_layout(Some(other), Some(READ)), read_layout(Some(other), None)), (Some(READ), None), "{other}");
        }
        let seen = [(Some(READ), 1700), (Some(u32::MAX), 1), (None, 2)].into();
        assert_eq!(layouts_said(&seen), "none known (2 times), layout 1 (1700 times), layout -1 (1 times)");
        assert_eq!(layouts_said(&Default::default()), "no layout seen");
        assert_eq!((read_layout(Some(written), None), read_layout(None, None)), (None, None));
    }

    #[test]
    fn the_camera_is_taken_only_from_a_block_of_the_pictures_size() {
        let mut b = [0u8; 80];
        let mut put = |at: usize, v: f32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        put(8, 0.05);
        for (i, v) in [0.7, 0.0, 0.1, 0.0, 0.4, 0.2, 0.1, 0.0, 1.0].into_iter().enumerate() {
            put(16 + 4 * i, v);
        }
        put(68, 1920.0);
        put(72, 1080.0);
        let c = Camera::of(&b, (1920, 1080)).expect("a camera");
        assert_eq!((c.terms, c.rows[1]), ([0.05, 0.0], [0.0, 0.4, 0.2]));
        assert!(Camera::of(&b, (1920, 1088)).is_none() && Camera::of(&[0; 80], (0, 0)).is_none());
        let body = Body { person: true, in_room: true, at: [5.0, 6.0, 7.0], ahead: [0.0, 1.0, 0.0], right: [1.0, 0.0, 0.0], up: [0.0, 0.0, 1.0], half: [0.3, 0.3], height: 1.8 };
        let w = words(&c, [1.0, 1.0, 1.0], &[body]);
        assert_eq!(w.len(), CAMERA + BODY);
        assert_eq!(w[CAMERA..CAMERA + 16], [4.0f32.to_bits(), 5.0f32.to_bits(), 6.0f32.to_bits(), 3].map(u32::to_le_bytes).concat()[..]);
    }
}
