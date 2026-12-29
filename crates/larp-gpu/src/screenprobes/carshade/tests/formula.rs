//! The shade by formula (`screenprobes/bodyshade.rs`) in the street of these tests, against the same truth.

use super::*;
use crate::bodies::Body;
use crate::screenprobes::bodyshade::{Camera as Given, Made, Shaded, kept_bytes, put_back, shade, standing, tell, words};

/// The pass over the picture's light.
pub(super) struct Over(Made, std::cell::RefCell<(Vec<Body>, u32, Vec<ID3D12Resource>)>);

/// The car of [`street`], as the title's list would have it.
fn bodies(scene: &[Solid]) -> Vec<Body> {
    scene
        .iter()
        .find(|s| s.3)
        .map(|Solid(lo, hi, ..)| Body {
            person: false,
            in_room: false,
            at: [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, 0.1],
            ahead: [0.0, 1.0, 0.0],
            right: [1.0, 0.0, 0.0],
            up: [0.0, 0.0, 1.0],
            half: [2.25, 0.9],
            height: 1.4,
        })
        .into_iter()
        .collect()
}
fn grey(w: u32) -> f32 {
    (w >> 9 & 511) as f32 * 2f32.powi((w >> 27) as i32 - 24)
}

/// The pass over `light` on the card: what it makes of it, what is put back, and how long the two took (the mean of `times`).
fn passed(card: &Card, made: &Made, seen: &Seen, bodies: &[Body], light: &[u32], times: u32) -> (Vec<u32>, Vec<u32>, [f64; 2]) {
    let (w, h) = (wide(), high());
    let bytes: Vec<u8> = light.iter().flat_map(|w| w.to_le_bytes()).collect();
    let light = card.texture(w, h, DXGI_FORMAT_R32_UINT, 4, &bytes, true);
    let depth: Vec<u8> = seen.at.iter().flat_map(|s| if s.0 > 0.0 { 1.0 - NEAR / s.0 } else { 0.0f32 }.to_le_bytes()).collect();
    let depth = card.texture(w, h, DXGI_FORMAT_R32_FLOAT, 4, &depth, false);
    let camera = Given { terms: [NEAR, 0.0], size: [w as f32, h as f32], rows: seen.camera.rows };
    let given = card.input(&words(&camera, seen.camera.eye, bodies));
    // (What was in the buffer before must not matter.)
    let kept = card.buffer(&vec![0xa5; kept_bytes(w, h) as usize]);
    let copy = |t: &ID3D12Resource| {
        let row = (w * 4).next_multiple_of(256);
        let to = card.made(D3D12_HEAP_TYPE_DEFAULT, u64::from(row * h), false, D3D12_RESOURCE_STATE_COPY_DEST);
        // SAFETY: an open list; live resources of the sizes named, let go after the run.
        unsafe {
            card.list.ResourceBarrier(&[crate::host::transition(t, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            let src = D3D12_TEXTURE_COPY_LOCATION { pResource: std::mem::transmute_copy(t), Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 } };
            let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT { Offset: 0, Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R32_UINT, Width: w, Height: h, Depth: 1, RowPitch: row } };
            let dst = D3D12_TEXTURE_COPY_LOCATION { pResource: std::mem::transmute_copy(&to), Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint } };
            card.list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
            card.list.ResourceBarrier(&[
                crate::host::transition(t, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS),
                crate::host::transition(&to, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON),
            ]);
        }
        (to, row)
    };
    let clocks = [Clock::new(card), Clock::new(card)];
    let s = Shaded { light: &light, depth: (&depth, DXGI_FORMAT_R32_FLOAT), stencil: None, kept: &kept, given: unsafe { given.GetGPUVirtualAddress() }, bodies: bodies.len() as u32, size: (w, h) };
    let step = |k: usize| {
        clocks[k].tick(&card.list, 0);
        for _ in 0..times {
            // SAFETY: an open list; the textures as the passes ask for them, live until the run is over; a table of its own for each.
            unsafe {
                if k == 0 {
                    shade(&card.list, &card.device, &card.pass, made, card.pass.table(&card.device), &s);
                } else {
                    put_back(&card.list, &card.device, &card.pass, made, card.pass.table(&card.device), &light, &kept, (w, h));
                }
            }
            card.uav_barrier();
        }
        clocks[k].tick(&card.list, 1);
    };
    step(0);
    let shaded = copy(&light);
    step(1);
    let back = copy(&light);
    card.run();
    let took = [0, 1].map(|k: usize| clocks[k].ms(card) / f64::from(times));
    let [shaded, back] = [shaded, back].map(|(b, row)| {
        let got = card.read(&b, 0, u64::from(row * h));
        got.chunks_exact(row as usize).flat_map(|r| r[..w as usize * 4].chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap()))).collect::<Vec<_>>()
    });
    (shaded, back, took)
}

