//! Our light's passes in the order the title's dispatches bring them, on Windows' software device, held to what they say of their root
//! buffers (`crate::rootbounds`). For tests alone.
use super::*;
use windows::core::s;

/// Everything both lights' passes are compiled of, with all that can be switched on in each (`crate::rootbounds`' look at them all).
pub(crate) fn compile_all() {
    let most = ["WORLD_CACHE", "PROBE_TERMS", "OCC_OWN", "OCC_START", "OCC_THIN", "OCC_NO_BODIES", "KEPT_LIGHT", "STREET_LIGHT", "CAR_SHADE", OWN_RAYS, "LAMP_PICTURES"];
    let nearest = source_with(true, true, &[&most[..], &[PIXEL_NEAREST]].concat());
    let no_kept = ["WORLD_CACHE", "PROBE_TERMS", "OCC_OWN", "CAR_SHADE", "LAMP_PICTURES"];
    let full = source_with(true, true, &most);
    let bare = source_with(true, true, &no_kept);
    let small = lean::small_text(&full).expect("the store's text");
    let simple = format!("{}{full}\r\n{}", "#define SIMPLE_SIGNS 1\r\n", include_str!("../screenprobes_simple.hlsl"));
    let kinds = traced::KINDS.map(|k| format!("{k}{full}"));
    let mut jobs: Vec<(&str, windows::core::PCSTR)> = Vec::new();
    for e in [
        s!("fill"), s!("clear"), s!("lit"), s!("sky_mean"), s!("place"), s!("reflect_exits"), s!("keep_view"), s!("lamp_level"), s!("filter"), s!("trace_frame"), s!("trace_planes"), s!("trace_lists"),
        s!("trace_groups"), s!("occ_scroll"), s!("occ_carve"), s!("occ_solid"), s!("reflection_fill"), s!("car_shade"), s!("kept_find"), s!("kept_means"), s!("kept_groups"), s!("kept_air"), s!("street_find"), s!("street_cells"),
        s!("street_levels"), s!("cache_room"), s!("cache_fill"), s!("cache_emitters"),
    ] {
        jobs.push((&full, e));
    }
    jobs.extend([s!("trace"), s!("reflect_exits"), s!("kept_find"), s!("street_find")].map(|e| (nearest.as_str(), e)));
    jobs.extend(kinds.iter().map(|k| (k.as_str(), s!("trace"))));
    jobs.extend([(bare.as_str(), s!("trace")), (bare.as_str(), s!("trace_frame"))]);
    jobs.extend([s!("view_rows"), s!("rows_table"), s!("exits_near"), s!("cache_fill_mean"), s!("cache_room"), s!("cache_emitters")].map(|e| (small.as_str(), e)));
    jobs.push((&simple, s!("simple_probes")));
    let listed = simple::listed(&simple);
    jobs.extend([s!("simple_probes"), s!("simple_lists"), s!("simple_groups")].map(|e| (listed.as_str(), e)));
    jobs.extend([s!("fill"), s!("back"), s!("list_start"), s!("list"), s!("fill_listed"), s!("back_listed"), s!("list_end"), s!("moved")].map(|e| (histfill::SOURCE, e)));
    jobs.extend([s!("grid"), s!("texel"), s!("copy")].map(|e| (score::SOURCE, e)));
    jobs.extend([s!("vote"), s!("settle"), s!("ask"), s!("pick"), s!("number"), s!("turned"), s!("fill")].map(|e| (mirrorroom::SOURCE, e)));
    jobs.extend([s!("shade"), s!("back"), s!("known"), s!("forget")].map(|e| (bodyshade::SOURCE, e)));
    let steady = simple::steady_text();
    jobs.extend([s!("simple_level"), s!("simple_probes")].map(|e| (steady.as_str(), e)));
    let ambient = [false, true].map(crate::ambient::texts);
    jobs.extend(ambient.iter().flatten().map(|t| (t.as_str(), s!("main"))));
    crate::ours::many(&jobs, s!("cs_5_1")).expect("they compile");
    // (These two through a door of their own, for their tables without an end.)
    lamppics::unbounded(include_str!("../screenprobes_lamppics.hlsl"), s!("lamp_pictures")).expect("it compiles");
    lamppics::unbounded(include_str!("../screenprobes_means.hlsl"), s!("picture_means")).expect("it compiles");
}

use crate::rootbounds::guard::{self, words as memory};
use places::tests::placed;

/// The pictures and the probes' grids (`GRIDS`: global illumination low, medium to high, ultra) the order is run at: the rows of the
/// usual screens, and two heights an upscaler gives, whose tiles do not come out even.
const SIZES: [(u32, u32); 6] = [(1280, 720), (1920, 1080), (2560, 1440), (3840, 2160), (1707, 960), (1129, 635)];
/// Metres: the camera stands in the middle of the tree's room.
const EYE: [f32; 3] = [0.0, 0.0, 0.0];

fn text(resource: This, written: bool) -> View {
    if written { View::Unordered(resource as usize, 0, None) } else { View::Shader(resource as usize, None) }
}
/// A texture as the title makes one.
fn titles(format: DXGI_FORMAT, (w, h, layers): (u32, u32, u16), flags: D3D12_RESOURCE_FLAGS) -> This {
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, CreationNodeMask: 1, VisibleNodeMask: 1, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(w),
        Height: h,
        DepthOrArraySize: layers,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: flags,
        ..Default::default()
    };
    let mut made: This = std::ptr::null();
    crate::resource::create_committed(std::ptr::null(), std::ptr::from_ref(&heap).cast(), 0, std::ptr::from_ref(&desc).cast(), 0, std::ptr::null(), &crate::resource::PAGEABLE_IIDS[0], &mut made);
    assert!(!made.is_null(), "a texture of {format:?}");
    crate::resource::host_copy(made).expect("its copy");
    made
}

