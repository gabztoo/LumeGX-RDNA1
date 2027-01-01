//! The rooms' light by the title's own program (`LARP_SWRT_LIGHT=title`, `crate::swrttitle`, `swrt_title.hlsli`), where our own rays
//! would light what they meet ([`rays::record`]): a walk that writes a record for each ray, the title's program over the records
//! (`crate::draw`'s `State::shade_ours`), and each ray's light taken from what it wrote.
use super::rays::{COPIED_FROM, SHADED, readback, wait};
use super::*;
use crate::draw::{OwnView, State};
use crate::swrttitle::{PROBES, SHADE};

pub(super) static CODE: [&[u8]; 10] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/title_walk.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/title_take.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/cache_pick_title.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/cache_pick_places_title.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/cache_read_title.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/figure_read_title.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/cache_add_title.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/cache_settle_title.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/figure_add_title.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/figure_settle_title.dxil")),
];

/// The same where the near street is lit too (`LARP_SWRT_STREET`): of those the first five and the surfaces' two, then the rays' list,
/// without and with places for what moves.
static STREET: [(usize, &[u8]); 7] = [
    (0, include_bytes!(concat!(env!("OUT_DIR"), "/title_walk_street.dxil"))),
    (1, include_bytes!(concat!(env!("OUT_DIR"), "/title_take_street.dxil"))),
    (2, include_bytes!(concat!(env!("OUT_DIR"), "/cache_pick_street.dxil"))),
    (3, include_bytes!(concat!(env!("OUT_DIR"), "/cache_pick_places_street.dxil"))),
    (4, include_bytes!(concat!(env!("OUT_DIR"), "/cache_read_street.dxil"))),
    (6, include_bytes!(concat!(env!("OUT_DIR"), "/cache_add_street.dxil"))),
    (7, include_bytes!(concat!(env!("OUT_DIR"), "/cache_settle_street.dxil"))),
];
static EVERY: [&[u8]; 4] = [include_bytes!(concat!(env!("OUT_DIR"), "/every_args.dxil")), include_bytes!(concat!(env!("OUT_DIR"), "/every_walk.dxil")), include_bytes!(concat!(env!("OUT_DIR"), "/every_take.dxil")), include_bytes!(concat!(env!("OUT_DIR"), "/every_keep.dxil"))];
static STREET_LISTS: [&[u8]; 2] = [include_bytes!(concat!(env!("OUT_DIR"), "/cache_list_street.dxil")), include_bytes!(concat!(env!("OUT_DIR"), "/cache_list_places_street.dxil"))];
pub(super) fn code(k: usize, street: bool) -> &'static [u8] {
    if k == rayweight::OF && rayweight::on() {
        return rayweight::CODE[usize::from(street)];
    }
    if k == aftercut::OF && aftercut::on() {
        return aftercut::CODE[usize::from(street)];
    }
    STREET.iter().find(|s| street && s.0 == k).map_or(CODE[k], |s| s.1)
}

/// The records' buffer (`hits`): 48 bytes a ray, then the program's list, two words a probe, then eight counts, then what a probe's
/// water level is where there is none.
const RAYS: u64 = PROBES as u64 * 64;
pub(super) const LIST_AT: u64 = RAYS * 48;
pub(super) const COUNTS_AT: u64 = LIST_AT + PROBES as u64 * 8;
/// The words of the counts (`title_count`, `TITLE_SUMS`, `TITLE_STATE`, `TITLE_VIEW`).
pub(super) const COUNTS: u64 = 32;
pub(super) const BYTES: u64 = COUNTS_AT + COUNTS * 4;
/// The street's four words behind them in the buffer that is read back, and where they lie in the tree's (`STREET_COUNTS` in `swrt_cache.hlsli`).
const STREET_COUNTS: u64 = 4;
pub(super) fn street_counts_at(tree_bytes: u64) -> u64 {
    tree_bytes - crate::swrt::KEPT_BYTES - crate::swrtstreet::BYTES + 32768 * 128 + 256 * 256
}
const READ_BACK: usize = (COUNTS + STREET_COUNTS) as usize;
/// The picture the program writes: tiles of ten texels, 128 in a row.
const WIDTH: u32 = 1280;
const HEIGHT: u32 = PROBES / 128 * 10;
/// The program's own word for no water, a half float.
const NO_WATER: u16 = 0xE3D0;
pub(super) const READ: (D3D12_BARRIER_SYNC, D3D12_BARRIER_ACCESS) = (D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_BARRIER_ACCESS_SHADER_RESOURCE);

/// The root constant that says how many rays a probe has (`count`).
const C_COUNT: u32 = 1;
/// The entries of the program's own table that [`Passes::views`] names views of ours at.
const OWN_VIEWS: [u32; 5] = [0, 3, 7, 12, 13];