impl Over {
    /// The grid told of the car and of where it was, with the trace's views bound.
    pub(super) fn tell(&self, card: &Card, scene: &[Solid], eye: V3) {
        let now = bodies(scene);
        let mut told = self.1.borrow_mut();
        let turn = told.1 ^ 1;
        let give = |b: &[Body]| (card.input(&standing(eye, turn, b)), b.len() as u32);
        let (stand, stood) = (give(&now), give(&told.0));
        // SAFETY: an open list with our root signature and the trace's views bound; the buffers live until the card's next run is over.
        unsafe { tell(&card.list, &self.0, (stand.0.GetGPUVirtualAddress(), stand.1), (stood.0.GetGPUVirtualAddress(), stood.1), || card.uav_barrier()) };
        *told = (now, turn, vec![stand.0, stood.0]);
    }
    pub(super) fn shown(&self, card: &Card, scene: &[Solid], seen: &Seen, light: &[f32]) -> Vec<f32> {
        let light: Vec<u32> = light.iter().map(|l| e5(*l)).collect();
        passed(card, &self.0, seen, &bodies(scene), &light, 1).0.into_iter().map(grey).collect()
    }
}

/// A model of the title's own contact shade: two slices of the depth about a pixel, two steps to a side within half a metre, nothing for what lies
/// more than 15% of the depth before it.
pub(super) fn contact(seen: &Seen, x: u32, y: u32) -> f32 {
    let at = |x: i32, y: i32| {
        let s = &seen.at[(y.clamp(0, high() as i32 - 1) as u32 * wide() + x.clamp(0, wide() as i32 - 1) as u32) as usize];
        (s.0, along(seen.camera.eye, seen.camera.ray(x as f32, y as f32), s.0))
    };
    let (z, p) = at(x as i32, y as i32);
    let n = seen.at[(y * wide() + x) as usize].1;
    let pixels = (0.5 / z / 0.7 * 0.5 * wide() as f32).min(100.0);
    let turn = (x as f32 * 0.754_877_7 + y as f32 * 0.569_840_3).fract() * std::f32::consts::FRAC_PI_2;
    let mut sum = 0.0;
    for k in 0..4 {
        let (s, c) = (turn + k as f32 * std::f32::consts::FRAC_PI_2).sin_cos();
        let mut high = 0.0f32;
        for step in [0.35, 0.9] {
            let (zq, q) = at((x as f32 + c * pixels * step) as i32, (y as f32 + s * pixels * step) as i32);
            let v = along(q, p, -1.0);
            if zq > 0.0 && dot(v, v) > 1e-6 {
                high = high.max(dot(unit(v), n) * (1.0 - 6.67 * (zq - z).abs() / z).max(0.0));
            }
        }
        sum += 1.0 - high * high;
    }
    sum / 4.0
}

fn formula(way: Way, sunny: bool) -> Bench {
    let mut b = Bench::with(way, false, sunny, &["BODY_PASS"]);
    b.over = Some(Over(Made::new(&b.card.device, &b.card.pass).expect("the pass's programs"), Default::default()));
    b
}

const DRIVES: [(&str, f32, bool, u8); 5] = [("standing", 0.0, false, 15), ("standing, from its side", 0.0, true, 15), ("driven", 0.47, false, 6), ("driven, few frames held", 0.47, false, 2), ("driving past", 0.35, true, 6)];

#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored formula"]
fn a_car_shades_the_road_by_formula_with_both_lights() {
    let _size = sized([1280, 720, 32, 4]);
    for way in [Way::Trace, Way::Simple] {
        let (mut new, mut old) = (formula(way, false), Bench::new(way, false, false));
        let mut sums = [0.0; 2];
        for (what, speed, past, beside) in DRIVES {
            let (a, b) = (drive(&mut new, speed, past, beside), drive(&mut old, speed, past, beside));
            table(&format!("{way:?}, {what}"), &a, &b);
            sums = [sums[0] + error(&a), sums[1] + error(&b)];
            assert!(a.len() >= 5);
            assert!(error(&a) < error(&b), "{way:?}, {what}: no better than without");
        }
        println!("{way:?}: {:.3} and {:.3}", sums[0] / 5.0, sums[1] / 5.0);
        assert!(sums[0] < 0.4 * sums[1]);
    }
}