/// The title's side of a frame: its memory and what its programs have bound.
struct Titles {
    views: Vec<(&'static str, Vec<(&'static str, u8, u32, View)>)>,
    device: ID3D12Device,
}
impl Titles {
    fn new(device: &ID3D12Device) -> Titles {
        Titles { views: Vec::new(), device: device.clone() }
    }
    fn part(&self, what: &str, bytes: u64) -> u64 {
        // (A part that ends within a word is as long as the word.)
        guard::part(&self.device, what, bytes.next_multiple_of(4)).0
    }
    fn args(&self, groups: u32) -> (ID3D12Resource, u64) {
        let (at, buffer, from) = guard::part(&self.device, "arguments", 12);
        memory(at, 3).copy_from_slice(&[groups, 1, 1]);
        (buffer, from)
    }
    fn of(&self, program: &str) -> &[(&'static str, u8, u32, View)] {
        &self.views.iter().find(|v| v.0 == program).expect("a program").1
    }

    /// The frame's constants: the cache's and the world probes' grids of `levels` levels about the camera, the smoke's volume.
    fn constants(&self, levels: u32) -> u64 {
        let at = self.part("frame's constants", 2044);
        let w = memory(at, 511);
        let mut put = |byte: usize, v: &[f32]| v.iter().enumerate().for_each(|(k, v)| w[byte / 4 + k] = v.to_bits());
        put(944, &EYE);
        for l in 0..5usize {
            let half = 6.0 * (1 << l) as f32;
            put(0x594 + 16 * l, &[EYE[0], EYE[1], EYE[2], half]);
            put(0x410 + 16 * l, &[EYE[0], EYE[1], EYE[2], half]);
        }
        for l in 0..5usize {
            put(0x5f0 + 16 * l, &[6.0 * (1 << l) as f32]);
            put(0x46c + 16 * l, &[6.0 * (1 << l) as f32]);
        }
        put(0x3f8, &[0.5, 0.0686]);
        put(0x71c, &[1.0, 50.0]);
        put(0x728, &[1.0]);
        for (byte, v) in [(0x58c, 32), (0x590, 32), (0x730, levels), (0x408, 32), (0x40c, 32), (0x72c, levels), (0x3ec, 32), (0x3f0, 16), (0x3f4, 64), (0x568, 5), (0x574, 6)] {
            w[byte / 4] = v;
        }
        at
    }

    /// All of a picture's: `grid` of the probes, `levels` of the title's caches (3 at global illumination low).
    fn scene(&mut self, (w, h): (u32, u32), (tile, sets): (u32, u32), levels: u32) {
        self.views.clear();
        let uav = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        let (across, down) = (w.div_ceil(tile), h.div_ceil(tile));
        let tiles = across * down;
        let probes = u64::from(tiles * sets);
        let c = "compute";
        let globals = self.constants(levels);
        let globals_view = || placed(false, globals, 511, 4);
        // The camera looks along y: 90 degrees across and the picture's shape up.
        let camera = self.part("camera", 96);
        {
            let m = memory(camera, 24);
            let mut put = |byte: usize, v: &[f32]| v.iter().enumerate().for_each(|(k, v)| m[byte / 4 + k] = v.to_bits());
            put(8, &[0.1, 0.0]);
            put(16, &[1.0, 0.0, 0.0, 0.0, 0.0, h as f32 / w as f32, 0.0, 1.0, 0.0]);
            put(68, &[w as f32, h as f32]);
        }
        let exposure = [0, 1].map(|_| {
            let at = self.part("exposure", 16);
            memory(at, 4).copy_from_slice(&[1.0f32, 1.0, 1.0, 0.125].map(f32::to_bits));
            at
        });
        // The probes' first of each tile: rooms to the left, the street to the right, cloth and people among them, the sky on top.
        let records = self.part("probes' records", probes * 12);
        let m = memory(records, probes as usize * 3);
        for p in 0..probes as u32 {
            let t = p % tiles;
            let (x, y) = ((t % across) * tile + tile / 2, (t / across) * tile + tile / 2);
            let (x, y) = (x.min(w - 1), y.min(h - 1));
            let z = if p >= tiles || y < h / 8 { -1.0f32 } else { 2.0 + (t % 7) as f32 * 0.4 };
            let marks = if t % 11 == 0 { 1 << 26 } else { 0 };
            m[p as usize * 3..][..3].copy_from_slice(&[x | y << 13 | marks, z.to_bits(), 128 | 5 << 8 | 128 << 16]);
        }
        let flags = self.part("probes' flags", probes * 2);
        let (means, ages, pairs, four) = (self.part("probes' means", probes * 4), self.part("probes' ages", probes), self.part("probes' pairs", probes * 2), self.part("probes' words", probes * 4));
        let image = titles(DXGI_FORMAT_R32_UINT, (2048, (probes as u32).div_ceil(256) * 8, 1), uav);
        let depth = titles(DXGI_FORMAT_R32G8X24_TYPELESS, (w, h, 1), D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL);
        let shared = |v: &mut Vec<(&'static str, u8, u32, View)>| {
            v.push((c, 0, 58, text(depth, false)));
            v.push((c, 0, 28, globals_view()));
            v.push((c, 0, 20, globals_view()));
        };
        let bytes = |at: u64, len: u64| placed(true, at, len as u32, 1);
        let mut filter = vec![
            (c, 1, 3, placed(false, camera, 24, 4)),
            (c, 0, 35, placed(false, records, probes as u32, 12)),
            (c, 0, 23, placed(false, exposure[0], 4, 4)),
            (c, 0, 38, placed(false, exposure[1], 4, 4)),
            (c, 1, 10, bytes(flags, probes * 2)),
            (c, 1, 11, bytes(means, probes * 4)),
            (c, 1, 12, bytes(ages, probes)),
            (c, 1, 13, text(image, true)),
        ];
        shared(&mut filter);
        let inject_a = self.part("inject's flags", probes * 2);
        let inject = vec![(c, 1, 10, bytes(inject_a, probes * 2)), (c, 1, 11, bytes(pairs, probes * 2)), (c, 1, 12, bytes(four, probes * 4))];
        // The title's lamps: 40, a few of each kind, and their list in the picture's tiles.
        const LAMPS_THERE: u32 = 40;
        let (lamps, colours, told) = (self.part("lamps", u64::from(LAMPS_THERE) * LAMP_BYTES), self.part("lamps' colours", u64::from(LAMPS_MOST) * 16), self.part("lamps' constants", 16));
        for i in 0..LAMPS_THERE {
            let at = lamps + u64::from(i) * LAMP_BYTES;
            let m = memory(at, 128);
            for (k, v) in [(i % 7) as f32 - 3.0, (i % 5) as f32 - 2.0, 1.0].into_iter().enumerate() {
                m[k] = v.to_bits();
            }
            (m[4], m[6], m[0x58 / 4]) = (i, (i % 4) << 30, 100f32.to_bits());
            memory(colours + u64::from(i) * 16, 4).copy_from_slice(&[1f32.to_bits(); 4]);
        }
        memory(told, 4)[3] = LAMPS_THERE;
        let list = titles(DXGI_FORMAT_R32_UINT, (w.div_ceil(8), h.div_ceil(8), 13), uav);
        let cube = titles(DXGI_FORMAT_R11G11B10_FLOAT, (128, 128, 6), uav);
        let albedo = titles(DXGI_FORMAT_R8G8B8A8_TYPELESS, (w, h, 1), uav);
        let (light, counts, old_depth) = (titles(DXGI_FORMAT_R32_UINT, (w, h, 1), uav), titles(DXGI_FORMAT_R8_UINT, (w, h, 1), uav), titles(DXGI_FORMAT_R16_FLOAT, (w, h, 1), uav));
        let resolve = vec![(c, 1, 0, View::Constant(camera, 96)), (c, 0, 28, globals_view()), (c, 1, 22, text(light, true)), (c, 1, 17, text(counts, true)), (c, 1, 16, text(old_depth, true))];
        let colour = titles(DXGI_FORMAT_R16G16B16A16_FLOAT, (w, h, 1), uav);
        // The cache and the world probes: fewer entries at the lowest quality, and lists with places past them.
        let (cells, worlds, level) = (if levels == 3 { 24_576u64 } else { 32_768 }, if levels == 3 { 3_072u64 } else { 4_096 }, 32_768u64);
        let all = u64::from(levels) * level;
        let (cache_far, world_far, world_light) = (titles(DXGI_FORMAT_R16_FLOAT, (128 * 10, cells as u32 / 128 * 10, 1), uav), titles(DXGI_FORMAT_R16_FLOAT, (128 * 18, worlds as u32 / 128 * 18, 1), uav), titles(DXGI_FORMAT_R32_UINT, (128 * 18, worlds as u32 / 128 * 18, 1), uav));
        let marks = self.part("cells' marks", all);
        let table = self.part("world probes' table", all * 4);
        memory(table, all as usize).iter_mut().enumerate().for_each(|(k, w)| *w = if k % 3 == 0 { u32::MAX } else { (k as u32 % (worlds as u32 + 9)) | 7 << 17 | 1 << 31 });
        let gather = |what: &'static str, many: u64, entries: u64, ray: u64, slot: (u8, u32), far: This| {
            let items = self.part("list of probes", many * 8);
            for (k, two) in memory(items, many as usize * 2).chunks_exact_mut(2).enumerate() {
                let k = k as u32;
                // (Every seventh names a tile the title's buffers have not.)
                (two[0], two[1]) = ((k * 97 % 32_768) | (k % levels) << 29, if k % 7 == 6 { entries as u32 + k } else { k * 31 % entries as u32 });
            }
            let told = self.part("its constants", 0x58);
            let (own, counts) = (self.part(what, entries * ray), self.part("hits of its tiles", entries * 4));
            let (rooms, nearest) = (self.part("its tiles' rooms", entries * 4), self.part("its tiles' nearest", entries * 4));
            let harmonics = self.part("its harmonics", entries * 56);
            let walk = vec![
                (c, 1, 0, placed(false, items, many as u32, 8)),
                (c, 0, 20, globals_view()),
                (c, 1, 17, View::Constant(told, 0x58)),
                (c, 1, 10, placed(true, own, (entries * ray / 64) as u32, 64)),
                (c, slot.0, slot.1, placed(true, marks, all as u32, 1)),
                (c, 1, 9, placed(true, counts, entries as u32, 4)),
                (c, 1, 15, text(far, true)),
            ];
            let rooms = vec![(c, 1, 3, placed(false, rooms, entries as u32, 4)), (c, 1, 5, placed(false, nearest, entries as u32, 4))];
            (walk, rooms, vec![(c, 1, 3, placed(true, harmonics, entries as u32, 56))])
        };
        let (cache, cache_rooms, summed) = gather("cache's records", 1024, cells, 384, (1, 8), cache_far);
        let (world, world_rooms, _) = gather("world probes' records", 128, worlds, 1536, (0, 91), world_far);
        let filtered = vec![(c, 0, 20, globals_view()), (c, 0, 37, placed(false, table, all as u32, 4)), (c, 1, 2, text(world_far, false)), (c, 1, 5, text(world_light, false))];
        // The sun: all cells in use, and those only asked for.
        let (many, sun) = (self.part("counts of cells", 17 * 4), self.part("sun's constants", 284));
        memory(many, 17).fill(3000);
        memory(sun + 272, 3).copy_from_slice(&[0.4f32, 0.3, -0.8].map(f32::to_bits));
        let sun_views = |t: &Titles, in_use: bool| {
            let wide = if in_use { 2 } else { 1 };
            let items = t.part("list of cells", 3000 * 4 * wide);
            for (k, words) in memory(items, 3000 * wide as usize).chunks_exact_mut(wide as usize).enumerate() {
                let k = k as u32;
                words[0] = if in_use { (k * 13 % 32_768) | (k % levels) << 29 } else { k * 29 % all as u32 };
            }
            vec![
                (c, 1, if in_use { 0 } else { 5 }, placed(false, items, 3000, 4 * wide as u32)),
                (c, 0, 20, globals_view()),
                (c, 1, 2, placed(false, many, 17, 4)),
                (c, 1, 1, placed(false, sun, 71, 4)),
                (c, 1, 6, placed(true, marks, all as u32, 1)),
            ]
        };
        let (in_use, asked) = (sun_views(self, true), sun_views(self, false));
        let rows = self.part("camera's rows", 0x38);
        memory(rows + 16, 9).copy_from_slice(&[1.0f32, 0.0, 0.0, 0.0, 0.0, 0.6, 0.0, 1.0, 0.0].map(f32::to_bits));
        let smoke = vec![(c, 0, 20, globals_view()), (c, 0, 37, placed(false, table, all as u32, 4)), (c, 1, 7, View::Constant(rows, 0x38))];
        // The emitters: two sets, the second's table shorter than its records.
        let curve = self.part("emitters' constants", 32);
        memory(curve, 5).copy_from_slice(&[1.0f32, 0.1, 0.05, 1.0, 1.0].map(f32::to_bits));
        let emitters_counts = self.part("emitters' counts", 8);
        memory(emitters_counts, 2).fill(64);
        let sets = [40u64, 23].map(|n| {
            let records = self.part("emitters' records", n * 128);
            for i in 0..n {
                memory(records + i * 128 + 0x40, 1)[0] = 0x100;
            }
            (records, n)
        });
        let tables = [self.part("emitters' table", 40 * 16), self.part("emitters' second table", 20 * 16)];
        let lit = titles(DXGI_FORMAT_R16G16B16A16_FLOAT, (1, 1, 1), uav);
        let emitters = vec![
            (c, 1, 9, View::Constant(curve, 32)),
            (c, 1, 3, placed(false, emitters_counts, 2, 4)),
            (c, 0, 98, text(lit, false)),
            (c, 1, 2, placed(false, sets[0].0, sets[0].1 as u32, 128)),
            (c, 1, 4, placed(false, sets[1].0, sets[1].1 as u32, 128)),
            (c, 1, 6, placed(true, tables[0], 40, 16)),
            (c, 1, 5, placed(true, tables[1], 20, 16)),
        ];
        self.views = vec![
            (INJECT, inject),
            (FILTER, filter),
            (LAMPS, vec![(c, 0, 27, placed(false, lamps, LAMPS_THERE, 512)), (c, 0, 30, placed(false, colours, LAMPS_MOST, 16)), (c, 1, 2, View::Constant(told, 16))]),
            (lampterm::tests_list(), vec![(c, 1, 4, text(list, false))]),
            (RAY_MISS, vec![(c, 1, 0, text(cube, false))]),
            (GATHER, vec![(c, 1, 0, text(albedo, false))]),
            (RESOLVE, resolve),
            // (What it reads as its history: the light of the frame before.)
            ("history", vec![(c, 1, 5, text(light, false))]),
            ("activate", vec![(c, 0, 28, globals_view())]),
            ("lit", vec![(c, 1, 0, text(colour, false))]),
            ("cache", cache),
            ("cache rooms", cache_rooms),
            ("summed", summed),
            ("world", world),
            ("world rooms", world_rooms),
            ("filtered", filtered),
            ("sun in use", in_use),
            ("sun asked", asked),
            ("smoke", smoke),
            ("emitters", emitters),
            ("cached", vec![(c, 0, 20, globals_view())]),
        ];
        self.stands(depth, (w, h));
    }

