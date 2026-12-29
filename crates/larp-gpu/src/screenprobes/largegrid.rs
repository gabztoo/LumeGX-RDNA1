//! The probes' programs on the title's grid at ultra above 1920 x 1088: more probes than a row of groups has, so the
//! last row's groups go past the last probe. The records' buffer ends with the last probe, and a root view has no end: a
//! read past it is another buffer's memory or costs the card. (Seen: the card stands such a read here, and nothing
//! of it shows in the light. `crate::rootreads` is what finds one; this is for the grid itself.)

use windows::core::s;

use super::worldcache::tests::{Card, bytes32};
use super::*;

const W: u32 = 2560;
const H: u32 = 1440;
const UNTOUCHED: u32 = 0x1111_1111;

/// Every eleventh probe looks at a wall, and the last; the others are off.
fn live(p: u32, probes: u32) -> bool {
    p + 1 == probes || p < probes && p.is_multiple_of(11)
}

/// `passes` in order (`[0, 0, 1]`: a group a probe) at ultra: the device stays, each live probe has its mean, and nothing is
/// written for the others or past the last.
fn at_ultra(card: &Card, name: &str, passes: &[(ID3D12PipelineState, [u32; 3])]) {
    let (tile, sets) = GRIDS[2];
    let (across, tiles) = (W / tile, W / tile * (H / tile));
    let probes = tiles * sets;
    assert_eq!(grid(u64::from(probes), W, H), Some(GRIDS[2]));
    let (gx, gy) = probe_groups(u64::from(probes));
    assert!(gx * gy > probes, "groups past the last probe");
    // A wall two metres off, seen by a camera at the origin that looks along y.
    let near = 0.1f32;
    let records: Vec<u32> = (0..probes)
        .flat_map(|p| {
            let (x, y) = (p % across * tile + tile / 2, p / across * tile + tile / 2);
            [x | y << 13, if live(p, probes) { 2.0f32 } else { -1.0 }.to_bits(), 0x0080_0080]
        })
        .collect();
    let mut camera = vec![0u32; 72];
    camera[2] = near.to_bits();
    for (i, v) in [1.0f32, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0].iter().enumerate() {
        camera[4 + i] = v.to_bits();
    }
    (camera[17], camera[18]) = ((W as f32).to_bits(), (H as f32).to_bits());
    let depth = card.texture(W, H, DXGI_FORMAT_R32_FLOAT, 4, &bytes32(&vec![(near / 2.0).to_bits(); (W * H) as usize]), false);
    let image = card.texture(2048, 1024, DXGI_FORMAT_R32_UINT, 4, &vec![0u8; 2048 * 1024 * 4], true);
    let (camera, globals, k) = (card.input(&bytes32(&camera)), card.input(&[0; 1024]), card.input(&bytes32(&[1.0f32.to_bits(); 4])));
    // Exactly the probes', as the title's; the means have the rest of the last row behind them, to be seen untouched.
    let records = card.buffer(&bytes32(&records));
    let row = (gx * gy) as usize;
    let means = card.buffer(&bytes32(&vec![UNTOUCHED; row]));
    let flags = card.buffer(&vec![0u8; row * 4]);
    let words = card.buffer(&vec![0u8; row * 64 * 8]);
    let sky = card.buffer(&vec![0u8; SKY_BYTES as usize]);
    let (cpu, table) = card.pass.table(&card.device);
    let at = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + (k * card.pass.step) as usize };
    let mut c = [0u32; CONSTANTS as usize];
    (c[0], c[2], c[3], c[4], c[5]) = (1, W, H, probes, tiles);
    (c[8], c[9], c[10], c[11]) = (8, 4.0f32.to_bits(), W / 2, H / 2);
    (c[16], c[23], c[24], c[27]) = (tile, sets, HY_FILTER1, 1.0f32.to_bits());
    // SAFETY: slots of our heap, live resources, an open list, our root signature and pipelines.
    unsafe {
        card.device.CreateShaderResourceView(&depth, Some(&srv(DXGI_FORMAT_R32_FLOAT, 0)), at(0));
        card.device.CreateUnorderedAccessView(&image, None::<&ID3D12Resource>, Some(&uav(DXGI_FORMAT_R32_UINT)), at(3));
        let gpu = |r: &ID3D12Resource| r.GetGPUVirtualAddress();
        let views = [
            (P_WORDS, gpu(&words)),
            (P_CAMERA, gpu(&camera)),
            (P_K_NOW, gpu(&k)),
            (P_K_BEFORE, gpu(&k)),
            (P_RECORDS, gpu(&records)),
            (P_MEANS, gpu(&means)),
            (P_FLAGS, gpu(&flags)),
            (P_SKY, gpu(&sky)),
            (P_GLOBALS, gpu(&globals)),
        ];
        bind(&card.list, &card.pass, table, &views);
        card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, c.as_ptr().cast(), 0);
        for (pso, [x, y, z]) in passes {
            let (x, y) = if *x == 0 { (gx, gy) } else { (*x, *y) };
            card.list.SetPipelineState(pso);
            card.list.Dispatch(x, y, *z);
            card.uav_barrier();
        }
    }
    card.run();
    let got = card.read(&means, 0, row as u64 * 4);
    for (p, m) in got.chunks_exact(4).enumerate() {
        let touched = u32::from_le_bytes(m.try_into().unwrap()) != UNTOUCHED;
        assert_eq!(touched, live(p as u32, probes), "{name}: probe {p} of {probes}");
    }
}

fn every_way(card: &Card) {
    let text = source_with(true, false, &["OCC_OWN", "OCC_NO_BODIES"]);
    let mut passes = traced::tests::steps(card, &text);
    passes.push((card.pso(&text, s!("filter")), [0, 0, 1]));
    at_ultra(card, "the trace and its filter", &passes);
    let text = source_with(true, false, &["OCC_OWN", "OCC_NO_BODIES", "KEPT_LIGHT"]) + include_str!("../screenprobes_simple.hlsl");
    at_ultra(card, "the simple light", &[(card.pso(&text, s!("simple_probes")), [0, 0, 1])]);
}

#[test]
fn a_grid_of_more_probes_than_a_row_reads_none_past_the_last() {
    let _one = crate::softdevice::one();
    every_way(&Card::software());
}

#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored the_cards_grid_of_more"]
fn the_cards_grid_of_more_probes_than_a_row() {
    every_way(&Card::new());
}