/// The programs that stand in the place of the surfaces' and the places' without the rooms' mean light.
pub(super) struct Passes {
    walk: ID3D12PipelineState,
    take: ID3D12PipelineState,
    pub(super) pick: ID3D12PipelineState,
    pub(super) pick_places: ID3D12PipelineState,
    pub(super) read: ID3D12PipelineState,
    pub(super) figure_read: ID3D12PipelineState,
    pub(super) add: ID3D12PipelineState,
    pub(super) settle: ID3D12PipelineState,
    pub(super) figure_add: ID3D12PipelineState,
    pub(super) figure_settle: ID3D12PipelineState,
    /// Those of every probe's own rays (`crate::swrtevery`): the tiles' dispatch, the walk, what they got, and
    /// the same for the title's filter ([`inject`]).
    pub(super) every: Option<[ID3D12PipelineState; 4]>,
    /// The rays' list where the street's probes are in it, without and with places for what moves.
    pub(super) lists: Option<[ID3D12PipelineState; 2]>,
    hits: ID3D12Resource,
    light: ID3D12Resource,
    /// A water level for each probe, and what the program writes of each probe, which nobody reads.
    water: ID3D12Resource,
    marks: ID3D12Resource,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Passes {}
// SAFETY: as above.
unsafe impl Sync for Passes {}

/// What was made for the title's light, if it was. Else our rays end for the run, with a line of the log, and rooms are lit as without
/// them: going on they would light rooms with light of our own, which nobody asked for.
fn had<T>(made: Result<T, String>, what: &str) -> Option<T> {
    made.map_err(|why| crate::swrt::end(&format!("{what} could not be had for the title's light ({why})"))).ok()
}

/// Our passes and their memory: 7 MB. None where a part could not be had ([`had`]).
pub(super) fn passes(device: &ID3D12Device, pass: &Pass) -> Option<&'static Passes> {
    static MADE: OnceLock<Option<Passes>> = OnceLock::new();
    MADE.get_or_init(|| {
        let made = if CODE.iter().any(|c| c.is_empty()) {
            Err("this build has none: no dxc when it was made".to_owned())
        } else {
            Passes::new(device, &pass.root, &pass.root_bytes).map_err(|e| e.to_string())
        };
        had(made, "our programs or their memory")
    })
    .as_ref()
}

impl Passes {
    fn new(device: &ID3D12Device, root: &ID3D12RootSignature, root_bytes: &[u8]) -> windows::core::Result<Passes> {
        let street = crate::swrtstreet::on();
        let of = |code: &[u8]| crate::pipeline::ours_compute(device, root, root_bytes, code);
        let made = |k: usize| of(code(k, street));
        // (Halves, in upload memory: read once a probe.)
        let water = upload(device, &[NO_WATER; PROBES as usize])?;
        Ok(Passes {
            walk: made(0)?,
            take: made(1)?,
            pick: made(2)?,
            pick_places: made(3)?,
            read: made(4)?,
            figure_read: made(5)?,
            add: made(6)?,
            settle: made(7)?,
            figure_add: made(8)?,
            figure_settle: made(9)?,
            lists: if street { Some([of(STREET_LISTS[0])?, of(STREET_LISTS[1])?]) } else { None },
            every: if crate::swrtevery::wanted() != 0 { Some([of(EVERY[0])?, of(EVERY[1])?, of(EVERY[2])?, of(EVERY[3])?]) } else { None },
            hits: stateless(device, BYTES)?,
            light: light(device)?,
            water,
            marks: stateless(device, u64::from(PROBES) * 4)?,
        })
    }

    /// The program's views of ours, by entry of its table: the list of probes, the water's level, the rays' records, and the two
    /// it writes.
    fn views(&self) -> Vec<(u32, OwnView)> {
        self.views_of(&self.hits, LIST_AT, PROBES, &self.light)
    }
    /// The same over other records of ours: where the program's list lies in them, for how many probes, and where their light goes.
    pub(super) fn views_of(&self, hits: &ID3D12Resource, list_at: u64, probes: u32, light: &ID3D12Resource) -> Vec<(u32, OwnView)> {
        let read = |b: &ID3D12Resource, format, first, count| {
            let buffer = D3D12_BUFFER_SRV { FirstElement: first, NumElements: count, ..Default::default() };
            OwnView::Srv(b.clone(), D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Buffer: buffer },
            })
        };
        let marks = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_R8G8B8A8_UINT,
            ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Buffer: D3D12_BUFFER_UAV { NumElements: PROBES, ..Default::default() } },
        };
        vec![
            (0, read(hits, DXGI_FORMAT_R32G32_UINT, list_at / 8, probes)),
            (3, read(&self.water, DXGI_FORMAT_R16_UINT, 0, PROBES)),
            (7, read(hits, DXGI_FORMAT_R32_UINT, 0, (list_at / 4) as u32)),
            (12, OwnView::Uav(self.marks.clone(), marks)),
            (13, OwnView::Uav(light.clone(), uav(DXGI_FORMAT_R11G11B10_FLOAT))),
        ]
    }

    /// The light's picture for our own pass.
    fn seen(&self, device: &ID3D12Device, at: D3D12_CPU_DESCRIPTOR_HANDLE) {
        // SAFETY: a slot of our heap; a live texture.
        unsafe { device.CreateShaderResourceView(&self.light, Some(&srv(DXGI_FORMAT_R11G11B10_FLOAT, 0)), at) };
    }
}

pub(super) fn upload(device: &ID3D12Device, values: &[u16]) -> windows::core::Result<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size_of_val(values) as u64,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a plain creation; the mapped memory has room for the values, which nothing reads yet.
    unsafe {
        device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_GENERIC_READ, None, &mut made)?;
        let made = made.ok_or_else(windows::core::Error::empty)?;
        let mut to = std::ptr::null_mut();
        made.Map(0, Some(&D3D12_RANGE::default()), Some(&mut to))?;
        std::ptr::copy_nonoverlapping(values.as_ptr(), to.cast(), values.len());
        made.Unmap(0, None);
        Ok(made)
    }
}

