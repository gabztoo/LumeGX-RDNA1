//! The light behind cloth in rooms (`LARP_SWRT_CLOTH_BACK=1` with `LARP_SWRT_LIGHT=title`, `swrt_cloth.hlsli`): eight rays out of the
//! back of each probe that stands on a surface light comes through, lit by the title's program as the rooms' rays are, and their
//! mean in the word its gather reads for the light from behind, which `filter` leaves at the front's. Off as built: then nothing here
//! is made or recorded.
use super::rays::{COPIED_FROM, SHADED, readback, wait};
use super::*;

static CODE: [&[u8]; 5] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/cloth_pick.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/cloth_groups.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/cloth_walk.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/cloth_take.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/cloth_mix.dxil")),
];

/// The probes a frame there is room for (`CLOTH_MOST`), their rays, and the groups of 64 rays the title's program sees as probes.
const MOST: u64 = 2048;
const RAYS: u64 = 8;
const GROUPS: u32 = (MOST * RAYS / 64) as u32;
/// The rays' records, then the title's list.
const LIST_AT: u64 = MOST * RAYS * 48;
const HITS: u64 = LIST_AT + GROUPS as u64 * 8;
/// The counts and the list, then two halves of an entry a probe and a word a tile.
const KEPT: u64 = 64 + MOST * 4 + 2 * (MOST * 48 + 32768 * 4);
const SUMS_AT: u64 = 40;
const SUMS: usize = 5;

fn wanted(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::swrttitle::on()
        && *ON.get_or_init(|| {
            let on = wanted(crate::lightset::var("LARP_SWRT_CLOTH_BACK").as_deref());
            if on {
                tracing::info!("software rays: cloth in rooms has the light behind it, with the title's sky where its rays leave (LARP_SWRT_CLOTH_BACK=1)");
            }
            on
        })
}

struct Passes {
    pipes: [ID3D12PipelineState; 5],
    kept: ID3D12Resource,
    hits: ID3D12Resource,
    light: ID3D12Resource,
    args: ID3D12Resource,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Passes {}
// SAFETY: as above.
unsafe impl Sync for Passes {}

fn passes(device: &ID3D12Device, pass: &Pass) -> Option<&'static Passes> {
    static MADE: OnceLock<Option<Passes>> = OnceLock::new();
    let made = || {
        let pipe = |k: usize| crate::pipeline::ours_compute(device, &pass.root, &pass.root_bytes, CODE[k]);
        windows::core::Result::Ok(Passes {
            pipes: [pipe(0)?, pipe(1)?, pipe(2)?, pipe(3)?, pipe(4)?],
            kept: stateless(device, KEPT)?,
            hits: stateless(device, HITS)?,
            light: title::light(device)?,
            args: buffer_for(device, "cloth, the dispatches", 256)?,
        })
    };
    MADE.get_or_init(|| {
        if CODE.iter().any(|c| c.is_empty()) {
            tracing::error!("cloth: this build has no programs for it (no dxc when it was made)");
            return None;
        }
        made().map_err(|e| tracing::error!("cloth: its programs or memory could not be had ({e}): no light from behind it")).ok()
    })
    .as_ref()
}

/// The bytes of the title's frame constants the shader reads.
pub(super) const CONSTANTS_READ: u64 = 0x734;

/// Its programs and memory with the others, before a room asks for them.
pub(super) fn warm(device: &ID3D12Device, pass: &Pass) {
    if on() {
        passes(device, pass);
    }
}

/// The frame whose probes have their light from behind, and which half of what is kept is its own.
static LIT: Mutex<Option<(u64, u32)>> = Mutex::new(None);

