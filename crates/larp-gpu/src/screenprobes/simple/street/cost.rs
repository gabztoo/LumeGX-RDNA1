//! Where the trace's time goes: rooms with none, few and many openings, and the street, each with parts of the trace left
//! out. Prints, checks nothing.

use super::rooms::WINDOW;
use super::*;

/// The openings near a jail's room: its own window, a few doors about it, the rest in rooms farther off.
fn openings(count: usize) -> Vec<[V3; 4]> {
    let mut all = vec![WINDOW];
    for i in 1..count {
        let far = if i < 5 { 3.0 + i as f32 } else { 9.0 + (i - 5) as f32 * 1.3 };
        let turn = 2.4 * i as f32;
        let at = [3.5 + far * turn.cos(), 0.5 + far * turn.sin(), 0.2];
        let side = [-turn.sin(), turn.cos(), 0.0];
        let (a, b) = (along(at, side, -0.6), along(at, side, 0.6));
        all.push([a, b, [b[0], b[1], 2.3], [a[0], a[1], 2.3]]);
    }
    all.truncate(count);
    // (Past 64 they are looked at in turns: the near ones in the last.)
    if count > 64 {
        all.reverse();
    }
    all
}

/// The pass's text with one of its lines replaced.
fn with(text: &str, from: &str, to: &str) -> String {
    let text = text.replace("\r\n", "\n");
    assert_eq!(text.matches(from).count(), 1, "{from}");
    text.replace(from, to)
}

/// The pass of the mirror rays' exits, into the texels' buffer.
fn exits(card: &Card, text: &str) -> (ID3D12PipelineState, [u32; 3], bool) {
    (card.pso(text, s!("reflect_exits")), [W.div_ceil(16), H.div_ceil(16), 1], true)
}

/// The card a bench runs on.
fn card_name(card: &Card) -> String {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory4};
    // SAFETY: plain queries.
    unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory1().expect("a factory");
        let adapter: IDXGIAdapter1 = factory.EnumAdapterByLuid(card.device.GetAdapterLuid()).expect("the card's adapter");
        let name = adapter.GetDesc1().expect("its description").Description;
        String::from_utf16_lossy(&name).trim_end_matches('\0').to_string()
    }
}

/// The milliseconds a trace takes, by what it leaves out: the median of `goes`, each of many traces.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored --nocapture where_the_traces_time_goes"]
fn where_the_traces_time_goes() {
    let whole = source_with(true, false, &NOW);
    let no_air = |t: &str| with(t, "    [branch] if (wanted && reach < 14) {", "    [branch] if (false) {");
    let no_openings = |t: &str| with(t, "min(portal_count, 256u) : 0;", "0u : 0u;");
    let no_search = |t: &str| with(t, "sky_crossed = exit_frame == 0 || through(q.z, frame_depth(sky_at, hi, exit_deep != 0 ? 6 : 3, q.z, depth[sky_at] > 0));", "sky_crossed = false;");
    let texts = [("whole", whole.clone()), ("no air", no_air(&whole)), ("no openings' code", no_openings(&whole)), ("no frame search", no_search(&whole)), ("none of the three", no_search(&no_openings(&no_air(&whole))))];
    let scenes: [(&str, f32, fn() -> Scene, (V3, f32), &[usize]); 4] = [
        ("room by day, at the window", 1.0, house, ([4.0, -3.4, 1.6], 90.0), &[0, 5, 25]),
        ("room by day, away from it", 1.0, house, ([4.0, 4.6, 1.6], -90.0), &[0, 5, 25]),
        ("street by day", 1.0, scene, FACING, &[0]),
        ("street by night", 0.0005, scene, FACING, &[0]),
    ];
    println!("on {}", card_name(&Card::new()));
    use std::io::Write as _;
    for (what, day, scene, look, counts) in scenes {
        for &count in counts {
            let mut b = Bench::of(Way::Now, day, scene());
            b.openings = openings(count);
            let mut seen = b.look(look.0, look.1);
            for _ in 0..12 {
                b.go(&seen, false);
            }
            seen.records = seen.records.repeat(4);
            b.sets = 4;
            b.repeat = 40;
            let mut traces: Vec<_> = texts.iter().map(|(_, t)| Some(traced::Traced::new(&b.card.device, &b.card.pass.root, &b.card.pass.root_bytes, t).expect("the trace"))).collect();
            let runs: Vec<(String, usize, u32)> = texts.iter().enumerate().flat_map(|(i, (n, _))| [(n.to_string(), i, STEPS), (format!("{n}, no march"), i, 0)]).collect();
            b.passes = b.passes.iter().filter(|p| p.1 == TRACED).cloned().collect();
            let mut took = vec![Vec::new(); runs.len()];
            for round in 0..9 {
                for i in 0..runs.len() {
                    let i = if round % 2 == 0 { i } else { runs.len() - 1 - i };
                    b.traced = traces[runs[i].1].take();
                    b.steps = runs[i].2;
                    b.go(&seen, false);
                    traces[runs[i].1] = b.traced.take();
                    took[i].push(b.took);
                }
            }
            let row: Vec<String> = runs.iter().zip(&mut took).map(|(r, t)| (t.sort_by(f64::total_cmp), format!("{} {:.3}", r.0, t[4])).1).collect();
            println!("{what}, {count} openings: {}", row.join(" | "));
            // The mirror rays' exits, a pass of its own from the same picture.
            b.passes = vec![exits(&b.card, &whole)];
            let mut took: Vec<f64> = (0..9).map(|_| (b.texels = Some(Vec::new()), b.go(&seen, false), b.took).2).collect();
            took.sort_by(f64::total_cmp);
            println!("{what}, {count} openings: mirror rays' exits {:.3}", took[4]);
            let _ = std::io::stdout().flush();
        }
    }
}