/// The picture: written by the title's program and read by ours with no change of layout between.
pub(super) fn light(device: &ID3D12Device) -> windows::core::Result<ID3D12Resource> {
    let desc = D3D12_RESOURCE_DESC1 {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(WIDTH),
        Height: HEIGHT,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R11G11B10_FLOAT,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS | D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS,
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let device: ID3D12Device10 = device.cast()?;
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a plain creation; the out pointer is ours.
    unsafe { device.CreateCommittedResource3(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_BARRIER_LAYOUT_COMMON, None, None::<&ID3D12ProtectedResourceSession>, None, &mut made)? };
    let made = made.ok_or_else(windows::core::Error::empty)?;
    crate::hostmem::committed(crate::hostmem::Pool::Textures, &heap, &made);
    Ok(made)
}

/// The title's program over our records, once it is made: on a thread of its own, from when the title's pipeline of it is.
pub(super) struct Shade(pub(super) ID3D12PipelineState);
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Shade {}
// SAFETY: as above.
unsafe impl Sync for Shade {}
const THE_TITLES: &str = "the title's program over our hits";
static SHADE_MADE: OnceLock<Option<Shade>> = OnceLock::new();

/// The title's program is taken as made and run, for a test without the title.
#[cfg(test)]
pub(super) fn stand_in(device: &ID3D12Device, pass: &Pass) {
    let code = crate::host::compile("[numthreads(1, 1, 1)] void none() {}", windows::core::s!("none"), windows::core::s!("cs_5_1")).expect("it compiles");
    let made = crate::pipeline::ours_compute(device, &pass.root, &pass.root_bytes, &code).expect("a pipeline");
    SHADE_MADE.get_or_init(|| Some(Shade(made)));
    crate::draw::set_shade_stand_in();
}

/// The host has made the title's pipeline of `shader`, with `root` (`root_bytes` as serialized): ours is made of the same, once. It is
/// translated at every start, a tenth of a second; what the driver makes of it, some seconds, is kept with the other pipelines' blobs.
/// Its name there is of the translated code and the root signature, so another program, switch or translator has another; and a
/// blob of another driver or card the host refuses itself.
pub(crate) fn make(device: &ID3D12Device, shader: std::sync::Arc<crate::pipeline::Shader>, root: &ID3D12RootSignature, root_bytes: &[u8]) {
    static BEGUN: std::sync::Once = std::sync::Once::new();
    BEGUN.call_once(|| {
        let (device, root, root_bytes) = (device.clone(), root.clone(), root_bytes.to_vec());
        let work = move || {
            let began = std::time::Instant::now();
            let made = own_pipeline(&device, &shader, &root, &root_bytes).map_err(|why| format!("{SHADE}: {why}"));
            if made.is_ok() {
                tracing::info!(ms = began.elapsed().as_millis() as u64, "title light: the title's program for its cache's hits is made for ours");
            }
            let _ = SHADE_MADE.set(had(made, THE_TITLES).map(Shade));
        };
        if let Err(e) = std::thread::Builder::new().name("title light".into()).spawn(work) {
            let _ = SHADE_MADE.set(had(Err(format!("no thread to make it: {e}")), THE_TITLES));
        }
    });
}

fn own_pipeline(device: &ID3D12Device, shader: &crate::pipeline::Shader, root: &ID3D12RootSignature, root_bytes: &[u8]) -> Result<ID3D12PipelineState, String> {
    let own = larp_shader::emit::translate_own_hits(&shader.container_bytes()).map_err(|e| e.to_string())?;
    let title = &shader.translated().ok_or("the title's own has no translation")?.host;
    // It is bound as the title's is, but for the views of ours ([`Passes::views`]).
    let ours = OWN_VIEWS.map(|e| (1, e));
    larp_shader::emit::binds_within(&own, title, &ours).map_err(|e| format!("it binds more than the title's does: {e}"))?;
    #[cfg(any(test, feature = "diagnostics"))]
    crate::rootbounds::titles(&own.dxil);
    crate::pipeline::ours_compute(device, root, root_bytes, &own.dxil).map_err(|e| e.to_string())
}

/// What a frame's pass has beside the rays' own.
pub(super) struct Frame<'a> {
    pub(super) state: &'a mut State,
    pub(super) passes: &'static Passes,
    pub(super) shade: &'static Shade,
    /// Sets our root signature with the trace's views and constants again.
    pub(super) again: &'a dyn Fn(),
    /// The probes' means, whose place the records have meanwhile, and the slot for the light's picture.
    pub(super) means: u64,
    /// The title's frame constants, for the marks in its cache's grid ([`bounce::ask`]).
    globals: u64,
    /// Which of its two sets of world probes they name ([`world::turn_of`]).
    turn: Option<u32>,
    pub(super) slot: D3D12_CPU_DESCRIPTOR_HANDLE,
    /// All probes of the frame.
    pub(super) probes: u64,
    /// The bytes of the title's frame constants.
    pub(super) constants: u64,
    /// Its sky cube, as this list has made it ready to be read.
    pub(super) cube: Option<&'a Arc<crate::resource::HostTexture>>,
    /// Every probe's own rays are kept as they are, for the title's filter.
    keep: bool,
}

/// How often in a row the title's program could not be bound over our hits, and until which frame it is not tried.
struct Bound {
    failed: u32,
    rests_until: u64,
}
static BOUND: Mutex<Bound> = Mutex::new(Bound { failed: 0, rests_until: 0 });
/// So many frames one after another keep the light the surfaces have; then the rooms have today's light for so many.
const FAILS: u32 = 3;
const RESTS: u64 = 300;
impl Bound {
    fn try_it(&self, now: u64) -> bool {
        now >= self.rests_until
    }
    fn was(&mut self, bound: bool, now: u64) {
        self.failed = if bound { 0 } else { self.failed + 1 };
        if self.failed >= FAILS {
            (self.failed, self.rests_until) = (0, now + RESTS);
        }
    }
}

/// Whether the title can light our hits: its program is made for them and may be bound. (Not whether it does in this frame.)
pub(crate) fn able() -> bool {
    crate::swrttitle::on() && matches!(SHADE_MADE.get(), Some(Some(_))) && BOUND.lock().unwrap_or_else(|e| e.into_inner()).try_it(crate::frame::current())
}