/// With the title's contact shade in the light too.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored formula"]
fn beside_the_titles_contact_shade_it_is_nearer_the_truth_all_the_same() {
    let _size = sized([1280, 720, 32, 4]);
    for way in [Way::Trace, Way::Simple] {
        let (mut new, mut old) = (formula(way, false), Bench::new(way, false, false));
        (new.contact, old.contact) = (true, true);
        let mut sums = [0.0; 2];
        for (what, speed, past, beside) in [DRIVES[0], DRIVES[1], DRIVES[2]] {
            let (a, b) = (drive(&mut new, speed, past, beside), drive(&mut old, speed, past, beside));
            table(&format!("{way:?} with the contact shade, {what}"), &a, &b);
            sums = [sums[0] + error(&a), sums[1] + error(&b)];
        }
        println!("{way:?} with the contact shade: {:.3} and {:.3}", sums[0] / 3.0, sums[1] / 3.0);
        assert!(sums[0] < 0.8 * sums[1]);
    }
}

/// A car that comes to a stop and drives off again: the shade about it goes on as it was, with no step at either.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored formula"]
fn a_car_that_stops_and_drives_off_keeps_its_shade() {
    let _size = sized([1280, 720, 32, 4]);
    // (A frame's way in metres: at speed, braking, standing, off again.)
    let way: Vec<f32> = [vec![0.47; 22], vec![0.36, 0.24, 0.12, 0.05], vec![0.0; 24], vec![0.05, 0.12, 0.24, 0.36], vec![0.47; 10]].concat();
    for light in [Way::Trace, Way::Simple] {
        let mut b = formula(light, false);
        b.beside = 6;
        let mut runs: [Vec<Vec<f32>>; 2] = Default::default();
        for (car, run) in [true, false].into_iter().zip(&mut runs) {
            b.afresh();
            let mut y = 0.0;
            for by in &way {
                y += by;
                b.go(&street(car.then_some([0.0, y])), Camera::new([0.0, y - 9.0, 3.6], 90.0, 12.0));
                run.push(ROUND.iter().map(|(_, at)| b.at(at[0], y + at[1]).unwrap_or(f32::NAN)).collect());
            }
        }
        for (k, (name, _)) in ROUND.iter().enumerate() {
            // The light with the car to that without, once the street is known.
            let share: Vec<f32> = (16..way.len()).map(|i| runs[0][i][k] / runs[1][i][k]).filter(|v| v.is_finite()).collect();
            let (least, most) = share.iter().fold((9.0f32, 0.0f32), |a, v| (a.0.min(*v), a.1.max(*v)));
            let step = share.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
            println!("{light:?}, {name}: {least:.3} to {most:.3} over the stop, largest step {step:.3}");
            assert!(share.len() > 30 && step < 0.05 && most - least < 0.1, "{light:?}, {name}");
        }
    }
}

