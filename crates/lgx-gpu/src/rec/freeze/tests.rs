use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use ash::vk;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::{D3D12_RENDER_TARGET_VIEW_DESC, D3D12_RTV_DIMENSION_TEXTURE2DARRAY, D3D12_VIEWPORT};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::{parse, wanted};
use crate::desc::views::target;
use crate::obj::This;
use crate::obj::root::Spill;
use crate::pso::key::VertexStage;
use crate::pso::template::{ComputeTemplate, DepthBias, Face, GraphicsTemplate, InputElement, Program, Stage, Template, intern_input_layout, program_hash};
use crate::rec::state::{IndexBuffer, ListState, VertexBuffer};
use crate::tex::on_card::{Card, Texture};

#[test]
fn programs_and_pairs_are_asked_for() {
    let asked = vec![vec!["5f8a".to_string(), "341c".to_string()], vec!["e81b".to_string()]];
    let names = |a: &str, b: &str| [a.to_string(), b.to_string()];
    assert!(wanted(&asked, &names("5f8ad1d5", "341cfdae")));
    assert!(!wanted(&asked, &names("5f8ad1d5", "3d4cda20")));
    assert!(wanted(&asked, &names("e81b6e82", "20a277db")));
    let line = parse("user:1,ff,0 mesh:1 in=POSITION,0,6 none: ");
    assert_eq!((&line["user"][..], &line["mesh"][..], line["none"].len()), (&[1, 255, 0][..], &[1][..], 0));
}

/// The typeless resource format behind a depth view's.
fn depth_resource(view: i32) -> i32 {
    match view {
        20 => 19,
        40 => 39,
        45 => 44,
        55 => 53,
        f => f,
    }
}

pub(in crate::rec) struct Kept {
    pub(in crate::rec) dir: PathBuf,
    /// (kind, address, slots)
    pub(in crate::rec) heaps: Vec<(u32, u64, u32)>,
    ring: Option<u64>,
    runs: Vec<(u64, u64)>,
    pub(in crate::rec) data: Vec<(u64, u64, u64)>,
}

pub(in crate::rec) fn kept(dir: PathBuf) -> Kept {
    let mut k = Kept { heaps: vec![], ring: None, runs: vec![], data: vec![], dir };
    for l in std::fs::read_to_string(k.dir.join("memory.txt")).unwrap().lines() {
        let (what, rest) = l.split_once(' ').unwrap();
        let v: Vec<u64> = rest.split(' ').map(|x| u64::from_str_radix(x, 16).unwrap()).collect();
        match what {
            "heap" => k.heaps.push((v[0] as u32, v[1], v[2] as u32)),
            "ring" => k.ring = Some(v[0]),
            "run" => k.runs.push((v[0], v[1])),
            "data" => k.data.push((v[0], v[1], v[2])),
            _ => panic!("{l}"),
        }
    }
    k
}