/// Whether this frame's rooms can have it: the title's own dispatch stands in this list, and all of ours is made.
pub(super) fn ready(device: &ID3D12Device, pass: &Pass, state: &State) -> Option<(&'static Passes, &'static Shade)> {
    if !crate::swrttitle::on() {
        return None;
    }
    #[cfg(test)]
    let stands = crate::draw::shade_stand_in();
    #[cfg(not(test))]
    let stands = false;
    if !stands {
        state.shade_pipeline()?;
    }
    if !BOUND.lock().unwrap_or_else(|e| e.into_inner()).try_it(crate::frame::current()) {
        return None;
    }
    let shade = SHADE_MADE.get()?.as_ref()?;
    Some((passes(device, pass)?, shade))
}

/// The frame in which the title last lit the rooms over our hits, and one more.
static IN_USE: AtomicU64 = AtomicU64::new(0);
/// So many frames after it nothing of ours goes into the title's cache and its world probes any more. (Its lists are recorded by
/// several threads, and the probes rest in some frames.)
const STAYS: u64 = 4;
/// Whether the rooms of this frame or one just before were lit by the title over our hits. Where they are not (Simple lighting, rays
/// away or ended, no tree yet, the title's program refused) its cache and world probes are its own, and none of our passes runs.
pub(crate) fn in_use() -> bool {
    used(IN_USE.load(Relaxed), crate::frame::current())
}
/// The last frame they were.
pub(super) fn last_used() -> Option<u64> {
    IN_USE.load(Relaxed).checked_sub(1)
}
pub(crate) fn used(last: u64, now: u64) -> bool {
    last != 0 && now.saturating_sub(last - 1) <= STAYS
}
/// The probes' frames one after another whose rooms were not the title's over our hits; `u32::MAX` before the first that were, and
/// under Simple lighting. No frame is counted in which no probe is traced (the world map is open).
static WITHOUT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);
/// So many are a short gap (a cut before the tree of the new place stands), over which what the rooms' surfaces hold goes on.
const GAP: u32 = 30;
/// A frame of the probes from the main view: whether its rooms are the title's over our hits.
pub(super) fn traced(titles: bool, simple: bool) {
    crate::swrtstreet::spells::frame(titles, simple);
    if titles && WITHOUT.load(Relaxed) != 0 {
        crate::swrtevery::anew();
    }
    WITHOUT.store(without(WITHOUT.load(Relaxed), titles, simple), Relaxed);
}
fn without(before: u32, titles: bool, simple: bool) -> u32 {
    if titles { 0 } else if simple { u32::MAX } else { before.saturating_add(1) }
}
/// Whether the rooms' light is our rays' and stays it over a short gap. (Not by the frame's number, as [`in_use`]: a list recorded
/// before this frame's probes would find the last ones long ago in the first frame behind the world map.)
pub(super) fn rooms_ours() -> bool {
    WITHOUT.load(Relaxed) < GAP
}
/// The probes' frames whose rooms were lit as without the title, since the last line.
static OTHERWISE: AtomicU64 = AtomicU64::new(0);
/// A frame of the probes in which their own rays were asked for: whether its rooms are the title's.
pub(super) fn told(titles: bool, noted: bool) {
    static SAID: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    if titles {
        IN_USE.store(crate::frame::current() + 1, Relaxed);
    }
    if !crate::swrttitle::on() || titles {
        return;
    }
    let n = OTHERWISE.fetch_add(1, Relaxed) + 1;
    if due(&SAID, 10) {
        let made = match SHADE_MADE.get() {
            None => "not yet",
            Some(None) => "refused",
            Some(Some(_)) => "yes",
        };
        tracing::warn!(frames = n, title_lit_its_cache_in_this_list = noted, program_made = made, "title light: frames whose rooms were lit as WITHOUT the title since the last count (or no tree stands yet)");
    }
}
/// Whether `seconds` have gone since `last`, which is now then.
pub(super) fn due(last: &Mutex<Option<std::time::Instant>>, seconds: u64) -> bool {
    let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
    let due = last.is_none_or(|l| l.elapsed() >= std::time::Duration::from_secs(seconds));
    if due {
        *last = Some(std::time::Instant::now());
    }
    due
}

