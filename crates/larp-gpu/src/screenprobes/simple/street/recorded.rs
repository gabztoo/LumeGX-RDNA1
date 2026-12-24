//! The simple light over recorded frames of the title (`LARP_QUICK_RECORDS`: a line a frame, its name, folder, the camera's
//! place and the sky's level; `LARP_QUICK_BASE`: for each the picture without its indirect light, the surfaces' colour and
//! the probe nearest to each pixel, so that the kept picture carries our own light; `LARP_QUICK_TEXTS`: the shader texts to
//! try, the present one written there first; `LARP_QUICK_OUT`: where the probes' light goes). The frames are no part of the
//! sources: without the variables there is nothing to do.

use super::*;

const ROWS: u32 = 1088;
const RECORDED: u32 = 4 * TILES;
const TILES: u32 = 60 * 34;

struct Frame {
    depth: ID3D12Resource,
    stencil: ID3D12Resource,
    camera: ID3D12Resource,
    globals: ID3D12Resource,
    k: [ID3D12Resource; 2],
    near: Vec<u16>,
    base: Vec<f32>,
    nearest: Vec<u32>,
    scale: [f32; 2],
    records: Vec<u8>,
    cube: ID3D12Resource,
}

fn words(file: &str) -> Vec<u32> {
    std::fs::read(file).expect("a file of the record").chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect()
}

impl Frame {
    /// The kept picture with the probes' light `means` (none: black) in place of the title's.
    fn picture(&self, card: &Card, means: &[u8]) -> ID3D12Resource {
        let light: Vec<V3> = means.chunks_exact(4).map(|b| {
            let w = u32::from_le_bytes(b.try_into().unwrap());
            let unit = ((w >> 27) as f32 - 24.0).exp2() * self.scale[0];
            [0, 9, 18].map(|s| (w >> s & 511) as f32 * unit)
        }).collect();
        let part = self.near.len() / 16;
        let mut lit = vec![0u8; self.near.len() * 8];
        std::thread::scope(|threads| {
            for (t, lit) in lit.chunks_mut(part * 8).enumerate() {
                let light = &light;
                threads.spawn(move || {
                    for (n, px) in lit.chunks_exact_mut(8).enumerate() {
                        let i = t * part + n;
                        let b = &self.base[i * 6..i * 6 + 6];
                        let l = light.get(self.nearest[i] as usize).copied().unwrap_or([0.0; 3]);
                        (0..3).for_each(|c| px[c * 2..c * 2 + 2].copy_from_slice(&half_bits((b[c] + b[3 + c] * l[c]) / self.scale[1]).to_le_bytes()));
                        px[6..].copy_from_slice(&self.near[i].to_le_bytes());
                    }
                });
            }
        });
        card.texture(W / 2, ROWS / 2, DXGI_FORMAT_R16G16B16A16_FLOAT, 8, &lit, true)
    }
}

fn load(card: &Card, folder: &str, base: &str, eye: V3, sky: f32) -> Frame {
    let meta = std::fs::read_to_string(format!("{folder}/meta.txt")).expect("a record");
    let last: u32 = meta.split_whitespace().nth(3).and_then(|n| n.parse::<u32>().ok()).expect("its frames") - 1;
    let file = |name: &str| std::fs::read(format!("{folder}/{last}.{name}")).expect("a file of the record");
    let float = |b: &[u8], i: usize| f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
    let (depth, camera) = (file("depth"), file("camera"));
    // The kept colour's depths: half the size, the first of each four pixels.
    let (near, far) = (float(&camera, 2), float(&camera, 3));
    let mut depths = Vec::with_capacity((W / 2 * ROWS / 2) as usize);
    for y in (0..ROWS).step_by(2) {
        for x in (0..W).step_by(2) {
            let i = (y * W + x) as usize;
            let d = float(&depth, i);
            depths.push(half_bits(if d > 0.0 { near / (far + 1.0 - d) } else { 0.0 }));
        }
    }
    let stencil: Vec<u32> = file("stencil").iter().flat_map(|s| [0, u32::from(*s)]).collect();
    let mut globals = vec![0u32; 256];
    (0..3).for_each(|k| globals[236 + k] = eye[k].to_bits());
    let k = |name: &str| {
        let k = float(&file(name), 0);
        card.input(&bytes32(&[k.to_bits(), (1.0 / k).to_bits(), 0, 0]))
    };
    let records = file("rec_post.npy");
    Frame {
        depth: card.texture(W, ROWS, DXGI_FORMAT_R32_FLOAT, 4, &depth, false),
        stencil: card.texture(W, ROWS, DXGI_FORMAT_R32G32_UINT, 8, &bytes32(&stencil), false),
        globals: card.input(&bytes32(&globals)),
        k: [k("k"), k("kprev")],
        near: depths,
        base: words(&format!("{base}.base")).into_iter().map(f32::from_bits).collect(),
        nearest: words(&format!("{base}.idx")),
        scale: ["k", "kprev"].map(|n| float(&file(n), 0)),
        records: records[records.len() - (RECORDED * 12) as usize..].to_vec(),
        // (The cube is not in the records: clouds of the sky's level.)
        cube: cube(card, sky / 1100.0, 0.0, true),
        camera: card.input(&camera),
    }
}