/// Puts the kept memory back at its addresses, for this process and the card. Texture descriptors (they name memory of
/// the process that made them) become empty; how many did.
pub(in crate::rec) fn put_back(k: &Kept) -> usize {
    use std::io::{Read, Seek};
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
    const READ_WRITE_GPU: (u64, u32) = (3, 0x404);
    let title = crate::mem::title();
    let g = title.g_range();
    let free = title.reserve_g().unwrap();
    let at = title.take_g(free, 0).unwrap();
    // SAFETY: the 32-bit range, just taken whole as one placeholder, becomes one reservation of this test's.
    unsafe {
        assert_ne!(VirtualFree(at as *mut _, 0, MEM_RELEASE), 0);
        assert_eq!(VirtualAlloc(at as *const _, free as usize, MEM_RESERVE, PAGE_READWRITE) as u64, at);
    }
    for &(va, len) in &k.runs {
        let kind = if g.contains(&va) { MEM_COMMIT } else { MEM_RESERVE | MEM_COMMIT };
        // SAFETY: new memory of this process, or the call fails.
        let p = unsafe { VirtualAlloc(va as *const _, len as usize, kind, PAGE_READWRITE) } as u64;
        assert_eq!(p, va, "{va:#x}+{len:#x}: {}", std::io::Error::last_os_error());
    }
    // (`LGX_FROZEN_MORE`: ranges the card had no memory at, `<address>+<bytes>` in hex, given zeros here.)
    let more: Vec<(u64, u64)> = std::env::var("LGX_FROZEN_MORE").unwrap_or_default().split(',').filter_map(|r| r.split_once('+')).map(|(a, n)| (u64::from_str_radix(a, 16).unwrap(), u64::from_str_radix(n, 16).unwrap())).collect();
    for &(va, len) in &more {
        // SAFETY: new memory of this process, or the call fails.
        let p = unsafe { VirtualAlloc(va as *const _, len as usize, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as u64;
        assert_eq!(p, va, "{va:#x}+{len:#x}: {}", std::io::Error::last_os_error());
        println!("zeros at {va:#x}+{len:#x}");
    }
    let mut file = std::fs::File::open(k.dir.join("memory.bin")).unwrap();
    for &(va, len, offset) in &k.data {
        file.seek(std::io::SeekFrom::Start(offset)).unwrap();
        // SAFETY: inside a run committed above.
        file.read_exact(unsafe { std::slice::from_raw_parts_mut(va as *mut u8, len as usize) }).unwrap();
    }
    let slots = |from: u64, n: u64| (0..n).map(move |i| (from + 32 * i) as *mut [u32; 8]);
    let mut textures = HashSet::new();
    for &(_, start, count) in k.heaps.iter().filter(|h| h.0 == 0) {
        // SAFETY: the kept view heap.
        textures.extend(slots(start, u64::from(count)).map(|p| unsafe { p.read() }).filter(|d| d[3] >> 31 == 1));
    }
    let mut emptied = 0;
    for &(va, len, _) in k.data.iter().filter(|d| g.contains(&d.0)) {
        for p in slots(va, len / 32) {
            // SAFETY: inside a run committed above.
            unsafe {
                let d = p.read();
                if d[3] >> 31 == 1 && textures.contains(&d) {
                    p.write([0; 8]);
                    emptied += 1;
                }
            }
        }
    }
    for &(va, len) in k.runs.iter().chain(&more) {
        title.reserved(va, len, MEM_COMMIT, READ_WRITE_GPU.0, READ_WRITE_GPU.1);
        if g.contains(&va) && let Some(host) = crate::host::vk() && let Err(e) = host.memory.show(va, len) {
            println!("{va:#x}+{len:#x} is not in the heap view: {e}");
        }
    }
    title.flush_remaps();
    if let Some(ring) = k.ring {
        crate::rec::table_blocks::FREE.only(ring);
    }
    *crate::obj::descriptor_heap::KEPT.lock().unwrap() = k.heaps.iter().enumerate().map(|(i, &h)| (i + 1, h)).collect();
    emptied
}

pub(in crate::rec) type Line<'a> = HashMap<&'a str, Vec<u64>>;

pub(in crate::rec) fn words<const N: usize>(l: &Line, key: &str) -> [u32; N] {
    std::array::from_fn(|i| l.get(key).and_then(|v| v.get(i)).map_or(0, |&v| v as u32))
}

pub(in crate::rec) fn hash_of(l: &Line, key: &str) -> [u8; 32] {
    let mut h = [0; 32];
    h.chunks_exact_mut(8).zip(&l[key]).for_each(|(b, w)| b.copy_from_slice(&w.to_le_bytes()));
    h
}

pub(in crate::rec) fn container(h: &[u8; 32]) -> Vec<u8> {
    let id = blake3::Hash::from(*h).to_hex();
    let c = crate::rec::indirect::tests::container(&id).unwrap_or_else(|| panic!("no program {id}"));
    assert_eq!(program_hash(&c), *h);
    c
}

fn graphics(text: &str, l: &Line) -> This {
    let mesh = l["mesh"] == [1];
    let (v, p) = (hash_of(l, "vertex"), hash_of(l, "pixel"));
    let elements: Vec<InputElement> = text
        .split_whitespace()
        .filter_map(|t| t.strip_prefix("in="))
        .map(|t| {
            let f: Vec<&str> = t.split(',').collect();
            let n = |i: usize| f[i].parse::<i64>().unwrap();
            InputElement { name: f[0].into(), index: n(1) as u32, format: n(2) as i32, slot: n(3) as u32, offset: n(4) as u32, class: n(5) as i32, step: n(6) as u32 }
        })
        .collect();
    let [rasterizer, depth_stencil, flags, sample_mask] = words(l, "fixed");
    let [dsv, samples, quality, topology, strip_cut] = words::<5>(l, "other").map(|x| x as u8);
    let [bias, clamp, slope] = words(l, "bias");
    let s: [u32; 12] = words(l, "stencil");
    let face = |k: usize| Face { fail: s[k] as i32, depth_fail: s[k + 1] as i32, pass: s[k + 2] as i32, func: s[k + 3] as i32, read: s[k + 4] as u8, write: s[k + 5] as u8 };
    let t = GraphicsTemplate {
        vertex: if mesh { VertexStage::Ms(v) } else { VertexStage::Vs(v) },
        ps: p,
        dhg: [None; 3],
        blend: words(l, "blend"),
        rasterizer,
        depth_stencil,
        rtv: words::<8>(l, "rtv").map(|x| x as u8),
        dsv,
        samples,
        quality,
        topology,
        strip_cut,
        flags,
        sample_mask,
        depth_bias: DepthBias { bias: bias as i32, clamp: f32::from_bits(clamp), slope: f32::from_bits(slope) },
        stencil: [face(0), face(6)],
        input: intern_input_layout(elements),
    };
    let v_code = container(&v);
    let p_code = (p != [0; 32]).then(|| container(&p));
    let mut programs = vec![Program { stage: if mesh { Stage::Mesh } else { Stage::Vs }, hash: v, container: &v_code }];
    programs.extend(p_code.as_ref().map(|c| Program { stage: Stage::Ps, hash: p, container: c }));
    crate::obj::pso::of_template(Template::Graphics(t), programs)
}

pub(in crate::rec) fn packet(pso: This) -> crate::obj::pso::Packet {
    // SAFETY: a pipeline object just made, never freed.
    unsafe { pso.cast::<u8>().add(0x10).cast::<crate::obj::pso::Packet>().read() }
}

/// Runs what `LGX_FREEZE` kept in `LGX_FROZEN`, the pieces of `LGX_FROZEN_WORK=<index>,...` (all by default) one after the
/// other, each a submission of its own, and says how long each took. Each is only prepared, not run, unless
/// `LGX_FROZEN_RUN=1` is set: it may cost the card. `LGX_FROZEN_GROUPS`: at most so many groups of a mesh dispatch, and so many
/// where its counts were the card's own. `LGX_FROZEN_WRITES=<file>`: every word the pieces changed goes there, to compare
/// two forms of a program.
#[test]
#[ignore = "may cost the card"]
fn a_frozen_submission_again() {
    let Some(card) = Card::get() else { return };
    let number = |name: &str| std::env::var(name).ok().map(|v| v.parse::<u32>().unwrap());
    let only: Option<Vec<usize>> = std::env::var("LGX_FROZEN_WORK").ok().map(|l| l.split(',').map(|n| n.parse().unwrap()).collect());
    let (run, most) = (number("LGX_FROZEN_RUN") == Some(1), number("LGX_FROZEN_GROUPS").unwrap_or(u32::MAX));
    crate::setup::install().unwrap();
    let k = kept(std::env::var_os("LGX_FROZEN").expect("LGX_FROZEN").into());
    let from = std::time::Instant::now();
    let emptied = put_back(&k);
    println!("memory: {} MiB seen, {} MiB put back, {emptied} texture descriptors emptied, {} ms", k.runs.iter().map(|r| r.1).sum::<u64>() >> 20, k.data.iter().map(|d| d.1).sum::<u64>() >> 20, from.elapsed().as_millis());
    let writes = std::env::var_os("LGX_FROZEN_WRITES");
    // SAFETY: committed by `put_back`, written by the card only while a piece runs.
    let memory = || k.runs.iter().map(|&(va, len)| (va, unsafe { std::slice::from_raw_parts(va as *const u32, len as usize / 4) }));
    let before: Vec<Vec<u32>> = memory().filter(|_| writes.is_some()).map(|(_, w)| w.to_vec()).collect();
    let heaps: Vec<usize> = (1..=k.heaps.len()).collect();
    let text = std::fs::read_to_string(k.dir.join("work.txt")).unwrap();
    // (Its tables lie in the memory put back: this process has no other below 4 GiB.)
    let alloc = crate::rec::AllocState::new(0);
    for (n, line) in text.lines().enumerate().filter(|(n, _)| only.as_ref().is_none_or(|o| o.contains(n))) {
        let l = parse(line);
        let name = line.split_whitespace().find_map(|t| t.strip_prefix("name=")).unwrap_or("-");
        let mut s = ListState::new(0);
        s.allocator = Some(std::ptr::NonNull::from(&alloc));
        s.heaps = std::array::from_fn(|i| heaps.get(i).copied().unwrap_or(0));
        let [sp_words, sp_all, sp_heaps] = words(&l, "spill");
        let spill = Spill { words: sp_words as u8, all: sp_all != 0, heaps: sp_heaps as u8 };
        println!("{n} {name}: start");
        if l.contains_key("compute") {
            let h = hash_of(&l, "compute");
            let code = container(&h);
            s.c.packet = packet(crate::obj::pso::of_template(Template::Compute(ComputeTemplate { cs: h }), vec![Program { stage: Stage::Compute, hash: h, container: &code }]));
            s.c.user = words(&l, "user");
            s.c.spill = spill;
            let g: [u32; 3] = words(&l, "groups");
            let mut why = "";
            let from = std::time::Instant::now();
            card.run(|cb| {
                s.record_into(Some(cb));
                let Some((cb, host, made)) = crate::rec::dispatch::ready(&mut s) else { return why = s.skip };
                if crate::rec::dispatch::bind(&mut s, cb, host, &made).is_none() {
                    return why = s.skip;
                }
                if run {
                    // SAFETY: a recording command buffer, its pipeline and user data just bound.
                    unsafe { host.dev.raw.cmd_dispatch(cb, g[0], g[1], g[2]) };
                }
            });
            println!("{n} {name}: dispatch {g:?} {} in {} ms", if why.is_empty() { "ended" } else { why }, from.elapsed().as_millis());
            assert!(crate::rec::trail::alive(&card.host.dev), "LOST at {n}");
            continue;
        }
        s.g.packet = packet(graphics(line, &l));
        s.g.user = words(&l, "user");
        s.g.spill = spill;
        let [w, h, layers] = words(&l, "area");
        let size = [w, h];
        let formats: [u32; 8] = words(&l, "rtv");
        let bound = &l["targets"];
        let colours: Vec<Option<Texture>> = bound.iter().enumerate().map(|(i, &b)| (b == 1 && formats[i] != 0).then(|| Texture::new(formats[i] as i32, 1, size, layers as u16))).collect();
        let mut slots: Vec<Box<[u64; 16]>> = colours.iter().map(|_| Box::new([0u64; 16])).collect();
        for (i, c) in colours.iter().enumerate() {
            let Some(c) = c else { continue };
            let mut view = D3D12_RENDER_TARGET_VIEW_DESC { Format: DXGI_FORMAT(formats[i] as i32), ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2DARRAY, ..Default::default() };
            view.Anonymous.Texture2DArray.ArraySize = layers;
            let slot = std::ptr::from_mut(&mut *slots[i]) as usize;
            crate::desc::views::create_rtv(std::ptr::null(), c.this, &view, slot as u64);
            s.rts[i] = slot;
        }
        s.n_rt = bound.len() as u8;
        let dsv = words::<1>(&l, "other")[0] as i32;
        let mut depth = (l["depth"] == [1] && dsv != 0).then(|| Texture::new(depth_resource(dsv), 2, size, layers as u16));
        let depth_target = depth.as_mut().and_then(|d| d.depth_view(dsv, 0));
        s.dsv = depth.as_ref().map_or(0, Texture::slot);
        for (i, v) in l["view"].chunks_exact(6).enumerate() {
            let f = |k: usize| f32::from_bits(v[k] as u32);
            s.viewports[i] = D3D12_VIEWPORT { TopLeftX: f(0), TopLeftY: f(1), Width: f(2), Height: f(3), MinDepth: f(4), MaxDepth: f(5) };
            s.n_viewports = i as u8 + 1;
        }
        for (i, r) in l["scissor"].chunks_exact(4).enumerate() {
            let e = |k: usize| r[k] as u32 as i32;
            s.scissors[i] = RECT { left: e(0), top: e(1), right: e(2), bottom: e(3) };
            s.n_scissors = i as u8 + 1;
        }
        [s.topology, s.fixed.stencil] = words(&l, "topology");
        s.fixed.blend = words::<4>(&l, "constant").map(f32::from_bits);
        for (i, v) in l["vb"].chunks_exact(3).enumerate() {
            s.vbs[i] = VertexBuffer { va: v[0], size: v[1] as u32, stride: v[2] as u32 };
        }
        s.ib = IndexBuffer { va: l["ib"][0], size: l["ib"][1] as u32, format: l["ib"][2] as u32 };
        let mesh = l["mesh"] == [1];
        let mut why = String::new();
        let mut call = String::from("no counts kept");
        let from = std::time::Instant::now();
        card.run(|cb| {
            let host = card.host;
            // (what depth the work before left is not kept: the far end, which everything passes)
            if let Some(d) = &depth_target {
                assert!(d.clear_depth(cb, 1, 0.0, 0));
            }
            s.rts[..usize::from(s.n_rt)].iter().filter_map(|&r| target(r)).for_each(|t| assert!(t.clear_colour(cb, [0.0; 4])));
            let all = (vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE);
            lgx_vk::submit::barrier(&host.dev.raw, cb, all.0, all.1, all.0, all.1);
            s.record_into(Some(cb));
            let Some((cb, rect)) = crate::rec::draw::prepare_as(&mut s, l.contains_key("indexed"), mesh) else { return why = s.skip.into() };
            let d = &host.dev.raw;
            // SAFETY: inside the pass `prepare_as` began, with a pipeline of the call's kind bound.
            unsafe {
                if let Some(g) = l.get("groups").map(|g| g[0] as u32).or((mesh && most != u32::MAX).then_some(most)) {
                    let g = g.min(most);
                    call = format!("{g} groups");
                    if run {
                        host.dev.mesh.as_ref().unwrap().cmd_draw_mesh_tasks(cb, g, 1, 1);
                    }
                } else if l.contains_key("indexed") {
                    let [n, i, first, base, inst] = words(&l, "indexed");
                    call = format!("{n} indices, {i} instances");
                    let (buf, off, room) = host.memory.buffer_at(s.ib.va).unwrap();
                    let ty = crate::rec::draw::index_type(s.ib.format);
                    host.dev.m5.cmd_bind_index_buffer2(cb, buf, off, crate::rec::indirect::index_bytes(s.ib.va, s.ib.size, room, ty).unwrap(), ty);
                    if run {
                        d.cmd_draw_indexed(cb, n, i, first, base as i32, inst);
                    }
                } else if l.contains_key("draw") {
                    let [n, i, first, inst] = words(&l, "draw");
                    call = format!("{n} vertices, {i} instances{}", if rect { ", rectangles" } else { "" });
                    if run {
                        d.cmd_draw(cb, n, i, first, inst);
                    }
                }
            }
            crate::rec::draw::finish(&mut s);
            s.outside();
        });
        let ms = from.elapsed().as_millis();
        let alive = crate::rec::trail::alive(&card.host.dev);
        let covered = depth.as_ref().filter(|_| alive && run && matches!(dsv, 20 | 40)).map(|d| card.texels(d.shader_view(dsv + 1), false, size).iter().filter(|t| t[0] != 0).count());
        println!("{n} {name}: {call} on {w}x{h}x{layers}, {} in {ms} ms, pixels covered {covered:?}, alive {alive}", if why.is_empty() { if run { "drawn" } else { "prepared" } } else { &why });
        assert!(alive, "LOST at {n}");
        // (`LGX_FROZEN_READ=1`: what each target that is read as floats holds after it.)
        for (i, c) in colours.iter().enumerate().filter(|_| run && number("LGX_FROZEN_READ") == Some(1)) {
            let Some(c) = c else { continue };
            let texels = card.texels(c.shader_view(formats[i] as i32), false, size);
            let channel = |k: usize| {
                let of = || texels.iter().map(|t| f32::from_bits(t[k]));
                let (written, broken) = (of().filter(|v| *v != 0.0).count(), of().filter(|v| !v.is_finite()).count());
                let ends = of().filter(|v| v.is_finite()).fold((0.0f32, 0.0f32), |(a, b), v| (a.min(v), b.max(v)));
                format!("{written} set, {broken} not finite, {:.4} to {:.4}", ends.0, ends.1)
            };
            println!("  target {i} format {}: {}", formats[i], (0..4).map(channel).collect::<Vec<_>>().join(" | "));
        }
    }
    if let Some(file) = writes {
        use std::io::Write;
        let (mut out, mut n) = (std::io::BufWriter::new(std::fs::File::create(file).unwrap()), 0);
        for ((va, now), then) in memory().zip(&before) {
            for (i, (now, then)) in now.iter().zip(then).enumerate().filter(|(_, (a, b))| a != b) {
                writeln!(out, "{:x} {then:08x} {now:08x}", va + 4 * i as u64).unwrap();
                n += 1;
            }
        }
        println!("{n} words changed");
    }
    println!("all ended");
}