/// Whether the title's frame constants, so many bytes, reach as far as what reads them here goes (the world probes' grid is their last part).
fn long_enough(constants: u64) -> bool {
    constants >= super::cloth::CONSTANTS_READ
}
impl<'a> Frame<'a> {
    pub(super) fn new((passes, shade): (&'static Passes, &'static Shade), state: &'a mut State, again: &'a dyn Fn(), (means, globals, turn): (u64, u64, Option<u32>), slot: D3D12_CPU_DESCRIPTOR_HANDLE, (probes, constants, cube): (u64, u64, Option<&'a Arc<crate::resource::HostTexture>>)) -> Frame<'a> {
        // (Its readers read [`cloth::CONSTANTS_READ`] bytes, and a root view has no length: fewer are none.)
        let globals = if long_enough(constants) { globals } else { 0 };
        Frame { state, passes, shade, again, means, globals, turn, slot, probes, constants, cube, keep: false }
    }
    /// Every probe's own rays are kept as they are, for the title's filter.
    pub(super) fn keeping(self, keep: bool) -> Self {
        Frame { keep, ..self }
    }
}

/// The rays of the probes in the trace's first list, lit by the title: their light and distances into the rays' buffer. The trace's
/// bindings stand, with the tree; `set` sets again what [`rays::record`] has beside them.
/// `every`: the rays each probe of the picture sends (`crate::swrtevery`), None for those of the rooms' list and the street's. Whether
/// the title's program ran over them: if not, no probe has anything of `every`.
pub(super) fn light_rays(list: &HostList, device: &ID3D12Device, pass: &Pass, list7: &ID3D12GraphicsCommandList7, f: &mut Frame, every: Option<crate::swrtevery::Rays>, set: &dyn Fn()) -> bool {
    let l = &list.list();
    let t = f.passes;
    for held in [&t.hits, &t.light, &t.water, &t.marks] {
        list.keep(held);
    }
    crate::cardzones::own(list, "layer: title light, walk");
    // SAFETY: an open list with our root signature and the trace's views bound; our live buffers and pipelines.
    let ours = |pipe: &ID3D12PipelineState| unsafe {
        l.SetComputeRootUnorderedAccessView(P_MEANS, t.hits.GetGPUVirtualAddress());
        l.SetPipelineState(pipe);
        l.ExecuteIndirect(&pass.trace.dispatch, 1, &pass.trace.args, 0, None, 0);
    };
    let every = t.every.as_ref().zip(every);
    let [walk, take] = every.map_or([&t.walk, &t.take], |([_, walk, take, keep], _)| [walk, if f.keep { keep } else { take }]);
    // (A frame after a cut has the whole way, and so have those after a set clock: what the world probes hold may be of before it.)
    let short = f.globals != 0 && crate::swrtworld::on() && every.is_some_and(|(_, rays)| !rays.anew) && world::relit() && f.turn.and_then(world::lit_of).is_some();
    let mut shaded = true;
    for turn in 0..every.map_or(1, |(_, rays)| crate::swrtevery::turns(rays.each, f.probes)) {
        let counted = || {
            if let Some((_, rays)) = every {
                // SAFETY: as above.
                unsafe { l.SetComputeRoot32BitConstant(P_CONSTANTS, crate::swrtevery::told(rays.each, short, turn), C_COUNT) };
            }
        };
        if let Some(([args, ..], _)) = every {
            wait(list7, SHADED, (READ.0, READ.1 | D3D12_BARRIER_ACCESS_UNORDERED_ACCESS));
            set();
            counted();
            // SAFETY: as above; the trace's arguments, which it has run with.
            unsafe {
                histfill::use_list(list7, &pass.trace.args, false);
                l.SetComputeRootUnorderedAccessView(P_WORDS, pass.trace.args.GetGPUVirtualAddress());
                l.SetPipelineState(args);
                l.Dispatch(1, 1, 1);
                histfill::use_list(list7, &pass.trace.args, true);
            }
            set();
        }
        counted();
        ours(walk);
        // Rays that go farther than the title's own would end in its world probes (`crate::swrtworld`).
        world::end(list, device, pass, list7, &t.hits, (f.globals, f.turn));
        wait(list7, SHADED, READ);
        // The cells of the title's cache that these hits will ask for light (`crate::swrtfill`). (The title's program behind it is bound anew.)
        bounce::ask(list, device, pass, list7, &t.hits, f.globals);
        let binding = titlelamps::span(titlelamps::Part::Shade);
        shaded = f.state.shade_ours(list, &f.shade.0, &t.views(), (&pass.trace.dispatch, &pass.trace.args));
        drop(binding);
        if shaded {
            t.seen(device, f.slot);
        } else {
            // (Nothing is taken in then: the rays' words, and with them the pieces, keep what they had. After a few such frames the rooms
            // have today's light, [`Bound`]. With every probe's own rays the caller traces the frame as without them.)
            static SAID: Mutex<Option<std::time::Instant>> = Mutex::new(None);
            if due(&SAID, 10) {
                tracing::error!(every_probe = every.is_some(), "title light: the title's program could not be bound over our hits: the rooms keep the light they had, and after {FAILS} such frames have it as without LARP_SWRT_LIGHT for {RESTS}");
            }
        }
        wait(list7, SHADED, (READ.0, READ.1 | D3D12_BARRIER_ACCESS_UNORDERED_ACCESS));
        (f.again)();
        set();
        counted();
        if !shaded {
            break;
        }
        crate::cardzones::own(list, "layer: title light, taken");
        ours(take);
    }
    BOUND.lock().unwrap_or_else(|e| e.into_inner()).was(shaded, crate::frame::current());
    counts(list, device, list7, &t.hits);
    if shaded && every.is_none() {
        cloth::rays(list, device, pass, list7, f, set);
    }
    // SAFETY: as above.
    unsafe { l.SetComputeRootUnorderedAccessView(P_MEANS, f.means) };
    shaded
}

/// The frame up to which what is in view counts as all in rooms (0: it does not), by the last counts from the card.
static INDOORS: AtomicU64 = AtomicU64::new(0);
/// Whether next to nothing in view is outside while the title lights the rooms: what else keeps light then has no reader but the few
/// probes that look out, and what it holds stays for them. (Known some frames late, and only while the title's light runs.)
pub(crate) fn indoors() -> bool {
    crate::swrttitle::on() && crate::frame::current() < INDOORS.load(Relaxed)
}
/// So often what rests meanwhile is worked out all the same: today's light starts from it where the title's ends (rays away or ended,
/// Simple lighting, a frame without the title's own dispatch), and is not older than a second or two then. (An odd number: the light in the air takes a quarter of its
/// places by the frame's number, each time another.)
const REFRESHED: u64 = 17;
/// Whether what else keeps light has nothing to do in this frame, whose rooms are the title's.
pub(super) fn rests() -> bool {
    indoors() && rests_in(crate::frame::current())
}
fn rests_in(frame: u64) -> bool {
    !frame.is_multiple_of(REFRESHED)
}
/// Whether of so many probes next to none stand outside: under one in fifty.
fn all_in_rooms(outside: u64, probes: u64) -> bool {
    probes > 0 && outside * 50 < probes
}
/// The counts are looked at once in so many frames, and hold for four times as many.
const LOOKS: u64 = 16;

/// Things used in turn: one that is lent comes back when its [`Lent`] goes, which for a buffer a list writes is once the card is
/// done with the list (`HostList::hold`). At most four wait here.
struct Turns<T: 'static>(Mutex<Vec<T>>);
struct Lent<T: 'static>(Option<T>, &'static Turns<T>);
impl<T> Turns<T> {
    fn lend(&'static self, new: impl FnOnce() -> Option<T>) -> Option<Lent<T>> {
        let waiting = self.0.lock().unwrap_or_else(|e| e.into_inner()).pop();
        Some(Lent(Some(waiting.or_else(new)?), self))
    }
}
impl<T> Drop for Lent<T> {
    fn drop(&mut self) {
        let mut waiting = self.1.0.lock().unwrap_or_else(|e| e.into_inner());
        if waiting.len() < 4 {
            waiting.extend(self.0.take());
        }
    }
}
static COUNTED: Turns<ID3D12Resource> = Turns(Mutex::new(Vec::new()));

/// The counts, back from the card: whether the view is all in rooms, and every few seconds a line with a frame's share (`2`).
struct Counted(Lent<ID3D12Resource>, u64, bool);
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Counted {}
impl Drop for Counted {
    fn drop(&mut self) {
        let Some(back) = &self.0.0 else { return };
        // SAFETY: our readback buffer of so many words, which nothing writes any more.
        let now = unsafe {
            let mut data = std::ptr::null_mut();
            if back.Map(0, Some(&D3D12_RANGE { Begin: 0, End: READ_BACK * 4 }), Some(&mut data)).is_err() || data.is_null() {
                return;
            }
            let words = data.cast::<[u32; READ_BACK]>().read_unaligned();
            back.Unmap(0, Some(&D3D12_RANGE::default()));
            words
        };
        let (outside, probes) = (u64::from(now[20]), u64::from(now[21]));
        // (With no probe of a room traced since the last look those two words are old: outside.)
        static TRACED: AtomicU64 = AtomicU64::new(0);
        let traced = TRACED.swap(u64::from(now[4]), Relaxed) != u64::from(now[4]);
        INDOORS.store(if traced && all_in_rooms(outside, probes) { crate::frame::current() + 4 * LOOKS } else { 0 }, Relaxed);
        crate::rthold::traced(now[4]);
        let street = COUNTS as usize;
        crate::swrtstreet::spells::seen([now[street], now[street + 1]], [2, 3].map(|k| f32::from_bits(now[street + k])));
        if !self.2 {
            return;
        }
        // (They only grow, and go round.)
        static LAST: Mutex<Option<([u32; READ_BACK], u64)>> = Mutex::new(None);
        let last = LAST.lock().unwrap_or_else(|e| e.into_inner()).replace((now, self.1));
        let Some((before, frame)) = last.filter(|l| l.1 < self.1) else { return };
        let of = self.1 - frame;
        let each = |k: usize| (f64::from(now[k].wrapping_sub(before[k])) / of as f64).round() as u64;
        // (Of one of them, `crate::swrttitle::counts`.)
        let once = |k: usize| u64::from(now[k].wrapping_sub(before[k]));
        let (rays, met, lit, dark) = (once(0), once(1), once(6), once(22));
        crate::rtbooks::rays_left(rays.saturating_sub(once(29)), once(2).saturating_sub(once(30)));
        tracing::info!(
            "title light: {} frames lit without the title since the last line; a frame of the last {of}: {} probes ({} at most in one frame since the start, room for {PROBES}), {rays} rays; {} of them end at the title's length on its world probes; {met} met a surface, {lit} of them lit, {dark} dark ({} on things without a room, {} of them given the probe's); {} left the tree, {} without an answer (the tree is not whole there): both dark. \
             Pieces of surfaces: {} of 32768 places taken in rooms, {} in the street's table; {:.2} probes a frame found no place for theirs in rooms (they take the light of those about them), {:.2} in the street. \
             {}. Card times (LARP_CARD_TIMES=1) are under layer: title light, walk / shade / taken",
            OTHERWISE.swap(0, Relaxed), each(4), now[24], once(19), once(5), once(7), once(2), once(3), once(27), once(28),
            // (Few are many here: with a decimal.)
            f64::from(now[25].wrapping_sub(before[25])) / of as f64, f64::from(now[26].wrapping_sub(before[26])) / of as f64,
            aftercut::said(),
        );
        // (Six bits, round and round.)
        let switches = now[31].wrapping_sub(before[31]) & 63;
        if switches != 0 {
            tracing::info!("title light: {switches} times in the last {of} frames the rooms' surfaces said that a light was switched (LARP_SWRT_SWITCH=0: the picture says it)");
        }
        if crate::swrttitle::summed() {
            tracing::info!("title light: recording our passes, in us a frame: {}", titlelamps::spent(of));
            let sum = |k: usize| f64::from(now[k].wrapping_sub(before[k]));
            // (Light a ray in the scene's units, as the title keeps its rays'; its own program writes it over the exposure's third word. Dark rays too.)
            let mean = |light: usize, rays: usize| sum(light) / 16384.0 / sum(rays).max(1.0);
            let word = |k: usize| f32::from_bits(now[k]);
            let (all, kept, alone) = (mean(9, 8), mean(10, 8), mean(13, 12));
            tracing::info!(
                "title light, summed: a ray brings {all:.4} home, {alone:.4} of it straight from lamps and sun, {:.4} from the world probes ({} and {} rays of single frames); the pieces take {kept:.4}, {:.0} rays cut at the most they count; \
                 in steps of {:.5}, the exposure's words {:.5} {:.5} {:.5}; {} probes on what moves",
                mean(23, 8), sum(8), sum(12), sum(11), word(14), word(15), word(16), word(17), now[18],
            );
        }
    }
}
/// The count of traced probes alone, back from the card (`crate::rthold`), in one of a few buffers used in turn.
struct Traced(ID3D12Resource);
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Traced {}
static TRACED_FREE: Mutex<Vec<Traced>> = Mutex::new(Vec::new());
struct TracedBack(Option<Traced>);
impl Drop for TracedBack {
    fn drop(&mut self) {
        let Some(t) = self.0.take() else { return };
        // SAFETY: our readback buffer of one word, which nothing writes any more.
        unsafe {
            let mut data = std::ptr::null_mut();
            if t.0.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 4 }), Some(&mut data)).is_err() || data.is_null() {
                return;
            }
            let count = data.cast::<u32>().read_unaligned();
            t.0.Unmap(0, Some(&D3D12_RANGE::default()));
            crate::rthold::traced(count);
        }
        let mut free = TRACED_FREE.lock().unwrap_or_else(|e| e.into_inner());
        if free.len() < 8 {
            free.push(t);
        }
    }
}