    /// The scene's depth and stencil: the sky above, a room to the left with people and things that move, the street to the right with a
    /// vehicle.
    fn stands(&self, depth: This, (w, h): (u32, u32)) {
        let copy = crate::resource::host_copy_made(depth).expect("its copy");
        let host = crate::host::host().expect("the host");
        let list = host.new_list().expect("a list");
        // SAFETY: a view of a live depth texture in a heap that lives until the list has run.
        unsafe {
            let heap: ID3D12DescriptorHeap = self.device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_DSV, NumDescriptors: 1, ..Default::default() }).expect("a heap");
            let at = heap.GetCPUDescriptorHandleForHeapStart();
            let view = D3D12_DEPTH_STENCIL_VIEW_DESC { Format: DXGI_FORMAT_D32_FLOAT_S8X24_UINT, ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D, ..Default::default() };
            self.device.CreateDepthStencilView(&copy.texture, Some(&view), at);
            let l = list.list();
            let fill = |z: f32, mark: u8, (x0, y0, x1, y1): (u32, u32, u32, u32)| {
                let r = windows::Win32::Foundation::RECT { left: (x0 * w / 16) as i32, top: (y0 * h / 16) as i32, right: (x1 * w / 16) as i32, bottom: (y1 * h / 16) as i32 };
                let d = if z > 0.0 { 1.0 - 0.1 / z } else { 0.0 };
                l.ClearDepthStencilView(at, D3D12_CLEAR_FLAG_DEPTH | D3D12_CLEAR_FLAG_STENCIL, d, mark, Some(&[r]));
            };
            fill(0.0, 0, (0, 0, 16, 16));
            fill(3.0, 8, (0, 2, 9, 9));
            fill(2.0, 8, (0, 9, 9, 16));
            fill(1.5, 9, (3, 5, 5, 14));
            fill(6.0, 0, (9, 4, 16, 10));
            fill(3.5, 0, (9, 10, 16, 16));
            fill(3.0, 2, (11, 8, 14, 13));
        }
        list.close();
        host.execute(&[&list]);
        host.finish_for_test();
        list.release();
    }
}