/// The pass takes light from what is near a body only, the more the nearer; what it took is put back to the bit; and its shade is the same from
/// wherever one looks.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored formula"]
fn its_shade_is_put_back_whole_and_stays_as_the_camera_moves() {
    let _size = sized([1280, 720, 32, 4]);
    let card = Card::new();
    let made = Made::new(&card.device, &card.pass).expect("the pass's programs");
    let scene = street(Some([0.0, 0.0]));
    let light: Vec<u32> = (0..wide() * high()).map(|i| e5(1.0) ^ (i % 7) << 9).collect();
    let places = [[0.0, -2.1], [1.1, -1.0], [1.4, 0.5], [0.0, -2.75], [2.4, 0.0], [0.0, -3.25]];
    let mut seen_at: Vec<Vec<f32>> = vec![Vec::new(); places.len()];
    for i in 0..12 {
        let turn = -0.5 + 0.09 * i as f32;
        let eye = [7.0 * turn.sin() + 2.0, -7.0 * turn.cos(), 1.6 + 0.25 * i as f32];
        let seen = look(&scene, Camera::new(eye, 90.0 + 57.3 * turn + 14.0, 14.0 + 2.0 * i as f32));
        let (shaded, back, _) = passed(&card, &made, &seen, &bodies(&scene), &light, 1);
        assert!(back == light, "not all is put back");
        for (k, (s, l)) in shaded.iter().zip(&light).enumerate() {
            let (z, _, which) = seen.at[k];
            let p = along(eye, seen.camera.ray((k as u32 % wide()) as f32, (k as u32 / wide()) as f32), z);
            let away = ((p[0].abs() - 0.9).max(0.0).powi(2) + (p[1].abs() - 2.25).max(0.0).powi(2)).sqrt();
            assert!(grey(*s) <= grey(*l) * 1.004, "no light is added");
            assert!((z > 0.0 && away < 3.55) || s == l, "{away} m from it");
            // The car's own sides over the sill keep theirs (the narrow roof's glass lies in the box's).
            assert!(z <= 0.0 || !scene[which].3 || p[2] < 0.45 || p[2] > 0.9 || s == l, "a part of the car, {:?}", p);
        }
        for (g, at) in seen_at.iter_mut().zip(places) {
            let (px, py, z) = seen.camera.pixel([at[0], at[1], 0.1]);
            if z > 0.2 && px >= 0.0 && py >= 0.0 && px < wide() as f32 && py < high() as f32 {
                let k = (py as u32 * wide() + px as u32) as usize;
                if (seen.at[k].0 - z).abs() < 0.02 * z {
                    g.push(grey(shaded[k]) / grey(light[k]));
                }
            }
        }
    }
    let real = |x, y| truth(&scene, x, y) / truth(&street(None), x, y);
    for (g, at) in seen_at.iter().zip(places) {
        let (least, most) = g.iter().fold((9.0f32, 0.0f32), |a, v| (a.0.min(*v), a.1.max(*v)));
        println!("{at:?}: {} looks, {least:.3} to {most:.3}, truth {:.3}", g.len(), real(at[0], at[1]));
        assert!(g.len() >= 3 && most - least < 0.05);
    }
}

/// The time of telling a grid of cells never seen where the bodies stand, the mean of `times`.
fn told(card: &Card, made: &Made, bodies: &[Body], times: u32) -> f64 {
    let mut grid = vec![0u32; OCC_BYTES / 4];
    grid[OCC_BYTES / 4 - 4..].copy_from_slice(&[-32i32 as u32, -32i32 as u32, -32i32 as u32, 1]);
    let grid = card.buffer(&bytes32(&grid));
    let given = card.input(&standing([0.0, 0.0, 1.5], 0, bodies));
    let mut camera = [0u32; 24];
    (camera[2], camera[17], camera[18]) = (NEAR.to_bits(), (wide() as f32).to_bits(), (high() as f32).to_bits());
    for (i, v) in Camera::new([0.0; 3], 90.0, 12.0).rows.iter().flatten().enumerate() {
        camera[4 + i] = v.to_bits();
    }
    let camera = card.input(&bytes32(&camera));
    let (cpu, table) = card.pass.table(&card.device);
    let raw = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Buffer: D3D12_BUFFER_UAV { FirstElement: 0, NumElements: (OCC_BYTES / 4) as u32, StructureByteStride: 0, CounterOffsetInBytes: 0, Flags: D3D12_BUFFER_UAV_FLAG_RAW } },
    };
    let clock = Clock::new(card);
    // SAFETY: an open list; live buffers; a table of ours.
    unsafe {
        card.device.CreateUnorderedAccessView(&grid, None::<&ID3D12Resource>, Some(&raw), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + (8 * card.pass.step) as usize });
        bind(&card.list, &card.pass, table, &[(P_CAMERA, camera.GetGPUVirtualAddress())]);
        clock.tick(&card.list, 0);
        for _ in 0..times {
            let all = (given.GetGPUVirtualAddress(), bodies.len() as u32);
            tell(&card.list, made, all, all, || card.uav_barrier());
        }
        clock.tick(&card.list, 1);
    }
    card.run();
    let cells = card.read(&grid, 0, OCC_BYTES as u64 - 16).chunks_exact(4).filter(|c| c[0] == 3).count();
    assert!(cells > 30 * bodies.iter().filter(|b| !b.person && b.at[1] < 12.0).count(), "{cells} cells told");
    clock.ms(card) / f64::from(times)
}