fn counts(list: &HostList, device: &ID3D12Device, list7: &ID3D12GraphicsCommandList7, hits: &ID3D12Resource) {
    static FRAMES: AtomicU64 = AtomicU64::new(0);
    let frame = FRAMES.fetch_add(1, Relaxed) + 1;
    let said = crate::swrttitle::counts();
    if !said && !frame.is_multiple_of(LOOKS) {
        if crate::rthold::wants_each() {
            let free = TRACED_FREE.lock().unwrap_or_else(|e| e.into_inner()).pop();
            let Some(back) = free.or_else(|| readback(device, 4).map(Traced)) else { return };
            wait(list7, SHADED, COPIED_FROM);
            // SAFETY: an open list; both buffers live, the word inside them.
            unsafe { list.list().CopyBufferRegion(&back.0, 0, hits, COUNTS_AT + 4 * 4, 4) };
            wait(list7, COPIED_FROM, SHADED);
            list.hold(Box::new(TracedBack(Some(back))));
        }
        return;
    }
    let Some(lent) = COUNTED.lend(|| readback(device, READ_BACK as u64 * 4)) else { return };
    let Some(back) = &lent.0 else { return };
    wait(list7, SHADED, COPIED_FROM);
    // SAFETY: an open list; both buffers live, the range inside them.
    unsafe { list.list().CopyBufferRegion(back, 0, hits, COUNTS_AT, COUNTS * 4) };
    if crate::swrtstreet::on() && let Some((tree, bytes)) = crate::swrt::buffer() {
        // SAFETY: as above; the tree's buffer has the street's part, which the switch lays out.
        unsafe { list.list().CopyBufferRegion(back, COUNTS * 4, tree, street_counts_at(bytes & !31), STREET_COUNTS * 4) };
    }
    wait(list7, COPIED_FROM, SHADED);
    list.hold(Box::new(Counted(lent, frame, said)));
}