thread_local! {
    /// How many frames were shaded by so many bodies.
    static SHADED: std::cell::RefCell<std::collections::BTreeMap<usize, u32>> = const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
}
/// Vehicles and people about the camera, some behind it and some past the grid's end.
fn standing(n: usize) -> Vec<crate::bodies::Body> {
    let one = |i: usize| crate::bodies::Body {
        person: i % 4 == 3,
        in_room: i % 2 == 1,
        at: [(i % 5) as f32 * 3.0 - 6.0, (i as f32) * 1.9 - 6.0 + 9.0 * f32::from(i == 0), -1.6],
        ahead: [0.0, 1.0, 0.0],
        right: [1.0, 0.0, 0.0],
        up: [0.0, 0.0, 1.0],
        half: if i % 4 == 3 { [0.3, 0.3] } else { [2.3 + (i % 3) as f32 * 3.5, 0.95] },
        height: 1.5 + (i % 3) as f32,
    };
    (0..n).map(one).collect()
}

/// A frame's dispatches in the title's order, each followed by what ours does behind it or in its stead.
/// `bodies`: how many vehicles and people stand about. Whether the light of the frame before was put back, and this one's shaded.
fn frame(t: &Titles, state: &mut crate::draw::State, sent: &[(ID3D12Resource, u64); 3], bodies: usize) -> [bool; 2] {
    let mut light = [false; 2];
    crate::bodies::stand_for_test(standing(bodies));
    let host = crate::host::host().expect("the host");
    let list = host.new_list().expect("a list");
    for program in [LAMPS, lampterm::tests_list(), RAY_MISS, GATHER] {
        noted(program, t.of(program));
    }
    noted("activate", t.of("activate"));
    let [cache, world, sun] = sent;
    // (As `crate::draw` asks before each.)
    if crate::swrttitle::on() {
        if title::in_use() && crate::swrtfill::on() {
            bounce::gathered(&list, state, t.of("cache"), (&cache.0, cache.1));
            bounce::rooms(&list, state, t.of("cache rooms"));
            bounce::summed(&list, state, t.of("summed"));
        }
        if title::in_use() && crate::swrtsun::on() {
            sun::traced(&list, state, t.of("sun in use"), (&sun.0, sun.1), 0);
            sun::traced(&list, state, t.of("sun asked"), (&sun.0, sun.1), 16);
        }
        if crate::swrtworld::on() {
            if world::goes_on() {
                world::gathered(&list, state, t.of("world"), (&world.0, world.1));
                world::rooms(&list, state, t.of("world rooms"));
            }
            world::noted(t.of("filtered"));
        }
        smoke::lit(&list, state, t.of("smoke"));
    }
    if watched("cached") || worldcache::on() {
        worldcache::noted("", t.of("cached"));
    }
    assert!(dispatched(&list, state, INJECT, t.of(INJECT)) == Done::Written, "ours stands for the title's");
    assert!(dispatched(&list, state, FILTER, t.of(FILTER)) == Done::Written, "ours stands for the title's");
    if body_shade_wanted(RESOLVE) {
        light[0] = body_shade_before(&list, t.of("history"));
    }
    noted(RESOLVE, t.of(RESOLVE));
    if history_fill_after(RESOLVE) {
        history_fill_dispatched(&list, t.of(RESOLVE));
    }
    if body_shade_wanted(RESOLVE) {
        light[1] = body_shade_dispatched(&list, t.of(RESOLVE));
        SHADED.with_borrow_mut(|s| *s.entry(bodies).or_default() += u32::from(light[1]));
    }
    cache_emitters(&list, t.of("emitters"));
    if let View::Shader(colour, _) = t.of("lit")[0].3 {
        lit(&list, state, colour as This, false);
        // (Behind the title's misses of its reflections' rays, over a picture of theirs.)
        if let Some(target) = crate::resource::host_copy_made(colour as This) {
            reflections_filled(&list, state, &target);
        }
    }
    list.close();
    host.execute(&[&list]);
    host.finish_for_test();
    state.clear();
    list.release();
    crate::queue::a_frame_for_test();
    crate::frame::pass_for_test();
    light
}