#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored formula"]
fn the_shades_time() {
    for size in [[1280, 720, 32, 4], [1920, 1072, 32, 4]] {
        let _size = sized(size);
        let card = Card::new();
        let made = Made::new(&card.device, &card.pass).expect("the pass's programs");
        let scene = street(Some([0.0, 0.0]));
        let seen = look(&scene, Camera::new([0.0, -7.0, 2.6], 90.0, 12.0));
        let light = vec![e5(1.0); (wide() * high()) as usize];
        let one = bodies(&scene);
        let row: Vec<Body> = (0..32).map(|i| Body { at: [if i % 2 == 0 { -4.0 } else { 4.0 }, -4.0 + 3.0 * (i / 2) as f32, 0.1], person: i % 4 == 3, ..one[0] }).collect();
        for (what, b) in [("the player's car", &one[..]), ("32 of them", &row[..])] {
            let least = (0..6).map(|_| passed(&card, &made, &seen, b, &light, 40).2).fold([f64::MAX; 2], |a, t| [a[0].min(t[0]), a[1].min(t[1])]);
            println!("{size:?}, {what}: the shade {:.4} ms, put back {:.4} ms, the grid told {:.4} ms", least[0], least[1], (0..6).map(|_| told(&card, &made, b, 40)).fold(f64::MAX, f64::min));
        }
    }
}