#[cfg(test)]
mod tests {
    use super::super::worldcache::tests::Card;
    use super::PROBES;

    /// Constants too short for the probes' grid name none: no ray is short by it, and none is answered by it. The last word read there is the
    /// number of its levels, at 0x72c.
    #[test]
    fn constants_too_short_for_the_grid_are_none() {
        assert_eq!([0, 956, 1400, 0x72c, 0x733, 0x734, 0x1000].map(super::long_enough), [false, false, false, false, false, true, true]);
    }

    /// A buffer a list still holds, as one the card has not finished does, is lent to no other; one let go is used again.
    #[test]
    fn what_is_still_held_is_not_lent_again() {
        static OF: super::Turns<u32> = super::Turns(std::sync::Mutex::new(Vec::new()));
        let made = std::cell::Cell::new(0);
        let lend = || OF.lend(|| Some(made.replace(made.get() + 1))).unwrap();
        let mut held: Vec<Box<dyn std::any::Any>> = Vec::new();
        let mut names = Vec::new();
        for _ in 0..6 {
            let one = lend();
            names.push(one.0.unwrap());
            held.push(Box::new(one));
        }
        assert_eq!(names, [0, 1, 2, 3, 4, 5], "all six are out: each its own");
        drop(held.remove(2));
        let again = lend();
        assert_eq!((again.0, lend().0), (Some(2), Some(6)), "the one let go, then a new one");
        drop((again, held));
        assert_eq!((OF.0.lock().unwrap().len(), made.get()), (4, 7), "no more than four wait");
    }

    /// Our programs refused: Windows' software device has no waves of 32 lanes, which they ask for. Then the rays end, and no pass of
    /// theirs runs though their tree stands.
    #[test]
    fn our_programs_refused_end_the_rays() {
        let card = Card::software();
        let ended = crate::swrt::ends(|| {
            let made = super::Passes::new(&card.device, &card.pass.root, &card.pass.root_bytes).map_err(|e| e.to_string());
            assert!(made.is_err() && super::had(made, "our programs").is_none());
            assert!(!super::super::rays::runs(true, crate::swrt::ended(), true));
        });
        assert!(ended);
    }