/// So many frames our rays' light is taken in and then shown before the title's program is ready (`rays::ease`: the pieces fill first).
const ALONE: usize = 16;

/// The one process of a set of switches: every size and grid, both lights, a few frames each.
#[test]
#[ignore = "a process of its own, which the_order_goes_past_no_end starts"]
fn one_set_of_switches() {
    if std::env::var_os("LARP_ORDER_RUN").is_none() {
        return;
    }
    guard::begin();
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        eprintln!("it ended while {}", guard::running());
        before(p);
    }));
    crate::bodies::stand_for_test(Vec::new());
    // (The programs once for all the sets and runs of this build.)
    crate::pipeline::use_pipeline_cache(std::env::current_exe().expect("this program").with_extension("programs"));
    let host = crate::host::host().expect("the software device (LARP_WARP=1)");
    let device = &host.device;
    guard::count_turns(device);
    let most: u32 = std::env::var("LARP_ORDER_ROWS").ok().and_then(|v| v.parse().ok()).unwrap_or(u32::MAX);
    let rays = crate::swrt::on();
    println!("our rays: {rays}, lit by the title: {}, its world probes: {}, the street: {}", crate::swrttitle::on(), crate::swrtworld::on(), crate::swrtstreet::on());
    if rays {
        let r = crate::swrt::tree::tests::room(7);
        let mut all = r.all;
        let head = crate::swrt::tree::header(r.root, r.world.len() as u32, r.instances as u32, EYE, 24.0);
        all[..head.len()].copy_from_slice(&head);
        crate::swrt::stand_for_test(&all);
    }
    let mut t = Titles::new(device);
    let sent = [t.args(128), t.args(1024), t.args(3000u32.div_ceil(32))];
    let mut state = Box::<crate::draw::State>::default();
    let mut bad = Vec::new();
    let mut frames = 0;
    for size in SIZES.into_iter().filter(|s| s.1 <= most) {
        for (quality, grid) in [GRIDS[1], GRIDS[0], GRIDS[2]].into_iter().enumerate() {
            t.scene(size, grid, if quality == 0 { 3 } else { 5 });
            // (A new picture's first frame has nothing to put back.)
            let mut shaded = false;
            // (Ours lit by our own hand first, then by the title's.)
            let lights = [crate::lighting::Light::Normal].into_iter().chain(crate::lighting::Light::ALL).skip(usize::from(frames != 0));
            for light in lights {
                let _light = crate::lighting::hold_to(light);
                // (The first frames of all without the title's program, which is ready some time after our rays are, as in play.)
                let first = frames == 0;
                // (None in the middle: what was shaded goes back all the same.)
                let bodies = [crate::bodies::MOST, 1, 0, crate::bodies::MOST].into_iter().cycle();
                for bodies in bodies.take(if first { ALONE } else { 4 }) {
                    frames += 1;
                    // (Every other frame counts nothing for the log, as nearly all do in play.)
                    crate::swrttitle::COUNTED.set(Some(frames % 2 == 1));
                    let [back, now] = frame(&t, &mut state, &sent, bodies);
                    assert_eq!(back, shaded, "the light goes back before the next resolve, where there was a shade in it");
                    shaded = now;
                    for f in crate::rootbounds::faults(None) {
                        bad.push(format!("{}x{}, tiles of {} by {}, {light:?}: {} / {}: {}", size.0, size.1, grid.0, grid.1, f.program, f.buffer, f.why));
                    }
                }
                if first && rays {
                    title::stand_in(device, pass(device).expect("the pass"));
                }
            }
        }
    }
    for (program, n) in crate::rootbounds::checks() {
        println!("LOOKED {program} {n}");
    }
    // (All that there are: in this process alone, where no other test makes any of its own.)
    if std::env::var_os("LARP_ORDER_ALL").is_some() {
        compile_all();
        for p in crate::rootbounds::all() {
            println!("THERE IS {}", p.whole_name());
        }
    }
    let shaded = SHADED.with_borrow(Clone::clone);
    println!("frames shaded by how many bodies: {shaded:?}");
    if body_shade_wanted(RESOLVE) {
        assert!([1, crate::bodies::MOST].iter().all(|n| shaded.get(n).is_some_and(|k| *k > 0)) && shaded.get(&0) == Some(&0), "{shaded:?}");
    }
    bad.sort();
    bad.dedup();
    assert!(bad.is_empty(), "{} places:\n{}", bad.len(), bad.join("\n"));
}