/// The title's two lights in the layouts its barriers have them in, frame by frame: a resolve reads one (put back just before) and writes the
/// other, the pass shades that one, and the picture reads it. The debug layer has nothing to say, each resolve reads its history as it was
/// before the shade, and each picture reads the shade. On the software device a wrong layout is made at the end, which the layer must name.
/// In a process of its own, so that the layer is on before anything else: `LARP_D3D12_DEBUG=1`, by its whole name, alone.
#[test]
#[ignore = "sets the debug layer for the process: LARP_D3D12_DEBUG=1, by its whole name, alone; the card or LARP_BENCH_WARP=1"]
fn the_lights_layouts_are_turned_and_back_as_the_debug_layer_wants() {
    use crate::barriers::LAYOUT_UNORDERED_ACCESS as WRITTEN;
    use crate::screenprobes::bodyshade::turned;
    // What the title's own barriers leave a light in for its readers (`crate::barriers`, its generic read).
    const READ: u32 = 1;
    assert!(std::env::var_os("LARP_D3D12_DEBUG").is_some(), "LARP_D3D12_DEBUG=1 is not set");
    crate::softdevice::layer();
    let _size = sized([1280, 720, 32, 4]);
    let card = Card::debugged();
    let made = Made::new(&card.device, &card.pass).expect("the pass's programs");
    const MODEL: &str = "
        cbuffer C : register(b0) { uint width; uint height; uint first; }
        RWByteAddressBuffer seen : register(u0); // reach: 8
        RWTexture2D<uint> now : register(u1);
        Texture2D<uint> was : register(t0);
        uint plain(uint2 p) { return 0x80402010u + ((p.x * 7 + p.y) & 63); }
        [numthreads(8, 8, 1)] void resolve(uint3 id : SV_DispatchThreadID) {
            if (id.x >= width || id.y >= height) return;
            uint l = plain(id.xy);
            if (first == 0) { l = was[id.xy]; if (l != plain(id.xy)) seen.InterlockedAdd(0, 1); }
            now[id.xy] = l;
        }
        [numthreads(8, 8, 1)] void lit(uint3 id : SV_DispatchThreadID) {
            if (id.x < width && id.y < height && was[id.xy] != plain(id.xy)) seen.InterlockedAdd(4, 1);
        }";
    let (resolve, lit) = (card.pso(MODEL, s!("resolve")), card.pso(MODEL, s!("lit")));
    let (w, h) = (wide(), high());
    let device: ID3D12Device10 = card.device.cast().expect("enhanced barriers");
    let lights: [ID3D12Resource; 2] = std::array::from_fn(|_| {
        let desc = D3D12_RESOURCE_DESC1 {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(w),
            Height: h,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R32_TYPELESS,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: a plain creation; the out pointer is ours.
        unsafe { device.CreateCommittedResource3(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_BARRIER_LAYOUT(WRITTEN as i32), None, None::<&ID3D12ProtectedResourceSession>, None, &mut made) }.expect("a light");
        made.expect("a light")
    });
    let scene = street(Some([0.0, 0.0]));
    let view = look(&scene, Camera::new([0.0, -7.0, 2.6], 90.0, 12.0));
    let depth: Vec<u8> = view.at.iter().flat_map(|s| if s.0 > 0.0 { 1.0 - NEAR / s.0 } else { 0.0f32 }.to_le_bytes()).collect();
    let depth = card.texture(w, h, DXGI_FORMAT_R32_FLOAT, 4, &depth, false);
    let given = card.input(&words(&Given { terms: [NEAR, 0.0], size: [w as f32, h as f32], rows: view.camera.rows }, view.camera.eye, &bodies(&scene)));
    let kept = card.buffer(&vec![0u8; kept_bytes(w, h) as usize]);
    let seen = card.buffer(&[0u8; 8]);
    card.run();
    // (What the bench's own making of things has said, printed: the frames are judged alone.)
    crate::softdevice::said(&card.device);
    let list7 = || card.list.cast::<ID3D12GraphicsCommandList7>().expect("enhanced barriers");
    // The title's own program over the lights: `reads` one, writes the other.
    let run = |pso: &ID3D12PipelineState, reads: Option<&ID3D12Resource>, writes: Option<&ID3D12Resource>, first: bool| {
        let (cpu, table) = card.pass.table(&card.device);
        let at = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + (k * card.pass.step) as usize };
        // SAFETY: an open list; live resources in the layouts the programs ask for.
        unsafe {
            if let Some(r) = reads {
                card.device.CreateShaderResourceView(r, Some(&srv(DXGI_FORMAT_R32_UINT, 0)), at(0));
            }
            if let Some(r) = writes {
                card.device.CreateUnorderedAccessView(r, None::<&ID3D12Resource>, Some(&uav(DXGI_FORMAT_R32_UINT)), at(3));
            }
            bind(&card.list, &card.pass, table, &[(P_WORDS, seen.GetGPUVirtualAddress())]);
            card.list.SetComputeRoot32BitConstants(P_CONSTANTS, 3, [w, h, u32::from(first)].as_ptr().cast(), 0);
            card.list.SetPipelineState(pso);
            card.list.Dispatch(w.div_ceil(8), h.div_ceil(8), 1);
        }
    };
    const FRAMES: usize = 5;
    for frame in 0..FRAMES {
        let (new, old) = (&lights[frame % 2], &lights[(frame + 1) % 2]);
        if frame > 0 {
            turned(&list7(), old, READ, WRITTEN);
            // SAFETY: an open list; the light just turned; a table of its own.
            unsafe { put_back(&card.list, &card.device, &card.pass, &made, card.pass.table(&card.device), old, &kept, (w, h)) };
            turned(&list7(), old, WRITTEN, READ);
        }
        if frame > 1 {
            turned(&list7(), new, READ, WRITTEN);
        }
        run(&resolve, (frame > 0).then_some(old), Some(new), frame == 0);
        barrier(&list7(), D3D12_BARRIER_SYNC_ALL_SHADING, D3D12_BARRIER_SYNC_COMPUTE_SHADING);
        // SAFETY: an open list; the light as the model's resolve left it.
        unsafe {
            let s = Shaded { light: new, depth: (&depth, DXGI_FORMAT_R32_FLOAT), stencil: None, kept: &kept, given: given.GetGPUVirtualAddress(), bodies: 1, size: (w, h) };
            shade(&card.list, &card.device, &card.pass, &made, card.pass.table(&card.device), &s);
        }
        barrier(&list7(), D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_BARRIER_SYNC_ALL_SHADING);
        // (The picture is lit in a list of its own.)
        card.run();
        turned(&list7(), new, WRITTEN, READ);
        run(&lit, Some(new), None, false);
        card.run();
    }
    let counts: Vec<u32> = card.read(&seen, 0, 8).chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
    println!("{} of history read otherwise than before the shade, {} shaded a frame", counts[0], counts[1] / FRAMES as u32);
    assert_eq!(counts[0], 0);
    assert!(counts[1] > 1000 * FRAMES as u32 && counts[1] % FRAMES as u32 == 0);
    assert_eq!(crate::softdevice::said(&card.device), [""; 0]);
    if std::env::var("LARP_BENCH_WARP").is_ok_and(|v| v == "1") {
        turned(&list7(), &lights[0], WRITTEN, READ);
        card.run();
        assert!(!crate::softdevice::said(&card.device).is_empty(), "a wrong layout goes unseen");
    }
}