/// The back rays of this frame, behind the rooms' own ([`title::light_rays`]), whose bindings stand and stand again after it but for
/// the means.
pub(super) fn rays(list: &HostList, device: &ID3D12Device, pass: &Pass, list7: &ID3D12GraphicsCommandList7, f: &mut title::Frame, set: &dyn Fn()) {
    *LIT.lock().unwrap_or_else(|e| e.into_inner()) = None;
    // (`cloth_sky` reads the title's constants up to there.)
    if !on() || f.constants < CONSTANTS_READ || f.probes == 0 {
        return;
    }
    let Some(t) = passes(device, pass) else { return };
    static TURN: AtomicU64 = AtomicU64::new(0);
    let turn = TURN.fetch_add(1, Relaxed) as u32 & 1;
    let l = &list.list();
    for held in [&t.kept, &t.hits, &t.light, &t.args] {
        list.keep(held);
    }
    // SAFETY: an open list with our root signature bound; our live buffers.
    let ours = |means: &ID3D12Resource| unsafe {
        l.SetComputeRootUnorderedAccessView(P_WORDS, t.kept.GetGPUVirtualAddress());
        l.SetComputeRootUnorderedAccessView(P_MEANS, means.GetGPUVirtualAddress());
        l.SetComputeRoot32BitConstant(P_CONSTANTS, turn, C_COUNT);
    };
    crate::cardzones::own(list, "layer: cloth, rays");
    wait(list7, SHADED, SHADED);
    histfill::use_list(list7, &t.args, false);
    ours(&t.args);
    // SAFETY: as above; live pipelines.
    unsafe {
        l.SetPipelineState(&t.pipes[0]);
        l.Dispatch(f.probes.div_ceil(64) as u32, 1, 1);
        wait(list7, SHADED, SHADED);
        l.SetPipelineState(&t.pipes[1]);
        l.Dispatch(1, 1, 1);
        histfill::use_list(list7, &t.args, true);
        wait(list7, SHADED, SHADED);
        ours(&t.hits);
        l.SetPipelineState(&t.pipes[2]);
        l.ExecuteIndirect(&pass.trace.dispatch, 1, &t.args, 0, None, 0);
    }
    wait(list7, SHADED, title::READ);
    let views = f.passes.views_of(&t.hits, LIST_AT, GROUPS, &t.light);
    let shaded = f.state.shade_ours(list, &f.shade.0, &views, (&pass.trace.dispatch, &t.args));
    wait(list7, SHADED, (title::READ.0, title::READ.1 | D3D12_BARRIER_ACCESS_UNORDERED_ACCESS));
    (f.again)();
    set();
    if shaded {
        crate::cardzones::own(list, "layer: cloth, taken");
        // (A table of its own: the rooms' has their picture of light, which the card reads later than this is written.)
        let (cpu, table) = pass.table_for(list, device);
        let at = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + (k * pass.step) as usize };
        // SAFETY: slots of our heap; live textures, which the list keeps; an open list.
        unsafe {
            device.CreateShaderResourceView(&t.light, Some(&srv(DXGI_FORMAT_R11G11B10_FLOAT, 0)), at(11));
            if let Some(cube) = f.cube {
                device.CreateShaderResourceView(&cube.texture, Some(&srv_faces(DXGI_FORMAT_R11G11B10_FLOAT)), at(7));
                list.keep(&cube.texture);
            }
            l.SetDescriptorHeaps(&[Some(pass.heap_of(table))]);
            l.SetComputeRootDescriptorTable(P_TABLE, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: table });
            ours(&t.hits);
            l.SetPipelineState(&t.pipes[3]);
            l.ExecuteIndirect(&pass.trace.dispatch, 1, &t.args, 0, None, 0);
        }
        wait(list7, SHADED, SHADED);
        told(list, device, list7, &t.kept);
        (f.again)();
        set();
        *LIT.lock().unwrap_or_else(|e| e.into_inner()) = Some((crate::frame::current(), turn));
    }
}

/// Behind the filter: the light from behind over the front's mean, for the probes of [`rays`] in this frame. `words`: what lies at u0.
pub(super) fn mix(list: &HostList, device: &ID3D12Device, pass: &Pass, list7: &ID3D12GraphicsCommandList7, words: u64) {
    let Some((frame, turn)) = LIT.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    let Some(t) = passes(device, pass).filter(|_| frame == crate::frame::current()) else { return };
    crate::cardzones::own(list, "layer: cloth, mixed");
    wait(list7, SHADED, SHADED);
    let l = &list.list();
    // SAFETY: an open list with our root signature and the trace's views bound; our live buffers and pipeline.
    unsafe {
        l.SetComputeRootUnorderedAccessView(P_WORDS, t.kept.GetGPUVirtualAddress());
        l.SetComputeRoot32BitConstant(P_CONSTANTS, turn, C_COUNT);
        l.SetPipelineState(&t.pipes[4]);
        l.ExecuteIndirect(&pass.trace.dispatch, 1, &t.args, 12, None, 0);
        l.SetComputeRoot32BitConstant(P_CONSTANTS, 0, C_COUNT);
        l.SetComputeRootUnorderedAccessView(P_WORDS, words);
    }
    wait(list7, SHADED, SHADED);
}
/// The constant `count` of the shaders' text.
const C_COUNT: u32 = 1;