/// The switches the light can have, each set in a process of its own: they are read once a run.
const SETS: [(&str, &[(&str, &str)]); 9] = [
    ("as it ships", &[]),
    ("vehicles and people by formula", &[("LARP_BODY_SHADE", "2")]),
    ("what 1.0.17 has, on", &[
        ("LARP_SWRT_STREET_DRIVE", "1"), ("LARP_SWRT_SEEN_AGAIN", "1"), ("LARP_REFLECTIONS_PROBES", "1"), ("LARP_SWRT_WORLD_HOLD", "1"), ("LARP_SMOKE_ROOMS", "1"), ("LARP_PROBE_STREET_LIGHT", "1"), ("LARP_PROBE_CAR_SHADE", "1"), ("LARP_PROBE_HISTORY_FILL", "1"), ("LARP_LIGHT_STORE", "1"),
        ("LARP_LIGHT_EXITS", "1"), ("LARP_SIMPLE_COLOUR", "1"), ("LARP_SIMPLE_FORGET", "1"), ("LARP_SIMPLE_GLARE", "1"), ("LARP_SIMPLE_MEND", "1"), ("LARP_SIMPLE_ROOM", "1"), ("LARP_SIMPLE_SIGNS", "1"), ("LARP_SIMPLE_STEADY", "1"),
        ("LARP_PROBE_LAMP_PICTURES", "1"), ("LARP_LAMP_REST", "1"), ("LARP_SWRT_FIGURE", "places"), ("LARP_SIMPLE_SOLID", "street"), ("LARP_PROBE_SKYWARD", "1"), ("LARP_PROBE_PIXEL_NEAREST", "1"),
    ]),
    ("all of them off", &[
        ("LARP_SWRT_STREET", "0"), ("LARP_SWRT_DAYLIGHT", "0"), ("LARP_SWRT_INSIDE", "0"), ("LARP_SWRT_RAY_WEIGHT", "0"), ("LARP_SWRT_CLOTH_BACK", "0"), ("LARP_SWRT_BOUNCE", "0"), ("LARP_PROBE_HISTORY_FILL", "0"), ("LARP_PROBE_CAR_SHADE", "0"),
        ("LARP_LIGHT_STORE", "0"), ("LARP_LIGHT_EXITS", "0"), ("LARP_SIMPLE_MEND", "0"), ("LARP_SIMPLE_STEADY", "0"), ("LARP_SWRT_FIGURE", "own"), ("LARP_PROBE_WORLD_CACHE", "0"), ("LARP_PROBE_KEPT_LIGHT", "0"),
    ]),
    ("without our rays", &[("LARP_LIGHT_RAYS", "0")]),
    ("our rays without the title, with the logs", &[
        ("LARP_LIGHT_RAYS", "0"), ("LARP_SWRT", "1"), ("LARP_SWRT_VIEW", "1"), ("LARP_SWRT_SKY", "1"), ("LARP_PROBE_TERMS_LOG", "1"), ("LARP_PROBE_WORLD_CACHE_LOG", "1"), ("LARP_PROBE_OPENING_LOG", "1"), ("LARP_SIMPLE_STEADY_LOG", "1"), ("LARP_LIGHT_STORE", "0"), ("LARP_SWRT_CATCH", HERE), ("LARP_SWRT_CATCH_FRAMES", "1"),
    ]),
    ("the title's light without the street", &[("LARP_SWRT_STREET", "0"), ("LARP_SWRT_SEEN_AGAIN", "1")]),
    ("the street without the places in the air and the rays' weight", &[("LARP_SWRT_FIGURE", "own"), ("LARP_SWRT_RAY_WEIGHT", "0"), ("LARP_PROBE_KEPT_NIGHT", "0")]),
    ("our rays without the title, with the street, the places and the lamps' pictures", &[
        ("LARP_LIGHT_RAYS", "0"), ("LARP_SWRT", "1"), ("LARP_SWRT_STREET", "1"), ("LARP_SWRT_FIGURE", "places"), ("LARP_PROBE_LAMP_PICTURES", "1"), ("LARP_SWRT_VIEW", HERE), ("LARP_SWRT_CATCH", HERE),
        ("LARP_SWRT_CATCH_FRAMES", "1"),
    ]),
];
/// Stands for a folder of the set's own, for what a switch writes.
const HERE: &str = "<here>";