/// What the trace writes, in a file a scene (`LARP_TEST_TRACE_OUT`, a folder): the probes' means, then every texel's
/// light and its ray's length, from the grids, the light kept and the picture after a dozen frames. Those are written to
/// `LARP_TEST_TRACE_IN` where it has none yet, and taken from there where it has (what is kept by place is not the same
/// from run to run, places being taken in whatever order the card has them). For comparing two builds bit for bit.
#[test]
#[ignore = "needs a D3D12 device and LARP_TEST_TRACE_OUT: cargo test --release -p larp-gpu --lib -- --ignored what_the_trace_gives"]
fn what_the_trace_gives() {
    let folder = std::path::PathBuf::from(std::env::var("LARP_TEST_TRACE_OUT").expect("LARP_TEST_TRACE_OUT"));
    std::fs::create_dir_all(&folder).expect("the folder");
    println!("on {}", card_name(&Card::new()));
    let night = || super::rooms::lamp_house(super::rooms::LAMP);
    let scenes: [(&str, f32, Scene, (V3, f32), usize); 10] = [
        ("room-day-window-0", 1.0, house(), ([4.0, -3.4, 1.6], 90.0), 0),
        ("room-day-window-5", 1.0, house(), ([4.0, -3.4, 1.6], 90.0), 5),
        ("room-day-window-25", 1.0, house(), ([4.0, -3.4, 1.6], 90.0), 25),
        ("room-day-window-90", 1.0, house(), ([4.0, -3.4, 1.6], 90.0), 90),
        ("room-day-away-25", 1.0, house(), ([4.0, 4.6, 1.6], -90.0), 25),
        ("room-night-window-5", 0.0005, night(), ([4.0, -3.4, 1.6], 90.0), 5),
        ("house-from-the-street-5", 1.0, house(), ([4.0, 11.5, 1.7], -90.0), 5),
        ("street-day", 1.0, scene(), FACING, 0),
        ("street-dusk", 0.01, scene(), FACING, 0),
        ("street-night", 0.0005, scene(), FACING, 0),
    ];
    for (name, day, s, look, count) in scenes {
        let mut b = Bench::of(Way::Now, day, s);
        b.openings = openings(count);
        let seen = b.look(look.0, look.1);
        let kept = std::path::PathBuf::from(std::env::var("LARP_TEST_TRACE_IN").expect("LARP_TEST_TRACE_IN")).join(name);
        // The sky's buffer up to what the trace writes there itself, the grid, the store and the probes' light.
        let sizes = [256 + 64 * 64 * 16 + 96 + kept::BYTES as usize + street::BYTES as usize, OCC_BYTES, 163_840 * 64 + 512, PROBES as usize * 4];
        if !kept.exists() {
            for _ in 0..12 {
                b.go(&seen, false);
            }
            let store = b.store.as_ref().expect("the store").0.clone();
            let mut all = Vec::new();
            for (buffer, size) in [&b.sky, &b.occ, &store].into_iter().zip(sizes) {
                all.extend(b.card.read(buffer, 0, size as u64));
            }
            all.extend(b.words.iter().flat_map(|w| w.to_le_bytes()));
            std::fs::write(&kept, all).expect("kept");
        }
        let all = std::fs::read(&kept).expect("what was kept");
        let mut from = 0;
        let mut part = |size: usize| (from += size, all[from - size..from].to_vec()).1;
        let mut sky = part(sizes[0]);
        sky.resize(SKY_BYTES as usize, 0);
        let (occ, store) = (part(sizes[1]), part(sizes[2]));
        b.words = part(sizes[3]).chunks_exact(4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect();
        b.means = b.words.iter().map(|w| (w >> 9 & 511) as f32 * 2f32.powi((w >> 27) as i32 - 24)).collect();
        b.before = Some(seen.lit.clone());
        b.frame = 13;
        // The trace alone.
        b.passes = vec![b.passes[b.passes.len() - 2].clone()];
        let mut out = Vec::new();
        for texels in [false, true] {
            let (words, means) = (b.words.clone(), b.means.clone());
            (b.sky, b.occ, b.store.as_mut().expect("the store").0) = (b.card.buffer(&sky), b.card.buffer(&occ), b.card.buffer(&store));
            b.texels = texels.then(Vec::new);
            b.go(&seen, false);
            match b.texels.take() {
                Some(t) => out.extend(&t[..(PROBES * 512) as usize]),
                None => out.extend(b.words.iter().flat_map(|w| w.to_le_bytes())),
            }
            (b.words, b.means, b.frame) = (words, means, 13);
        }
        // And the mirror rays' exits.
        b.passes = vec![exits(&b.card, &source_with(true, false, &NOW))];
        b.texels = Some(Vec::new());
        b.go(&seen, false);
        out.extend(&b.texels.take().expect("the exits")[..(W * H) as usize]);
        std::fs::write(folder.join(name), &out).expect("written");
        println!("{name}: {} probes", b.words.len());
    }
}