type Passes = Vec<(ID3D12PipelineState, [u32; 3])>;

/// The simple light's passes of a frame, from `text`.
fn passes(card: &Card, text: &str) -> Passes {
    let mut passes = vec![
        (card.pso(text, s!("occ_scroll")), [16, 16, 16]),
        (card.pso(text, s!("occ_carve")), [W.div_ceil(64), ROWS.div_ceil(64), 1]),
        (card.pso(text, s!("occ_solid")), [W.div_ceil(16), ROWS.div_ceil(16), 1]),
    ];
    passes.extend(kept::tests::steps(card, text, (W, ROWS)));
    if text.contains("void simple_level(") {
        passes.push((card.pso(text, s!("simple_level")), [1, 1, 1]));
    }
    passes.push((card.pso(text, s!("simple_probes")), [RECORDED, 1, 1]));
    passes.push((card.pso(text, s!("keep_view")), [W.div_ceil(16), ROWS.div_ceil(16), 1]));
    passes
}

/// `frames` frames of `f`: the probes' light (R9G9B9E5).
fn lit(card: &Card, f: &Frame, passes: &Passes, frames: u32) -> Vec<u8> {
    let (sky, occ) = (card.buffer(&vec![0u8; SKY_BYTES as usize]), card.buffer(&vec![0u8; OCC_BYTES]));
    let (records, means) = (card.buffer(&f.records), card.buffer(&vec![0u8; (RECORDED * 4) as usize]));
    let flags = card.buffer(&vec![0u8; (RECORDED * 4) as usize]);
    let image = card.texture(2048, 256, DXGI_FORMAT_R32_UINT, 4, &vec![0u8; 2048 * 256 * 4], true);
    let mut now = vec![0u8; (RECORDED * 4) as usize];
    let mut kept = f.picture(card, &now);
    for frame in 1..=frames {
        // (Our light in the picture anew every fourth frame, which is quicker.)
        if frame <= 4 || frame % 4 == 0 {
            kept = f.picture(card, &now);
        }
        let (cpu, table) = card.pass.table(&card.device);
        let at = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + (k * card.pass.step) as usize };
        let raw = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_UAV { FirstElement: 0, NumElements: (OCC_BYTES / 4) as u32, StructureByteStride: 0, CounterOffsetInBytes: 0, Flags: D3D12_BUFFER_UAV_FLAG_RAW },
            },
        };
        let mut c = [0u32; CONSTANTS as usize];
        (c[0], c[2], c[3], c[4], c[5], c[6], c[7]) = (frame, W, ROWS, RECORDED, TILES, 1, 1);
        (c[8], c[9], c[10], c[11], c[12]) = (STEPS, REACH.to_bits(), W / 2, ROWS / 2, INTERIOR_BITS);
        (c[13], c[14], c[15], c[16], c[17], c[19], c[23]) = (1, 1, 1, TILE, 1, 1, 4);
        (c[24], c[25], c[27]) = (HY_JITTER | HY_OCC_QUICK | HY_REPROJECT | HY_EYE | kept::HY_KEPT, MEAN_LIFE, 1.0f32.to_bits());
        let mut g4 = [0u32; G4_CONSTANTS as usize];
        g4[0] = 1 | 4 | 8;
        // SAFETY: slots of our heap, live resources, an open list, our root signature and pipelines.
        unsafe {
            let d = &card.device;
            d.CreateShaderResourceView(&f.depth, Some(&srv(DXGI_FORMAT_R32_FLOAT, 0)), at(0));
            d.CreateShaderResourceView(&f.stencil, Some(&srv(DXGI_FORMAT_R32G32_UINT, 0)), at(1));
            d.CreateUnorderedAccessView(&image, None::<&ID3D12Resource>, Some(&uav(DXGI_FORMAT_R32_UINT)), at(3));
            d.CreateUnorderedAccessView(&kept, None::<&ID3D12Resource>, Some(&uav(DXGI_FORMAT_R16G16B16A16_FLOAT)), at(4));
            d.CreateShaderResourceView(&f.cube, Some(&srv_faces(DXGI_FORMAT_R11G11B10_FLOAT)), at(7));
            d.CreateUnorderedAccessView(&occ, None::<&ID3D12Resource>, Some(&raw), at(8));
            let gpu = |r: &ID3D12Resource| r.GetGPUVirtualAddress();
            let views = [
                (P_CAMERA, gpu(&f.camera)),
                (P_K_NOW, gpu(&f.k[0])),
                (P_K_BEFORE, gpu(&f.k[1])),
                (P_RECORDS, gpu(&records)),
                (P_MEANS, gpu(&means)),
                (P_FLAGS, gpu(&flags)),
                (P_SKY, gpu(&sky)),
                (P_GLOBALS, gpu(&f.globals)),
            ];
            let l = &card.list;
            bind(l, &card.pass, table, &views);
            l.SetComputeRootUnorderedAccessView(worldcache::P_TARGET, gpu(&card.pass.spare));
            l.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, c.as_ptr().cast(), 0);
            l.SetComputeRoot32BitConstants(P_G4, G4_CONSTANTS, g4.as_ptr().cast(), 0);
            for (pso, [x, y, z]) in passes {
                l.SetPipelineState(pso);
                l.Dispatch(*x, *y, *z);
                card.uav_barrier();
            }
            card.run();
        }
        if frame < 4 || frame % 4 == 3 || frame == frames {
            now = card.read(&means, 0, u64::from(RECORDED) * 4);
        }
    }
    now
}