/// Runs [`one_set_of_switches`] with each of [`SETS`] up to so many rows, side by side: what each looked at.
fn order(rows: u32, card: bool) -> (std::collections::BTreeMap<String, u64>, std::collections::BTreeSet<String>) {
    let own = std::env::current_exe().expect("this program");
    let mut started = Vec::new();
    for (name, set) in SETS {
        let mut run = std::process::Command::new(&own);
        run.args(["screenprobes::rootrun::one_set_of_switches", "--exact", "--ignored", "--nocapture", "--test-threads=1"]);
        if !card {
            run.env("LARP_WARP", "1");
        }
        run.envs([("LARP_ORDER_RUN", "1"), ("LARP_RAY_QUERIES", "0"), ("LARP_SWRT_MB", "48")]).env("LARP_ORDER_ROWS", rows.to_string());
        if !set.iter().any(|s| s.0 == "LARP_LIGHT_RAYS") {
            run.env("LARP_SWRT", "1");
        }
        let here = own.with_extension("programs").join(name);
        std::fs::create_dir_all(&here).expect("a folder");
        for (switch, value) in set {
            if *value == HERE { run.env(switch, &here) } else { run.env(switch, value) };
        }
        if name == SETS[0].0 {
            run.env("LARP_ORDER_ALL", "1");
        }
        let run = std::thread::spawn(move || run.output().expect("it runs"));
        // (On the card one at a time, and none after a lost one: its marks would be of the wrong set.)
        if card {
            let out = run.join().expect("it ends");
            let well = out.status.success();
            println!("{name}: {}", out.status);
            started.push((name, std::thread::spawn(move || out)));
            if !well {
                break;
            }
        } else {
            started.push((name, run));
        }
    }
    let mut looked = std::collections::BTreeMap::<String, u64>::new();
    let mut there = std::collections::BTreeSet::new();
    let mut bad = Vec::new();
    for (name, run) in started {
        let out = run.join().expect("it ends");
        let said = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
        if !out.status.success() {
            let lines: Vec<&str> = said.lines().filter(|l| !l.starts_with("LOOKED")).collect();
            bad.push(format!("{name}: {}\n{}", out.status, lines[lines.len().saturating_sub(60)..].join("\n")));
        }
        // (Where the simple light's programs are not made the trace runs for it, and nothing of its own would have been looked at.)
        let ran: Vec<&str> = said.lines().filter_map(|l| l.strip_prefix("LOOKED ")).filter_map(|l| l.rsplit_once(' ')).filter(|l| l.1 != "0").map(|l| l.0).collect();
        println!("{name}: {} programs: {}", ran.len(), ran.join(" "));
        for own in ["simple_probes", "kept_find", "kept_means", "kept_groups", "kept_air"] {
            if out.status.success() && !ran.contains(&own) {
                bad.push(format!("{name}: {own} of the simple light did not run"));
            }
        }
        for l in said.lines().filter_map(|l| l.strip_prefix("LOOKED ")) {
            if let Some((program, n)) = l.rsplit_once(' ') {
                *looked.entry(program.into()).or_default() += n.parse::<u64>().unwrap_or(0);
            }
        }
        there.extend(said.lines().filter_map(|l| l.strip_prefix("THERE IS ")).map(str::to_owned));
    }
    assert!(bad.is_empty(), "{}", bad.join("\n\n"));
    (looked, there)
}
/// Every program there is ran in the order, or is named in [`ELSEWHERE`]; and none is named there that did, or that is no more.
fn all_ran((looked, there): &(std::collections::BTreeMap<String, u64>, std::collections::BTreeSet<String>)) {
    println!("{} programs of {}: {looked:?}", looked.len(), there.len());
    let named: Vec<&str> = ELSEWHERE.iter().flat_map(|e| e.0.split_whitespace()).collect();
    // (A kind for the software device's waves is looked at under its own's name.)
    let mut wrong: Vec<String> = there.iter().filter(|p| !p.ends_with("_small") && !looked.contains_key(*p) && !named.contains(&p.as_str())).map(|p| format!("{p} did not run")).collect();
    wrong.extend(named.iter().filter(|n| looked.contains_key(**n)).map(|n| format!("{n} is named in ELSEWHERE and ran")));
    wrong.extend(named.iter().filter(|n| !there.contains(**n)).map(|n| format!("{n} is named in ELSEWHERE and there is none")));
    assert!(there.len() > 100 && wrong.is_empty(), "of {} programs:\n{}", there.len(), wrong.join("\n"));
}
/// The programs that the order does not bring, and what looks at them.
const ELSEWHERE: &[(&str, &str)] = &[
    ("lamp_pictures picture_means world_mirror", "the tests of `lamppics`, `means` and `mirror`: their pictures are the title's, all of its heap"),
    ("mirror_room/ask mirror_room/fill mirror_room/number mirror_room/pick mirror_room/settle mirror_room/turned mirror_room/vote", "the tests of `mirrorroom`: they stand in the title's own tables of a mirror"),
    ("score/copy score/grid score/texel", "no test but those started by hand; off for players: a comparison in the log (`LARP_LIGHT_SCORE`)"),
    ("light_around/main", "the tests of `crate::ambient`, all of its texts; on for players on every card without ray queries"),
    ("every_args every_walk every_take every_keep", "`rays::tests::every_probe_has_the_light_of_its_own_rays`, at every number of rays; off for players (`LARP_SWRT_EVERY`)"),
    ("swrt_rays none", "the tests' own: rays asked for, and what stands for the title's program"),
];