/// The counts, back from the card in the frames that are counted: a line of what one had.
struct Told(ID3D12Resource, u64);
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Told {}
impl Drop for Told {
    fn drop(&mut self) {
        // SAFETY: our readback buffer of so many words, which nothing writes any more.
        let now = unsafe {
            let mut data = std::ptr::null_mut();
            if self.0.Map(0, Some(&D3D12_RANGE { Begin: 0, End: SUMS * 4 }), Some(&mut data)).is_err() || data.is_null() {
                return;
            }
            let words = data.cast::<[u32; SUMS]>().read_unaligned();
            self.0.Unmap(0, Some(&D3D12_RANGE::default()));
            words
        };
        static LAST: Mutex<Option<([u32; SUMS], u64)>> = Mutex::new(None);
        let last = LAST.lock().unwrap_or_else(|e| e.into_inner()).replace((now, self.1));
        let Some((before, frame)) = last.filter(|l| l.1 < self.1) else { return };
        let of = self.1 - frame;
        // (One of them is counted, `crate::swrttitle::counts`.)
        let each = |k: usize| now[k].wrapping_sub(before[k]);
        tracing::info!("cloth: a frame of the last {of} has {} probes on cloth in rooms (room for {MOST}); of their back rays {} met something, {} left the tree, {} of those have the sky, {} have no answer", each(4), each(0), each(1), each(3), each(2));
    }
}
fn told(list: &HostList, device: &ID3D12Device, list7: &ID3D12GraphicsCommandList7, kept: &ID3D12Resource) {
    if !crate::swrttitle::counts() {
        return;
    }
    let frame = crate::frame::current();
    let Some(back) = readback(device, SUMS as u64 * 4) else { return };
    wait(list7, SHADED, COPIED_FROM);
    // SAFETY: an open list; both buffers live, the range inside them.
    unsafe { list.list().CopyBufferRegion(&back, 0, kept, SUMS_AT, SUMS as u64 * 4) };
    wait(list7, COPIED_FROM, SHADED);
    list.hold(Box::new(Told(back, frame)));
}

#[cfg(test)]
mod tests {
    use super::super::worldcache::tests::Card;
    use super::*;
    use crate::swrt::tree::{self, tests as trees};

    static SMALL_WALK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cloth_walk_small.dxil"));

    #[test]
    fn it_is_off_unless_asked_and_its_sizes_are_the_shaders() {
        assert!(!wanted(None) && !wanted(Some("0")) && !wanted(Some("")) && wanted(Some(" 1 ")));
        let text = include_str!("../swrt_cloth.hlsli");
        for line in [format!("CLOTH_MOST = {MOST};"), format!("CLOTH_RAYS = {RAYS};"), "CLOTH_TILES = 32768;".into(), "CLOTH_ENTRY = 48;".into(), "CLOTH_LIST = 64;".into(), format!("CLOTH_SUMS = {SUMS_AT};")] {
            assert!(text.contains(&line), "{line}");
        }
        // Records are read in one place, which holds the probe's number within them.
        assert_eq!(text.matches("records.Load").count(), 1);
        // The one place where ours works out a sky, and only for a ray out of the back. (By day the title's caches have the title's own for
        // what leaves upwards: `sky_above`.)
        assert_eq!(text.matches("cube_sky(").count(), 1);
        for other in [include_str!("../swrt_title.hlsli"), include_str!("../swrt_fill.hlsli"), include_str!("../swrt_world.hlsli")] {
            // (But for these two of the day's, which are theirs.)
            let other = other.replace("cloth_lit", "").replace("cloth_behind", "");
            assert!(!other.contains("cloth_") && !other.contains("CLOTH_") && !other.contains("cube_sky("));
        }
        // Behind the filter, which writes the same words.
        let pass = include_str!("../screenprobes.rs");
        assert!(pass.find("l.SetPipelineState(&pass.filter);").expect("the filter") < pass.find("cloth::mix(").expect("ours"));
    }