#[test]
#[ignore = "needs a D3D12 device and recorded frames: LARP_QUICK_RECORDS, LARP_QUICK_BASE, LARP_QUICK_TEXTS, LARP_QUICK_OUT"]
fn the_recorded_places() {
    let var = |name: &str| std::env::var(name).ok();
    let [Some(list), Some(base), Some(texts), Some(out)] = ["RECORDS", "BASE", "TEXTS", "OUT"].map(|n| var(&format!("LARP_QUICK_{n}"))) else { return };
    let present = format!("{texts}/present.hlsl");
    if !std::path::Path::new(&present).exists() {
        std::fs::write(&present, super::super::text(true, false, false)).expect("written");
        std::fs::write(format!("{texts}/mended.hlsl"), format!("{}{}", super::super::mends(|n| (n == "LARP_SIMPLE_MEND").then(|| "1".into())), super::super::text(true, false, false))).expect("written");
        return;
    }
    let card = Card::new();
    let tried: Vec<(String, Passes)> = var("LARP_QUICK_WAYS").unwrap_or("present".into()).split(',').map(|way| {
        (way.to_owned(), passes(&card, &std::fs::read_to_string(format!("{texts}/{way}.hlsl")).expect("a text")))
    }).collect();
    // (The programs are made before the card is asked for: a folder others wait for too.)
    let lock = var("LARP_QUICK_LOCK");
    if let Some(lock) = &lock {
        while std::fs::create_dir(lock).is_err() {
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        std::fs::write(format!("{out}/mine"), "").expect("written");
    }
    let frames = var("LARP_QUICK_FRAMES").and_then(|f| f.parse().ok()).unwrap_or(40);
    for line in std::fs::read_to_string(list).expect("the list").lines().filter(|l| !l.trim().is_empty()) {
        let w: Vec<&str> = line.split_whitespace().collect();
        let n = |i: usize| w[i].parse::<f32>().expect("a number");
        let f = load(&card, w[1], &format!("{base}/{}", w[0]), [n(2), n(3), n(4)], n(5));
        for (way, passes) in &tried {
            std::fs::write(format!("{out}/{}.{way}", w[0]), lit(&card, &f, passes, frames)).expect("written");
        }
    }
    if let Some(lock) = &lock {
        let _ = std::fs::remove_dir(lock);
        let _ = std::fs::remove_file(format!("{out}/mine"));
    }
}