    /// The title's program over our hits refused by the driver, or no thread for it: the same.
    #[test]
    fn the_titles_program_refused_ends_the_rays() {
        let card = Card::software();
        let ended = crate::swrt::ends(|| {
            let made = crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, b"not a program").map_err(|e| e.to_string());
            assert!(made.is_err() && super::had(made, super::THE_TITLES).is_none());
        });
        assert!(ended);
        assert!(crate::swrt::ends(|| assert!(super::had::<()>(Err("no thread to make it".to_owned()), super::THE_TITLES).is_none())));
        // Both places ask so, and no other says a program was refused and goes on.
        let text = include_str!("title.rs");
        let text = &text[..text.find("mod tests {").expect("the tests")];
        assert_eq!((text.matches("had(made, ").count(), text.matches("had(Err(").count(), text.matches("SHADE_MADE.set(").count()), (2, 1, 2));
        assert!(!text.contains("SHADE_MADE.set(None)"));
    }

    /// All made: nothing ends.
    #[test]
    fn what_is_made_ends_nothing() {
        assert!(!crate::swrt::ends(|| assert_eq!(super::had(Ok(7), super::THE_TITLES), Some(7))));
        assert!(super::super::rays::runs(true, false, true));
    }

    #[test]
    fn a_frame_can_ask_for_no_more_than_there_is_room_for() {
        let (cache, title) = (include_str!("../swrt_cache.hlsli"), include_str!("../swrt_title.hlsli"));
        assert!(title.contains(&format!("TITLE_PROBES = {PROBES};")));
        let number = |name: &str| -> u32 {
            let from = cache.split_once(&format!("static const uint {name} = ")).expect(name).1;
            from.split_once(';').expect(name).0.parse().expect(name)
        };
        // What moves, by either way, and twice the most asked for on surfaces.
        assert!(number("CACHE_MOVING").max(number("FIGURE_PICKED")) + 2 * crate::swrttitle::MOST <= PROBES);
        assert_eq!(cache.matches("uint most = min(count * 2, LISTED)").count(), 3);
        // Each pass over the records leaves out what is past them.
        for (text, passes) in [(title, 2), (include_str!("../swrt_fill.hlsli"), 1), (include_str!("../swrt_world.hlsli"), 1)] {
            assert_eq!(text.matches("if (nth >= TITLE_PROBES").count(), passes);
        }
    }

    #[test]
    fn a_program_that_cannot_be_bound_gives_the_rooms_back() {
        let mut b = super::Bound { failed: 0, rests_until: 0 };
        let mut titles = 0;
        for now in 1000..1000 + super::RESTS {
            if b.try_it(now) {
                titles += 1;
                b.was(false, now);
            }
        }
        assert_eq!(titles, super::FAILS, "then today's light");
        // Tried again behind it; one that is bound ends the count.
        let now = 1000 + super::RESTS + u64::from(super::FAILS);
        assert!(b.try_it(now));
        b.was(false, now);
        b.was(true, now + 1);
        b.was(false, now + 2);
        b.was(false, now + 3);
        assert!(b.try_it(now + 4));
        b.was(false, now + 4);
        assert!(!b.try_it(now + 5));
    }

    #[test]
    fn what_rests_is_never_old() {
        let since = |n: u64| (0..n).rev().take_while(|f| super::rests_in(*f)).count() as u64;
        assert!((1..500).all(|n| since(n) < super::REFRESHED));
        // The light in the air takes the frame's number for the part whose turn it is: in few frames each has had one.
        let every = u64::from(super::super::kept::AIR_EVERY);
        let parts: std::collections::BTreeSet<u64> = (1000..1000 + super::REFRESHED * every).filter(|f| !super::rests_in(*f)).map(|f| f % every).collect();
        assert_eq!(parts.len() as u64, every);
    }

    /// Our passes over the title's own records run in the frames whose rooms it lights over our hits, a few after, and in no other.
    #[test]
    fn the_titles_cache_is_ours_only_while_it_lights_our_hits() {
        assert!((0..100).all(|now| !super::used(0, now)), "never yet");
        assert!((50..=54).all(|now| super::used(51, now)));
        assert!((55..200).all(|now| !super::used(51, now)));
        // Every pass over them that the title's dispatches start asks for it.
        let draw = include_str!("../draw/around.rs");
        for call in ["bounce::rooms(", "bounce::gathered(", "bounce::summed(", "sun::traced(", "world::rooms(", "world::noted(", "world::gathered("] {
            let at = draw.find(&format!("crate::screenprobes::{call}")).expect(call);
            // (Of the world probes also over a pause, `world::goes_on`.)
            let asks = if call.starts_with("world") { "screenprobes::world::goes_on()" } else { "screenprobes::title::in_use()" };
            let asked = draw[..at].rfind(asks).expect(call);
            // (Asked once for a row of them, each of which then names the answer.)
            let named = draw[..at].rfind("if ours && ").is_some_and(|i| i > asked && draw[i..at].lines().count() <= 5);
            assert!(named || draw[asked..at].lines().count() <= 8, "{call} is not asked for beside its call");
        }
    }

    #[test]
    fn a_view_is_all_in_rooms_only_with_next_to_nothing_outside() {
        assert!(super::all_in_rooms(0, 6000) && super::all_in_rooms(119, 6000));
        assert!(!super::all_in_rooms(120, 6000) && !super::all_in_rooms(6000, 6000) && !super::all_in_rooms(0, 0));
    }

    /// The rooms stay our rays' over the frames of a cut and behind the world map, and are not theirs once they ended.
    #[test]
    fn a_short_gap_leaves_the_rooms_to_our_rays() {
        use super::{GAP, without};
        let after = |from: u32, frames: &[(bool, bool)]| frames.iter().fold(from, |n, f| without(n, f.0, f.1));
        assert!(after(u32::MAX, &[(false, false); 5]) >= GAP, "not before the first frame with them");
        let ran = after(u32::MAX, &[(false, false), (true, false)]);
        assert_eq!(ran, 0);
        assert!(after(ran, &[(false, false); 7]) < GAP, "a cut");
        assert_eq!(after(ran, &[(false, false), (true, false)]), 0, "and they run again");
        assert!(after(ran, &[(false, false); GAP as usize]) >= GAP, "a real end");
        assert!(after(ran, &[(false, true)]) >= GAP, "Simple lighting, at once");
    }
}