    /// What is kept has no end the card knows of: every place in it is a fixed one, or made by a function that holds it within.
    #[test]
    fn every_place_is_held_within_its_buffer() {
        let text = include_str!("../swrt_cloth.hlsli").replace("\r\n", "\n");
        let code: String = text.lines().map(|l| l.split("//").next().unwrap_or_default()).collect::<Vec<_>>().join("\n");
        for held in ["(turn & 1) * CLOTH_HALF + min(nth, CLOTH_MOST - 1) * CLOTH_ENTRY;", "(turn & 1) * CLOTH_HALF + CLOTH_MOST * CLOTH_ENTRY + min(tile, CLOTH_TILES - 1) * 4;", "CLOTH_LIST + min(nth, CLOTH_MOST - 1) * 4;", "records.Load3(min(p, max(probes, 1u) - 1) * 12)", "min(cloth.Load(cloth_place(nth)), max(probes, 1u) - 1)"] {
            assert_eq!(code.matches(held).count(), 1, "{held}");
        }
        let fixed = ["CLOTH_COUNT,", "CLOTH_COUNT)", "CLOTH_LISTED)", "CLOTH_FRAMES + (turn & 1) * 4)", "CLOTH_FRAMES + cloth_turn * 4", "CLOTH_FRAMES + last * 4)", "CLOTH_SUMS + ", "cloth_tile(", "cloth_place("];
        // (Entries, each made by `cloth_entry` alone.)
        let entries = ["to,", "to + 16,", "own)", "own + 16)", "own + 32,", "at)", "at + 12)", "at + 16)", "had + 32)"];
        let mut places = 0;
        for (at, _) in code.match_indices("cloth.") {
            let place = code[at..].split_once('(').expect("a call").1;
            assert!(fixed.iter().chain(&entries).any(|p| place.starts_with(p)), "{}", place.lines().next().unwrap_or_default());
            places += 1;
        }
        assert!(places > 20, "{places}");
        for name in ["to = ", "own = ", "uint at = "] {
            for (at, _) in code.match_indices(name).filter(|(at, _)| !code[..*at].ends_with(|c: char| c.is_alphanumeric())) {
                assert!(code[at + name.len()..].starts_with("cloth_entry("), "{name}");
            }
        }
        assert_eq!(code.matches("if (gid.x >= CLOTH_GROUPS) return;").count(), 2, "the rays' records");
    }

    fn bytes(w: &[u32]) -> Vec<u8> {
        w.iter().flat_map(|w| w.to_le_bytes()).collect()
    }
    fn words(b: Vec<u8>) -> Vec<u32> {
        b.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
    }
    /// A grey of the packed kind of three small floats, for powers of two and 0.
    fn grey(v: f32) -> u32 {
        let small = |bits: u32| if v == 0.0 { 0 } else { (v.to_bits() >> (23 - bits)) - (112 << bits) };
        small(6) | small(6) << 11 | small(5) << 22
    }
    fn green(e: u32) -> f32 {
        (e >> 9 & 511) as f32 * 2f32.powi((e >> 27) as i32 - 24)
    }

    /// Eight probes in and behind a room of 8 x 10 x 3 m, the camera in its middle, all of them facing it; two of each tile.
    struct Scene {
        card: Card,
        pipes: [ID3D12PipelineState; 5],
        table: (usize, u64),
        views: Vec<(u32, ID3D12Resource)>,
        tree: (ID3D12Resource, u32),
        kept: ID3D12Resource,
        hits: ID3D12Resource,
        args: ID3D12Resource,
        /// All probes, and those of them that are a tile's first.
        probes: (u32, u32),
        held: std::cell::RefCell<Vec<ID3D12Resource>>,
    }
    const OUT: usize = 0; // cloth behind the room, nothing behind it
    const PLAIN: usize = 1; // beside it, and nothing comes through it
    const WALL: usize = 2; // cloth in the room, a wall behind it
    const FAR: usize = 3; // cloth too far out in the tree to say that nothing is behind it
    const BESIDE: usize = 4; // a second probe in OUT's tile, in its plane
    const ACROSS: usize = 5; // one in PLAIN's, across the plane of the cloth
    const EXPOSURE: [f32; 4] = [4.0, 0.25, 8.0, 0.125];
    const PICTURE: f32 = 0.25;
    const NEAR: f32 = 4.0;