/// Our light's and rays' passes in their real order, over buffers with nothing behind them: no program says it goes, or does go, past
/// what is bound for it. At 720 rows; [`the_order_at_every_size`] is the same for all.
#[test]
fn the_order_goes_past_no_end() {
    if !rays_built() {
        eprintln!("built without a dxc; skipped");
        return;
    }
    let _one = crate::softdevice::one();
    all_ran(&order(720, false));
}
#[test]
#[ignore = "some minutes of the processor: cargo test --release -p larp-gpu --lib -- --ignored the_order_at_every_size"]
fn the_order_at_every_size() {
    all_ran(&order(2160, false));
}
/// The same on the card, one set after another: what is said is held against what is bound for the programs the card itself runs. What is
/// behind the buffers there is the driver's to say, so nothing that goes past an end is sure to be met; a lost card names what ran.
#[test]
#[ignore = "on the card alone, which it can lose: --ignored --nocapture the_order_on_the_card"]
fn the_order_on_the_card() {
    all_ran(&order(2160, true));
}

/// The shaders' own words for how long our sky buffer is hold with how long it is made.
#[test]
fn the_shaders_know_where_our_sky_ends() {
    assert!(include_str!("../screenprobes_lamps.hlsli").contains(&format!("static const uint SKY_END = {SKY_BYTES};")), "{SKY_BYTES} bytes");
}

/// A device on the fast card that no other shares ([`worldcache::tests::Card::fast`]).
pub(crate) fn a_device_of_its_own() -> ID3D12Device {
    worldcache::tests::Card::fast()
}