/// A closed garage: the car stands with its front a hand's width from the end wall.
fn garage(car: bool) -> Vec<Solid> {
    let mut s = vec![
        Solid([-300.0, -300.0, -1.0], [300.0, 300.0, 0.1], 0.2, false),
        Solid([-2.9, 2.35, 0.0], [2.9, 2.6, 2.9], 0.4, false),
        Solid([-2.9, -7.3, 0.0], [2.9, -7.0, 2.9], 0.4, false),
        Solid([-2.9, -7.3, 0.0], [-2.6, 2.6, 2.9], 0.4, false),
        Solid([2.6, -7.3, 0.0], [2.9, 2.6, 2.9], 0.4, false),
        Solid([-2.9, -7.3, 2.7], [2.9, 2.6, 2.9], 0.4, false),
    ];
    if car {
        s.extend(street(Some([0.0, 0.0])).into_iter().filter(|s| s.3));
    }
    s
}
fn in_the_garage(p: V3) -> bool {
    p[0].abs() < 2.65 && p[1] > -7.05 && p[1] < 2.4 && p[2] < 2.75
}
fn grid_of(b: &Bench) -> Vec<u32> {
    b.card.read(&b.occ, 0, OCC_BYTES as u64 - 16).chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect()
}

/// A car against the wall of a garage, the street behind that wall seen before and its outer side never: no light comes through the wall that
/// the car hides, while it stands there and once it has left, whether the title marks the garage as a room or not.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored formula"]
fn a_car_against_a_wall_opens_none() {
    let _size = sized([1280, 720, 32, 4]);
    let at = [[-1.2f32, 1.9f32], [-1.5, 1.2], [-1.2, 0.0], [-1.1, -1.8], [0.0, -2.6], [1.3, -2.8]];
    let mut bad = Vec::new();
    for light in [Way::Trace, Way::Simple] {
        for room in [false, true] {
            // With the shade and without: the light about the car while it stands, the grid with it out of sight and gone, the light as one looks again.
            let runs = [true, false].map(|over| {
                let mut b = if over { formula(light, false) } else { Bench::new(light, false, false) };
                b.rooms = room.then_some(in_the_garage as fn(V3) -> bool);
                for x in [-3.0, 0.0, 3.0] {
                    for (yaw, pitch) in [(50.0, -30.0), (90.0, -30.0), (130.0, -30.0), (55.0, 0.0), (90.0, 5.0), (125.0, 0.0)] {
                        for _ in 0..4 {
                            b.trace(&garage(false), &look(&garage(false), Camera::new([x, 3.6, 1.7], yaw, pitch)));
                        }
                    }
                }
                let ahead = Camera::new([-1.7, -5.5, 1.7], 72.0, 12.0);
                for _ in 0..24 {
                    b.go(&garage(true), ahead);
                }
                let stands = at.map(|p| b.at(p[0], p[1]).unwrap_or(f32::NAN));
                let with_it = grid_of(&b);
                for _ in 0..4 {
                    b.go(&garage(false), Camera::new([-1.7, -5.5, 1.7], 250.0, 12.0));
                }
                let gone = grid_of(&b);
                b.go(&garage(false), ahead);
                (stands, with_it, gone, at.map(|p| b.at(p[0], p[1]).unwrap_or(f32::NAN)))
            });
            let [with, without] = &runs;
            // The open road has some 3.1 of these.
            println!("{light:?}, room {room}: light with {:.3?}, without {:.3?}; as it left {:.3?}, {:.3?}", with.0, without.0, with.3, without.3);
            let opened = with.2.iter().zip(&without.2).filter(|(a, b)| **a != 0 && **b == 0).count();
            println!("    cells known with the car {}, and {opened} still as it has left", with.1.iter().zip(&without.1).filter(|(a, b)| **a != 0 && **b == 0).count());
            for (what, a, b) in [("stands", &with.0, &without.0), ("left", &with.3, &without.3)] {
                for (k, (a, b)) in a.iter().zip(b).enumerate() {
                    if a.is_finite() && *a > b * 1.02 + 0.01 {
                        bad.push(format!("{light:?}, room {room}, {what}, {:?}: {a:.3}, without the shade {b:.3}", at[k]));
                    }
                }
            }
            if opened > 0 {
                bad.push(format!("{light:?}, room {room}: {opened} cells stay known"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