    const CLOTH: u32 = 1 << 26;
    /// Normals: towards the camera, and across.
    const US: u32 = 128 | 128 << 16;
    const SIDE: u32 = 255 | 128 << 8 | 128 << 16;
    fn probe(x: u32, y: u32, z: f32, bits: u32, n: u32) -> [u32; 3] {
        [x | y << 13 | bits | 1 << 31, z.to_bits(), n]
    }
    /// Bytes behind a buffer that nothing may read or write.
    const BEHIND: u64 = 256 << 10;
    /// A place in the list no test but the full one fills: an entry at OUT's own place, with a thousand times the light, that no tile
    /// within the buffer names.
    const PLANTED: u32 = 2000;
    fn planted(kept: &mut [u32], half: usize) {
        let at = (64 + MOST as usize * 4 + half * (MOST as usize * 48 + 32768 * 4) + PLANTED as usize * 48) / 4;
        kept[at..at + 4].copy_from_slice(&[96.125f32.to_bits(), 58f32.to_bits(), 6.875f32.to_bits(), US]);
        kept[at + 4..at + 12].copy_from_slice(&[1000f32.to_bits(); 8]);
    }

    impl Scene {
        fn new(code: [&[u8]; 5], card: Card) -> Scene {
            let none = [0, (-1.0f32).to_bits(), US];
            let records = [probe(16, 16, 8.0, CLOTH, US), probe(48, 16, 8.0, 0, US), probe(16, 40, 2.0, CLOTH, US), probe(40, 40, 14.0, CLOTH, US), probe(24, 24, 8.0, 0, US), probe(56, 24, 8.0, 0, SIDE), none, none];
            Scene::of(code, card, &records, 4)
        }
        fn of(code: [&[u8]; 5], card: Card, records: &[[u32; 3]], tiles: u32) -> Scene {
            let r = trees::room(7);
            let mut all = r.all;
            let head = tree::header(r.root, r.world.len() as u32, r.instances as u32, [99.75, 50.0, 3.0], 24.0);
            all[..head.len()].copy_from_slice(&head);
            all.resize(all.len() + 128, 0);
            let at = |buffer: &mut [u32], byte: usize, v: &[f32]| v.iter().enumerate().for_each(|(k, v)| buffer[byte / 4 + k] = v.to_bits());
            let basis = [1.0f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0];
            let mut camera = vec![0u32; 72];
            at(&mut camera, 8, &[0.1, 0.0]);
            at(&mut camera, 16, &basis);
            at(&mut camera, 68, &[64.0, 64.0]);
            let mut globals = vec![0u32; 512];
            at(&mut globals, 944, &[100.0, 50.0, 3.0]);
            at(&mut globals, 0x71c, &[NEAR, 150.0, 1.0, 1.0]);
            // (The last frame's view was the same.)
            let mut sky = vec![0u32; SKY_BYTES as usize / 4];
            at(&mut sky, 128, &basis);
            at(&mut sky, 128 + 36, &[100.0, 50.0, 3.0, 64.0, 64.0]);
            sky[(128 + 56) / 4] = 1;
            let pipes = code.map(|code| crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, code).expect("the program"));
            let table = card.pass.table(&card.device);
            let slot = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: table.0 + (k * card.pass.step) as usize };
            let stencil = card.texture(64, 64, DXGI_FORMAT_R32G32_UINT, 8, &bytes(&[0u32, 8].repeat(64 * 64)), false);
            let light = card.texture(80, 10, DXGI_FORMAT_R11G11B10_FLOAT, 4, &bytes(&[grey(PICTURE); 800]), false);
            // SAFETY: slots of the pass's heap; live textures.
            unsafe {
                card.device.CreateShaderResourceView(&stencil, Some(&srv(DXGI_FORMAT_R32G32_UINT, 0)), slot(1));
                card.device.CreateShaderResourceView(&light, Some(&srv(DXGI_FORMAT_R11G11B10_FLOAT, 0)), slot(11));
            }
            let views = [(P_CAMERA, camera), (P_K_NOW, EXPOSURE.map(f32::to_bits).to_vec()), (P_RECORDS, records.concat()), (P_SKY, sky), (P_GLOBALS, globals)];
            let views = views.into_iter().map(|(p, w)| (p, card.buffer(&bytes(&w)))).collect();
            let tree = (card.buffer(&bytes(&all)), all.len() as u32 * 4);
            let zero = |n: u64| card.buffer(&vec![0u8; n as usize]);
            let (hits, args) = (zero(HITS + BEHIND), zero(256));
            // Behind what is kept: words that read as a tile's probe of frame 1001, whose light would be seen at once ([`planted`]).
            let mut kept = vec![0u32; KEPT as usize / 4];
            kept.extend([(1001 << 12) | PLANTED + 1].repeat(BEHIND as usize / 4));
            for half in 0..2 {
                planted(&mut kept, half);
            }
            let kept = card.buffer(&bytes(&kept));
            Scene { pipes, table, views, tree, kept, hits, args, probes: (records.len() as u32, tiles), held: vec![stencil, light].into(), card }
        }

        /// The title's sky cube, all of one grey.
        fn sky(&self, v: f32) {
            let card = &self.card;
            let mut made: Option<ID3D12Resource> = None;
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: 4,
                Height: 4,
                DepthOrArraySize: 6,
                MipLevels: 1,
                Format: DXGI_FORMAT_R11G11B10_FLOAT,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            let rows = card.input(&bytes(&[grey(v); 64 * 4]));
            // SAFETY: a plain creation, copies on an open list, a slot of the pass's heap.
            unsafe {
                card.device.CreateCommittedResource(&D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() }, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut made).expect("a cube");
                let cube = made.expect("a cube");
                for face in 0..6 {
                    let to = D3D12_TEXTURE_COPY_LOCATION { pResource: std::mem::transmute_copy(&cube), Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: face } };
                    let footprint = D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R11G11B10_FLOAT, Width: 4, Height: 4, Depth: 1, RowPitch: 256 };
                    let from = D3D12_TEXTURE_COPY_LOCATION {
                        pResource: std::mem::transmute_copy(&rows),
                        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT { Offset: 0, Footprint: footprint } },
                    };
                    card.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
                }
                card.list.ResourceBarrier(&[crate::host::transition(&cube, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)]);
                card.run();
                card.device.CreateShaderResourceView(&cube, Some(&srv_faces(DXGI_FORMAT_R11G11B10_FLOAT)), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: self.table.0 + (7 * card.pass.step) as usize });
                self.held.borrow_mut().push(cube);
            }
        }

        /// One frame: what the probes' words are behind it, where `front` stood, and the counts it added. `leave`: at most so many of a
        /// probe's rays are said to have left the tree.
        fn frame(&self, frame: u32, flags: u32, leave: u32) -> (Vec<u32>, [u32; SUMS]) {
            let card = &self.card;
            let (probes, tiles) = self.probes;
            let front: Vec<u32> = (0..probes).map(|p| 0x8abc_d000 | p).collect();
            let means = card.buffer(&bytes(&front));
            let sums = || words(card.read(&self.kept, SUMS_AT, SUMS as u64 * 4));
            let before = sums();
            let mut groups = [1, 1];
            for k in 0..5 {
                let target = match k {
                    1 => &self.args,
                    4 => &means,
                    _ => &self.hits,
                };
                // SAFETY: an open list; live buffers.
                unsafe {
                    let mut views: Vec<(u32, u64)> = self.views.iter().map(|b| (b.0, b.1.GetGPUVirtualAddress())).collect();
                    views.extend([(P_WORDS, self.kept.GetGPUVirtualAddress()), (worldcache::P_TARGET, self.tree.0.GetGPUVirtualAddress()), (P_MEANS, target.GetGPUVirtualAddress())]);
                    bind(&card.list, &card.pass, self.table.1, &views);
                    let mut c = [0u32; CONSTANTS as usize];
                    (c[0], c[C_COUNT as usize], c[2], c[3], c[4], c[5]) = (frame, frame & 1, 64, 64, probes, tiles);
                    (c[7], c[12], c[16], c[20], c[23], c[24]) = (1, 8, 32, self.tree.1, probes.div_ceil(tiles), flags);
                    card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, c.as_ptr().cast(), 0);
                    card.list.SetComputeRoot32BitConstant(P_G4, 0, rays::G4_FILL);
                    card.list.SetPipelineState(&self.pipes[k]);
                    card.list.Dispatch([probes.div_ceil(64), 1, groups[0], groups[0], groups[1]][k], 1, 1);
                }
                card.run();
                if k == 1 {
                    let args = words(card.read(&self.args, 0, 24));
                    assert!(args[0] <= GROUPS && args[3] <= MOST as u32 / 64 && [args[1], args[2], args[4], args[5]] == [1; 4], "its dispatches: {args:?}");
                    groups = [args[0], args[3]];
                }
                if k == 2 && leave < 8 {
                    let mut records = words(card.read(&self.hits, 0, HITS));
                    for ray in 0..64 {
                        if ray % 8 >= leave as usize && records[ray * 12 + 9] == 2 {
                            records[ray * 12 + 9] = 3;
                        }
                    }
                    let changed = card.input(&bytes(&records));
                    // SAFETY: an open list; live buffers of that size.
                    unsafe { card.list.CopyBufferRegion(&self.hits, 0, &changed, 0, HITS) };
                    card.run();
                }
            }
            let now = sums();
            let behind = words(card.read(&self.kept, KEPT, BEHIND));
            assert!(behind.iter().all(|&w| w == (1001 << 12) | PLANTED + 1), "nothing is written behind what is kept");
            assert!(words(card.read(&self.hits, HITS, BEHIND)).iter().all(|&w| w == 0), "nor behind the rays' records");
            (words(card.read(&means, 0, u64::from(probes) * 4)), std::array::from_fn(|k| now[k] - before[k]))
        }
    }

    /// What cloth in rooms gets from behind it: the sky where nothing is, what stands there otherwise, never the sky through a wall
    /// or by one ray or two, nothing by a black night; and every other probe keeps its word to the bit.
    #[test]
    fn cloth_has_the_light_behind_it() {
        let _one = crate::softdevice::one();
        if SMALL_WALK.is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        cloth_is_lit([CODE[0], CODE[1], SMALL_WALK, CODE[3], CODE[4]], Card::software);
    }
    /// The same on the card, by the programs of play.
    #[test]
    #[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored the_card_lights_cloth"]
    fn the_card_lights_cloth_from_behind() {
        cloth_is_lit(CODE, Card::new);
    }
    fn cloth_is_lit(code: [&[u8]; 5], card: fn() -> Card) {
        const DAY: u32 = HY_SKY_CUBE | HY_REPROJECT | HY_EYE;
        let kept = |w: &[u32], p: usize| w[p] == 0x8abc_d000 | p as u32;
        let scene = || Scene::new(code, card());
        let s = scene();
        let cube = 1.0 / 32.0;
        s.sky(cube);
        let (day, sums) = s.frame(1000, DAY, 8);
        println!("words {:?}, counts {sums:?}", (0..8).map(|p| if kept(&day, p) { -1.0 } else { green(day[p]) }).collect::<Vec<_>>());
        for p in [PLAIN, ACROSS, 6, 7] {
            assert!(kept(&day, p), "probe {p} is no cloth: its word stays");
        }
        assert_eq!((sums[4], sums[0], sums[1], sums[2]), (4, 8, 16, 8), "four on cloth: one with a wall behind it, two with nothing, one too far out");
        assert!((4..=12).contains(&sums[3]), "half of the rays that leave go up: {}", sums[3]);
        // (The sky counts four times near the camera, a little less these nine metres off, over the exposure.)
        let whole = cube * 8.0 * (NEAR + (1.0 - NEAR) * 9.7 / 150.0) * EXPOSURE[1];
        for p in [OUT, BESIDE] {
            let share = green(day[p]) / whole;
            assert!((2.0 / 8.0..6.0 / 8.0).contains(&share), "probe {p}: {share} of the sky's light {whole}");
        }
        let wall = green(day[WALL]);
        assert!(wall > 0.0 && wall <= PICTURE * EXPOSURE[2] * EXPOSURE[1] * 1.01, "what the title says of the wall: {wall}");
        assert_eq!(day[FAR] & 0x07ff_ffff, 0, "no answer is no sky");
        // The next frame's sky is black: half of the light is the last frame's, a cut has none of it, and the wall's stays.
        s.sky(0.0);
        let (next, _) = s.frame(1001, DAY, 8);
        for p in [OUT, BESIDE] {
            assert!((green(next[p]) / green(day[p]) - 0.5).abs() < 0.2, "probe {p}: {} after {}", green(next[p]), green(day[p]));
        }
        assert!((green(next[WALL]) / wall - 1.0).abs() < 0.02);
        let (cut, _) = s.frame(1002, DAY | HY_RESET, 8);
        assert!([OUT, BESIDE].iter().all(|&p| cut[p] & 0x07ff_ffff == 0), "black behind it, however bright the room is");
        // A wall behind the cloth: a sky of a thousand times the light changes nothing; nor does it where two of the rays leave.
        let s = scene();
        s.sky(32.0);
        let (bright, _) = s.frame(1000, DAY, 8);
        assert_eq!(bright[WALL], day[WALL], "no sky through a wall");
        assert!(green(bright[OUT]) > 100.0 * green(day[OUT]));
        let s = scene();
        s.sky(32.0);
        let (few, sums) = s.frame(1000, DAY, 2);
        assert_eq!((sums[1], sums[3]), (4, 0), "two of eight are not enough");
        assert!([OUT, BESIDE].iter().all(|&p| few[p] & 0x07ff_ffff == 0));
        // Without the title's cube there is no sky.
        let s = scene();
        s.sky(32.0);
        assert_eq!(s.frame(1000, DAY & !HY_SKY_CUBE, 8).0[OUT] & 0x07ff_ffff, 0);
    }

    /// Where a place could lie outside its buffer: no probe on cloth at all, more than the list holds, tiles past the map's end, a
    /// probe at the picture's last pixel. The buffers have words behind them that would
    /// be seen in the light if they were taken, and nothing is written there. (A word that is read and then not used shows nowhere: that
    /// none is, [`every_place_is_held_within_its_buffer`] says.)
    #[test]
    fn cloth_reads_and_writes_only_its_own() {
        let _one = crate::softdevice::one();
        if SMALL_WALK.is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        cloth_keeps_to_itself([CODE[0], CODE[1], SMALL_WALK, CODE[3], CODE[4]], Card::software);
    }
    #[test]
    #[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored the_card_keeps_cloth"]
    fn the_card_keeps_cloth_to_its_own() {
        cloth_keeps_to_itself(CODE, Card::new);
    }
    fn cloth_keeps_to_itself(code: [&[u8]; 5], card: fn() -> Card) {
        const DAY: u32 = HY_SKY_CUBE | HY_REPROJECT | HY_EYE;
        let kept = |w: &[u32], p: usize| w[p] == 0x8abc_d000 | p as u32;
        let none = [0, (-1.0f32).to_bits(), US];
        let cube = 1.0 / 32.0;
        let most = cube * 8.0 * NEAR * EXPOSURE[1];
        // Nobody on cloth: no groups, nothing changes. Twice, so that a list of before is not taken again.
        let s = Scene::of(code, card(), &[probe(16, 16, 8.0, 0, US), none, none, none], 4);
        s.sky(cube);
        for frame in [1000, 1001] {
            let (w, sums) = s.frame(frame, DAY, 8);
            assert!((0..4).all(|p| kept(&w, p)) && sums == [0; SUMS]);
        }
        // One probe a tile past the map, at the last pixel, in both halves and with a last frame.
        let far = 39_990;
        let mut records = vec![none; 40_000];
        records[far] = probe(16, 16, 8.0, CLOTH, US);
        records[39_999] = probe(63, 63, 6.2, CLOTH, US);
        let s = Scene::of(code, card(), &records, 40_000);
        s.sky(cube);
        for frame in 1000..1004 {
            let (w, sums) = s.frame(frame, DAY, 8);
            assert_eq!(sums[4], 2);
            for p in [far, 39_999] {
                let light = green(w[p]);
                assert!(light > 0.0 && light <= most, "frame {frame}, probe {p}: {light}, at most {most}");
            }
            assert!((0..40_000).all(|p| p == far || p == 39_999 || kept(&w, p)));
        }
        // More than the list holds: that many have theirs, the others keep their word.
        let s = Scene::of(code, card(), &vec![probe(16, 16, 8.0, CLOTH, US); 3000], 3000);
        s.sky(cube);
        for frame in [1002, 1003] {
            let (w, sums) = s.frame(frame, DAY, 8);
            assert_eq!(sums[4] as u64, MOST);
            assert_eq!((0..3000).filter(|&p| kept(&w, p)).count(), 3000 - MOST as usize);
            assert!((0..3000).all(|p| kept(&w, p) || green(w[p]) <= most));
        }
    }
}
