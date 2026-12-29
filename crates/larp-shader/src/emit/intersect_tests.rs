//! The ray-tracing node test end to end: a compute program of the console's code that runs
//! `image_bvh64_intersect_ray` (or the 32-bit form) once a thread, translated, run on the
//! default card and on WARP, and compared dword for dword with the CPU reference
//! ([`crate::bvh::reference`]). The program, the scene and its cases are fatality's
//! (`victory-shader/src/emit/intersect_tests.rs`, GPL-3.0-or-later); the title memory here is a
//! real directory of 64 KiB pages in two copies, so that a 128-byte node is read across them.

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::buffer_tests::gpu::{self, device, transition};
use super::host::{GPU_TEST_LOCK, Host};
use super::{HostShader, SLOT_MEMORY, SLOT_TABLES, USER_MEMORY_BASE, USER_ROOT_VIEW, USER_VIEW_BIAS, UserData, lower, validator};
use crate::bvh::reference::{self as reference, Ray, tests as nodes};
use crate::bvh;
use crate::native::{ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource};
use crate::resource::BvhNodes;
use crate::{io, ir, resource, structure};

/// Threads of one group, each with its own record.
const THREADS: u32 = 32;
/// Bytes of a thread's record: the node pointer (two dwords), the ray's
/// extent, origin, direction and inverse direction, and whether the
/// thread runs the instruction.
const RECORD: u32 = 64;
/// Where the nodes start in the buffer.
const NODES: u32 = THREADS * RECORD;
/// What the result registers hold before the instruction.
const BEFORE: [u32; 4] = [1, 2, 3, 4];

/// How the program names the nodes' memory.
#[derive(Clone, Copy, PartialEq)]
enum Descriptor {
    /// The buffer's descriptor from the table.
    Table,
    /// Numbers, as the title builds it: dwords 0 and 1 (the base address
    /// in 256-byte units and the box sorting bit); the size and the rest of
    /// the flags as the title sets them.
    Numbers(u32, u32),
}

/// The descriptor the title builds for the 64-bit form: the whole address
/// space, sorted boxes, barycentrics returned.
const WHOLE: Descriptor = Descriptor::Numbers(0, bvh::BOX_SORT);

/// The program: per thread, the record's twelve operand dwords in v1-v12,
/// the instruction's result in v13-v16 (under a lane mask of the threads
/// whose record says so), stored to the UAV at 16 bytes a thread.
fn program(wide: bool, descriptor: Descriptor) -> Vec<u32> {
    let mut w = vec![
        0xBE85_0380, // s_mov_b32 s5, 0
        0xF408_0202,
        0xFA00_0000, // s_load_dwordx4 s[8:11], s[4:5], 0x0
        0xF408_0302,
        0xFA00_0020, // s_load_dwordx4 s[12:15], s[4:5], 0x20
        0x3428_0086, // v_lshlrev_b32 v20, 6, v0
        0xE038_1000,
        0x8002_0114, // buffer_load_dwordx4 v[1:4], v20, s[8:11], 0 offen
        0xE038_1010,
        0x8002_0514, // buffer_load_dwordx4 v[5:8], v20, s[8:11], 0 offen offset:16
        0xE038_1020,
        0x8002_0914, // buffer_load_dwordx4 v[9:12], v20, s[8:11], 0 offen offset:32
        0xE030_1030,
        0x8002_1114, // buffer_load_dword v17, v20, s[8:11], 0 offen offset:48
    ];
    for k in 0..4u32 {
        // v_mov_b32 v13+k, 1+k
        w.push(0x7E00_0200 | (13 + k) << 17 | (0x81 + k));
    }
    let rsrc = match descriptor {
        Descriptor::Table => 8,
        Descriptor::Numbers(word0, word1) => {
            // s_mov_b32 s24, word0
            w.extend([0xBE98_03FF, word0]);
            if word1 == bvh::BOX_SORT {
                // As the title makes it.
                w.push(0xBE99_0B81); // s_brev_b32 s25, 1
            } else {
                w.extend([0xBE99_03FF, word1]); // s_mov_b32 s25, word1
            }
            w.extend([
                0xBE9A_03C1, // s_mov_b32 s26, -1
                0xBE9B_03FF,
                0x8900_03FF, // s_mov_b32 s27, 0x890003ff
            ]);
            24
        }
    };
    w.extend([
        0xBE94_037E, // s_mov_b32 s20, exec_lo
        0x7DAA_2280, // v_cmpx_ne_u32 exec_lo, 0, v17
    ]);
    let first = 0x0000_0D01 | (rsrc >> 2) << 16;
    if wide {
        // image_bvh64_intersect_ray v[13:16], [v1 .. v12], s[rsrc:rsrc+3]
        w.extend([0xF19C_9F07, first, 0x0504_0302, 0x0908_0706, 0x000C_0B0A]);
    } else {
        // image_bvh_intersect_ray v[13:16], [v1, v3 .. v12], s[rsrc:rsrc+3]
        w.extend([0xF198_9F07, first, 0x0605_0403, 0x0A09_0807, 0x0000_0C0B]);
    }
    w.extend([
        0xBEFE_0314, // s_mov_b32 exec_lo, s20
        0x342A_0084, // v_lshlrev_b32 v21, 4, v0
        0xE078_1000,
        0x8003_0D15, // buffer_store_dwordx4 v[13:16], v21, s[12:15], 0 offen
        0xBF81_0000, // s_endpgm
    ]);
    w
}

fn native(words: &[u32]) -> NativeProgram {
    let table = |kind, at| UsedResource {
        kind,
        root: RootType::Table,
        table_offset_dwords: at,
        lower_bound: 0,
        stride: 4,
        dwords: 4,
        user_data: 4,
        slot: 1,
    };
    NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 22,
        layout: vec![
            RootParam {
                root: RootType::Constants,
                table_offset_dwords: 0,
                sgprs: 4,
                base_register: 0,
                user_data: 0,
                slot: 0,
            },
            RootParam {
                root: RootType::Table,
                table_offset_dwords: 0,
                sgprs: 1,
                base_register: 0,
                user_data: 4,
                slot: 1,
            },
        ],
        used: vec![table(ResourceType::Srv, 0), table(ResourceType::Uav, 8)],
        io: StageIo::Cs(ComputeIo {
            rsrc2: 5 << 1,
            threads: [THREADS, 1, 1],
        }),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    }
}

/// Lowers the program as with `LARP_RT_LOWERED=1`; the DXIL is validated when the validator is
/// there.
fn build(wide: bool, descriptor: Descriptor) -> (HostShader, BvhNodes) {
    let native = native(&program(wide, descriptor));
    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
    let st = structure::structure(&p).expect("structure");
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
    let io = io::raise(&p, &native).expect("io::raise");
    let c = crate::dxbc::Container { digest: [0; 16], version: (0, 0), size: 0, parts: Vec::new(), raw: &[] };
    lower::TEST_LOWERED_WALKS.set(true);
    let shader = super::emit(&c, &native, &p, &st, &io, &res);
    lower::TEST_LOWERED_WALKS.set(false);
    let shader = shader.expect("emit");
    if let Ok(mut v) = validator::Validator::load(validator::Validator::default_path().as_deref()) {
        v.validate(&mut shader.dxil.clone()).expect("DXIL validation failed");
    }
    (shader, res.bvh[0].1)
}

/// One thread's test: a node (by its index in the node list), the kind its
/// pointer carries, and the ray; `None` leaves the thread masked out.
type Case = Option<(usize, u32, Ray)>;

/// The scene: node dwords (a 32-bit box node takes 32, the others 16) and
/// where each node starts, in dwords from the first node.
struct Scene {
    words: Vec<u32>,
    starts: Vec<usize>,
}

impl Scene {
    fn new() -> Self {
        Self {
            words: Vec::new(),
            starts: Vec::new(),
        }
    }

    /// Adds a node of `dwords` (16 or 32) and returns its index.
    fn add(&mut self, node: [u32; 28], dwords: usize) -> usize {
        self.starts.push(self.words.len());
        let mut padded = [0u32; 32];
        padded[..28].copy_from_slice(&node);
        // Bytes the instruction must not read as part of the node: what
        // follows a 64-byte node, and a box node's last 16 bytes.
        for w in padded.iter_mut().skip(if dwords == 16 { 16 } else { 28 }) {
            *w = 0x7fc0_dead;
        }
        self.words.extend(&padded[..dwords]);
        self.starts.len() - 1
    }

    /// The pointer of node `n` with `kind`, counted from the first node.
    fn pointer(&self, n: usize, kind: u32) -> u32 {
        (4 * self.starts[n] as u32) >> 3 | kind
    }

    /// What the instruction reads of node `n`.
    fn node(&self, n: usize) -> [u32; 28] {
        std::array::from_fn(|k| self.words.get(self.starts[n] + k).copied().unwrap_or(0))
    }
}

/// A small generator of repeatable numbers.
struct Numbers(u64);

impl Numbers {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as u32
    }

    /// A float in -1..1 in steps of 1/4096 (exactly representable).
    fn unit(&mut self) -> f32 {
        (self.next() % 8193) as f32 / 4096.0 - 1.0
    }

    fn vector(&mut self, scale: f32) -> [f32; 3] {
        [
            self.unit() * scale,
            self.unit() * scale,
            self.unit() * scale,
        ]
    }
}

/// The scene and batches of cases over it.
fn scene() -> (Scene, Vec<Vec<Case>>) {
    let mut s = Scene::new();
    let mut g = Numbers(0x5eed);
    const UNIT: [f32; 6] = [-1.0, -1.0, -1.0, 1.0, 1.0, 1.0];
    let moved =
        |b: [f32; 6], by: [f32; 3]| -> [f32; 6] { std::array::from_fn(|k| b[k] + by[k % 3]) };
    let off = [f32::NAN; 6];
    let mut box_nodes = Vec::new();
    // The boxes of the reference's own tests, in both widths.
    let lined = [
        moved(UNIT, [30.0, 0.0, 0.0]),
        moved(UNIT, [10.0, 0.0, 0.0]),
        moved(UNIT, [10.0, 5.0, 0.0]),
        moved(UNIT, [20.0, 0.0, 0.0]),
    ];
    let ids = [0x105, 0x20c, 0x304, 0x400];
    box_nodes.push((s.add(nodes::box32(ids, lined), 32), 5));
    box_nodes.push((s.add(nodes::box16(ids, lined), 16), 4));
    // Boxes around the origin, one switched off, one child missing.
    let around = [
        UNIT,
        moved(UNIT, [0.5, 0.5, 0.5]),
        off,
        [-4.0, -0.25, -0.25, 4.0, 0.25, 0.25],
    ];
    let ids2 = [8, bvh::NONE, 24, 0x1fff_fffc];
    box_nodes.push((s.add(nodes::box32(ids2, around), 32), 5));
    box_nodes.push((s.add(nodes::box16(ids2, around), 16), 4));
    // A child that is not there with inverted infinite bounds (the title's
    // builder leaves such slots): every ray "enters" it at minus infinity.
    let mut empty = lined;
    empty[1] = [f32::INFINITY, f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
    let ids3 = [0x105, bvh::NONE, 0x304, 0x400];
    box_nodes.push((s.add(nodes::box32(ids3, empty), 32), 5));
    // Random boxes.
    for n in 0..6 {
        let boxes: [[f32; 6]; 4] = std::array::from_fn(|_| {
            let (c, h) = (g.vector(8.0), g.vector(2.0).map(f32::abs));
            std::array::from_fn(|k| c[k % 3] + if k < 3 { -h[k] } else { h[k - 3] })
        });
        let ids: [u32; 4] = std::array::from_fn(|k| 0x1000 * (n + 1) + 8 * k as u32 + 5);
        if n % 2 == 0 {
            box_nodes.push((s.add(nodes::box32(ids, boxes), 32), 5));
        } else {
            box_nodes.push((s.add(nodes::box16(ids, boxes), 16), 4));
        }
    }
    // Triangles: one of the reference's tests, a pair as the title's
    // builder stores it, all four triangles of a full node with turned
    // ids, random ones.
    let mut triangle_nodes = Vec::new();
    let front = [[0.0, 2.0, 5.0], [2.0, -2.0, 5.0], [-2.0, -2.0, 5.0]];
    triangle_nodes.push((s.add(nodes::triangles(&front, 9), 16), 0));
    let pair = s.add(
        nodes::triangles(
            &[front[0], front[1], front[2], [2.0, 2.0, 5.0]],
            9 | 0x80 | 6 << 8,
        ),
        16,
    );
    triangle_nodes.extend([(pair, 0), (pair, 1)]);
    let five = [
        [-3.0, -1.0, 6.0],
        [-1.0, 2.0, 6.5],
        [1.0, -1.0, 6.0],
        [3.0, 2.0, 6.5],
        [5.0, -1.0, 7.0],
    ];
    // I and J per triangle: (1, 2), (2, 0), (0, 1), (1, 2).
    let full = s.add(nodes::triangles(&five, 9 | 2 << 8 | 4 << 16 | 9 << 24), 16);
    triangle_nodes.extend((0..4).map(|k| (full, k)));
    for _ in 0..5 {
        let c = g.vector(6.0);
        let v: [[f32; 3]; 3] = std::array::from_fn(|_| {
            let d = g.vector(3.0);
            [c[0] + d[0], c[1] + d[1], c[2] + d[2]]
        });
        triangle_nodes.push((s.add(nodes::triangles(&v, 9), 16), 0));
    }
    let mut cases: Vec<Case> = Vec::new();
    // Rays of the reference's tests against the lined-up boxes.
    for &(n, kind) in &box_nodes[..2] {
        for (origin, direction, extent) in [
            ([0.0; 3], [1.0, 0.0, 0.0], 1000.0),
            ([0.0; 3], [1.0, 0.0, 0.0], 19.5),
            ([0.0; 3], [1.0, 0.0, 0.0], 19.0),
            ([0.0; 3], [-1.0, 0.0, 0.0], 1000.0),
            ([40.0, 0.0, 0.0], [-2.0, 0.0, 0.0], 1000.0),
            ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0], 1000.0),
            ([0.0, 1.0, 0.0], [1.0, 0.0, 0.0], 1000.0),
            ([0.0, 0.5, 0.25], [1.0, -0.0, 0.0], 1000.0),
            ([0.0; 3], [0.0; 3], 1000.0),
        ] {
            cases.push(Some((n, kind, Ray::new(origin, direction, extent))));
        }
    }
    // Random rays at every box node, half of them aimed at a box.
    for &(n, kind) in &box_nodes {
        let words = s.node(n);
        let boxes = if kind == 5 {
            reference::boxes32(&words)
        } else {
            reference::boxes16(&words)
        };
        for k in 0..12 {
            let origin = g.vector(12.0);
            let direction = if k % 2 == 0 {
                let b = boxes[(k / 2) % 4];
                if b[0].is_nan() {
                    g.vector(1.0)
                } else {
                    std::array::from_fn(|a| (b[a] + b[3 + a]) / 2.0 - origin[a] + g.unit() / 2.0)
                }
            } else {
                g.vector(1.0)
            };
            let extent = if k % 3 == 0 { 6.0 } else { 100.0 };
            cases.push(Some((n, kind, Ray::new(origin, direction, extent))));
        }
    }
    // Rays at every triangle: aimed inside, at an edge, at a vertex, past
    // it, from both sides, along each axis.
    for &(n, kind) in &triangle_nodes {
        let p = reference::triangle_vertices(&s.node(n), kind);
        let at = |w: [f32; 3]| -> [f32; 3] {
            std::array::from_fn(|a| w[0] * p[0][a] + w[1] * p[1][a] + w[2] * p[2][a])
        };
        for (k, w) in [
            [0.5, 0.25, 0.25],
            [0.125, 0.75, 0.125],
            [0.5, 0.5, 0.0],
            [0.0, 0.5, 0.5],
            [1.0, 0.0, 0.0],
            [0.75, 0.75, -0.5],
            [-0.25, 0.5, 0.75],
            [0.25, 0.25, 0.5],
        ]
        .into_iter()
        .enumerate()
        {
            let target = at(w);
            let origin = if k % 2 == 0 { [0.0; 3] } else { g.vector(16.0) };
            let mut direction: [f32; 3] = std::array::from_fn(|a| target[a] - origin[a]);
            if k == 7 {
                // The triangle lies behind.
                direction = direction.map(|d| -d);
            }
            cases.push(Some((n, kind, Ray::new(origin, direction, 100.0))));
        }
        for axis in 0..3 {
            for sign in [1.0f32, -1.0] {
                let target = at([0.25, 0.5, 0.25]);
                let mut origin = target;
                origin[axis] -= 8.0 * sign;
                let mut direction = [0.0; 3];
                direction[axis] = sign;
                cases.push(Some((n, kind, Ray::new(origin, direction, 100.0))));
            }
        }
    }
    // Kinds the instruction does not read, and threads masked out.
    let ray = Ray::new([0.0; 3], [0.0, 0.0, 1.0], 100.0);
    cases.extend([
        Some((triangle_nodes[0].0, 6, ray)),
        Some((triangle_nodes[0].0, 7, ray)),
        None,
        Some((
            box_nodes[0].0,
            5,
            Ray::new([0.0; 3], [1.0, 0.0, 0.0], 1000.0),
        )),
        None,
    ]);
    let batches = cases
        .chunks(THREADS as usize)
        .map(<[Case]>::to_vec)
        .collect();
    (s, batches)
}

/// The buffer for one batch: the threads' records, then the nodes. Node
/// pointers count from `base` before the first node, in bytes.
fn records(scene: &Scene, batch: &[Case], base: u64) -> Vec<u32> {
    let mut data = vec![0u32; (NODES / 4) as usize];
    for (t, case) in batch.iter().enumerate() {
        let Some((n, kind, ray)) = case else { continue };
        let r = &mut data[t * (RECORD / 4) as usize..][..13];
        let pointer = (base >> 3) + u64::from(scene.pointer(*n, *kind));
        (r[0], r[1]) = (pointer as u32, (pointer >> 32) as u32);
        r[2] = ray.extent.to_bits();
        for a in 0..3 {
            r[3 + a] = ray.origin[a].to_bits();
            r[6 + a] = ray.direction[a].to_bits();
            r[9 + a] = ray.inverse[a].to_bits();
        }
        r[12] = 1;
    }
    data.extend(&scene.words);
    data
}

fn expected(scene: &Scene, case: &Case, sort: bool) -> [u32; 4] {
    match case {
        Some((n, kind, ray)) => reference::intersect(&scene.node(*n), *kind, ray, sort),
        None => BEFORE,
    }
}


/// Where a run's node pointers lead.
#[derive(Clone, Copy)]
enum Nodes {
    /// Into the buffer of the records, at [`NODES`].
    Buffer,
    /// Into title memory at this address, through a directory whose pages lie by turns in two
    /// copies, each from byte 256 on.
    Memory(u64),
}

/// A buffer the processor fills with `words`.
fn filled(device: &ID3D12Device, words: &[u32]) -> ID3D12Resource {
    let b = gpu::buffer(device, 4 * words.len() as u64, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
    let mut p = std::ptr::null_mut();
    // SAFETY: an upload buffer of that many dwords, mapped for the copy.
    unsafe {
        b.Map(0, None, Some(&mut p)).expect("Map");
        std::ptr::copy_nonoverlapping(words.as_ptr(), p.cast::<u32>(), words.len());
        b.Unmap(0, None);
    }
    b
}

thread_local! {
    /// The nodes lie in one part of title memory that has a view of its own (`super::MEMORY_PARTS`).
    static PARTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The heap slot of the null copy; the copies of title memory follow.
const COPIES: u32 = 4;

/// The four result dwords of each thread for one batch.
fn dispatch(host: &Host, shader: &HostShader, scene: &Scene, batch: &[Case], nodes: Nodes, pointers: u64) -> Vec<[u32; 4]> {
    const PAGE: u64 = 1 << 16;
    // The nodes by title address, each page in the copy of its turn.
    let mut directory = vec![0u32; 2 * super::MEMORY_PAGES as usize];
    let mut copies = [vec![0x7fc0_beefu32; 64], vec![0x7fc0_beefu32; 64]];
    if let (Nodes::Memory(at), true) = (nodes, PARTS.get()) {
        // Whole in the second part, from a page before it on; the directory's pages are empty, so nothing else finds a node.
        let first = at / PAGE - 1;
        copies[1] = vec![0x7fc0_dead; ((at - first * PAGE) / 4) as usize];
        copies[1].extend(&scene.words);
        copies[1].resize(copies[1].len().next_multiple_of(PAGE as usize / 4), 0x7fc0_dead);
        let entry = 2 * (super::MEMORY_PARTS as usize + 1);
        (directory[entry], directory[entry + 1]) = (first as u32, (4 * copies[1].len() as u64 / PAGE) as u32);
    } else if let Nodes::Memory(at) = nodes {
        let end = at + 4 * scene.words.len() as u64;
        for page in at / PAGE..=(end - 1) / PAGE {
            let copy = &mut copies[(page & 1) as usize];
            directory[2 * page as usize] = 1 + (page & 1) as u32;
            directory[2 * page as usize + 1] = 4 * copy.len() as u32;
            copy.extend((0..PAGE / 4).map(|k| {
                let byte = page * PAGE + 4 * k;
                byte.checked_sub(at).and_then(|b| scene.words.get(b as usize / 4)).copied().unwrap_or(0x7fc0_dead)
            }));
        }
    }
    let user = |u: &UserData| if u.root == RootType::Other(USER_MEMORY_BASE) { COPIES } else { 0 };
    let [out, ..] = go(host, shader, &records(scene, batch, pointers), &directory, copies, &user);
    out.as_chunks::<4>().0[..THREADS as usize].to_vec()
}

/// Runs one group of `shader`: `data` in a raw buffer at heap slot 0, 512 dwords to store to at
/// slot 1, the two `copies` of title memory behind slot [`COPIES`] and their `directory`, each
/// user-data dword as `user` says. What is in the three after it.
fn go(
    host: &Host,
    shader: &HostShader,
    data: &[u32],
    directory: &[u32],
    copies: [Vec<u32>; 2],
    user: &dyn Fn(&UserData) -> u32,
) -> [Vec<u32>; 3] {
    let device = &host.device;
    let (root, pso) = host.compute_pipeline(shader).expect("compute_pipeline");
    let data = filled(device, data);
    let copies = copies.map(|c| filled(device, &c));
    // SAFETY: D3D12 calls on live objects with valid descriptions; everything the list uses
    // outlives its execution, which is waited for.
    unsafe {
        let queue: ID3D12CommandQueue = device
            .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
            .expect("queue");
        let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("allocator");
        let list: ID3D12GraphicsCommandList =
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).expect("list");
        let bytes = 4 * 512;
        let out = gpu::buffer(device, bytes, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        let heap: ID3D12DescriptorHeap = device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: 2048,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })
            .expect("heap");
        let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
        let slot = |n: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: heap.GetCPUDescriptorHandleForHeapStart().ptr + n as usize * step };
        let raw = |dwords: u64| D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_UAV { NumElements: dwords as u32, Flags: D3D12_BUFFER_UAV_FLAG_RAW, ..Default::default() },
            },
        };
        for n in 0..16 {
            device.CreateUnorderedAccessView(None, None, Some(&raw(64)), slot(n));
        }
        let read = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_SRV {
                    NumElements: (data.GetDesc().Width / 4) as u32,
                    Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                    ..Default::default()
                },
            },
        };
        device.CreateShaderResourceView(&data, Some(&read), slot(0));
        device.CreateUnorderedAccessView(&out, None, Some(&raw(bytes / 4)), slot(1));
        // The copies' views are of buffers on the card, as the layer's are.
        let mut held = Vec::new();
        let mut written = vec![out.clone()];
        for (n, from) in copies.iter().enumerate() {
            let size = from.GetDesc().Width;
            let on_card = gpu::buffer(device, size, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COPY_DEST);
            list.CopyBufferRegion(&on_card, 0, from, 0, size);
            list.ResourceBarrier(&[transition(&on_card, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
            device.CreateUnorderedAccessView(&on_card, None, Some(&raw(size / 4)), slot(COPIES + 1 + n as u32));
            // (and as a part of memory of its own, which holds only where the directory says so)
            device.CreateUnorderedAccessView(&on_card, None, Some(&raw(size / 4)), slot(COPIES + super::MEMORY_PART_VIEWS + n as u32));
            written.push(on_card);
        }
        list.SetDescriptorHeaps(&[Some(heap.clone())]);
        list.SetComputeRootSignature(&root);
        list.SetPipelineState(&pso);
        let mut views: Vec<(u8, u8)> = (shader.root_cbvs.iter().map(|&r| (r, 0)))
            .chain(shader.root_srvs.iter().map(|&r| (r, 1)))
            .chain(shader.root_uavs.iter().map(|&r| (r, 2)))
            .collect();
        views.sort_unstable();
        views.dedup();
        let zeros = filled(device, &vec![0; 1 << 14]);
        // A table's entry `n` is the heap's slot `n`.
        let slots = filled(device, &(0..1 << 14).collect::<Vec<u32>>());
        let pages = filled(device, &directory);
        for (k, &(root, kind)) in views.iter().enumerate() {
            let param = 1 + k as u32;
            match kind {
                0 => list.SetComputeRootConstantBufferView(param, zeros.GetGPUVirtualAddress()),
                1 if root == SLOT_MEMORY => list.SetComputeRootShaderResourceView(param, pages.GetGPUVirtualAddress()),
                1 if root == SLOT_TABLES => list.SetComputeRootShaderResourceView(param, slots.GetGPUVirtualAddress()),
                1 => list.SetComputeRootShaderResourceView(param, zeros.GetGPUVirtualAddress()),
                _ => {
                    let b = gpu::buffer(device, 1 << 16, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
                    list.SetComputeRootUnorderedAccessView(param, b.GetGPUVirtualAddress());
                    held.push(b);
                }
            }
        }
        let mut words = vec![0u32; shader.user_data_dwords().max(1) as usize];
        for u in &shader.user_data {
            words[u.index as usize] = user(u);
        }
        list.SetComputeRoot32BitConstants(0, words.len() as u32, words.as_ptr().cast(), 0);
        list.Dispatch(1, 1, 1);
        let backs: Vec<ID3D12Resource> = written
            .iter()
            .map(|from| {
                let size = from.GetDesc().Width;
                let back = gpu::buffer(device, size, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
                list.ResourceBarrier(&[transition(from, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                list.CopyBufferRegion(&back, 0, from, 0, size);
                back
            })
            .collect();
        list.Close().expect("Close");
        queue.ExecuteCommandLists(&[Some(windows::core::Interface::cast(&list).expect("list"))]);
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("fence");
        queue.Signal(&fence, 1).expect("Signal");
        let start = std::time::Instant::now();
        while fence.GetCompletedValue() < 1 {
            device.GetDeviceRemovedReason().expect("the device");
            assert!(start.elapsed().as_secs() < 60, "the dispatch did not complete");
            std::thread::yield_now();
        }
        std::array::from_fn(|n| {
            let mut p = std::ptr::null_mut();
            backs[n].Map(0, None, Some(&mut p)).expect("Map");
            let got = std::slice::from_raw_parts(p.cast::<u32>(), backs[n].GetDesc().Width as usize / 4).to_vec();
            backs[n].Unmap(0, None);
            got
        })
    }
}

/// Runs every batch on the default card and on WARP and compares with the reference.
/// `pointers` is what node pointers count from, in bytes before the first node.
fn run(wide: bool, descriptor: Descriptor, nodes: Nodes, pointers: u64, sort: bool) {
    let (usual, place) = build(wide, descriptor);
    run_shader(&usual, place, nodes, pointers, sort);
    if let BvhNodes::Memory { .. } = place {
        // `LARP_NODE_READS=1`: the node read in one go.
        lower::TEST_NODE_READS.set(true);
        let (once, place) = build(wide, descriptor);
        lower::TEST_NODE_READS.set(false);
        assert_ne!(once.dxil, usual.dxil);
        // By the directory, then by a view of the whole part of memory.
        for parts in [false, true] {
            PARTS.set(parts);
            run_shader(&once, place, nodes, pointers, sort);
        }
        PARTS.set(false);
    }
}

fn run_shader(shader: &HostShader, place: BvhNodes, nodes: Nodes, pointers: u64, sort: bool) {
    assert_eq!(matches!(place, BvhNodes::Resource), matches!(nodes, Nodes::Buffer));
    let (scene, batches) = scene();
    // The reference must see a bit of everything, or the comparison proves little.
    let all: Vec<(&Case, [u32; 4])> = batches.iter().flatten().map(|c| (c, expected(&scene, c, sort))).collect();
    let boxes = |hits: usize| {
        let children = |r: &[u32; 4]| r.iter().filter(|&&x| x != bvh::NONE).count();
        all.iter().filter(|(c, r)| matches!(c, Some((_, 4 | 5, _))) && children(r) == hits).count()
    };
    let triangles = |hit: bool| {
        all.iter().filter(|(c, r)| matches!(c, Some((_, 0..=3, _))) && (r[0] != f32::INFINITY.to_bits()) == hit).count()
    };
    assert!(boxes(0) > 5 && boxes(1) > 5 && boxes(2) > 5 && boxes(3) > 0, "box cases");
    assert!(triangles(true) > 30 && triangles(false) > 30, "triangle cases");
    assert!(all.iter().any(|(c, _)| expected(&scene, c, true) != expected(&scene, c, false)), "no case tells sorted from unsorted");
    let _one = GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut ran = 0;
    for (label, warp) in [("hardware", false), ("warp", true)] {
        let host = match device(warp) {
            Ok(host) => host,
            Err(e) => {
                eprintln!("no SM 6.6 {label} device ({e}); skipped");
                continue;
            }
        };
        for (b, batch) in batches.iter().enumerate() {
            let out = dispatch(&host, shader, &scene, batch, nodes, pointers);
            for (t, got) in out.iter().enumerate() {
                // A thread past the batch has a record of zeros: it is masked out.
                let case = batch.get(t).copied().flatten();
                let want = expected(&scene, &case, sort);
                assert_eq!(*got, want, "{label}, batch {b} thread {t}: {case:x?}\n got {got:x?}\nwant {want:x?}");
            }
        }
        eprintln!("{label}: {} node tests as the reference", all.len());
        ran += 1;
    }
    assert!(ran > 0, "no SM 6.6 device");
}

#[test]
#[ignore = "requires a Shader Model 6.6 device"]
fn a_node_test_in_a_host_buffer_is_the_references() {
    for wide in [true, false] {
        run(wide, Descriptor::Table, Nodes::Buffer, u64::from(NODES), true);
    }
}

/// Where the tests' title memory puts the nodes: past 4 GiB; the first node, a 128-byte one,
/// begins in the last 64 bytes of a 64 KiB page, its second half in the other copy.
const BASE: u64 = 0x12_3456_FFC0;

#[test]
#[ignore = "requires a Shader Model 6.6 device"]
fn a_node_test_over_title_memory_is_the_references() {
    // The title's way: one descriptor for all of memory, the structure's address in the pointer.
    run(true, WHOLE, Nodes::Memory(BASE), BASE, true);
    run(true, WHOLE, Nodes::Memory(BASE + 64), BASE + 64, true);
}

#[test]
#[ignore = "requires a Shader Model 6.6 device"]
fn a_node_test_from_a_structures_own_address_is_the_references() {
    // The title's other way: the structure's address in the descriptor, in 256-byte units, and
    // a 32-bit pointer from there; with box sorting and without.
    let base = BASE & !0xFF;
    for sort in [0, bvh::BOX_SORT] {
        let d = Descriptor::Numbers((base >> 8) as u32, (base >> 40) as u32 | sort);
        run(false, d, Nodes::Memory(BASE), BASE - base, sort != 0);
    }
}

/// The program of the title's structure builder named `name` in its library, translated as with
/// `LARP_RT_LOWERED=1`. The library is a file of the title's: `BVH_DLL` names it, none without.
fn builder_program(name: &str) -> Option<HostShader> {
    let dll = std::fs::read(std::env::var_os("BVH_DLL")?).expect("the builder's library");
    let pdb = format!("\\{name}.pdb");
    let mut at = 0;
    while let Some(n) = dll[at..].windows(4).position(|w| w == b"DXBC") {
        at += n;
        let size = u32::from_le_bytes(dll[at + 24..at + 28].try_into().unwrap()) as usize;
        let container = &dll[at..at + size];
        if container.windows(pdb.len()).any(|w| w == pdb.as_bytes()) {
            lower::TEST_LOWERED_WALKS.set(true);
            let shader = super::translate(container);
            lower::TEST_LOWERED_WALKS.set(false);
            return Some(shader.expect("the program translates"));
        }
        at += size;
    }
    panic!("no program {name}");
}

#[test]
fn box_programs_translate_without_a_device() {
    for name in ["Box16Rehydration", "Box32Rehydration"] {
        let Some(shader) = builder_program(name) else { return };
        assert!(shader.root_uavs.is_empty());
        let count = RootType::Other(super::USER_BOX_THREADS);
        assert_eq!(shader.user_data.iter().filter(|u| u.root == count).count(), 1, "{name}");
        let mut validator = validator::Validator::load(validator::Validator::default_path().as_deref()).expect("DXIL validator");
        validator.validate(&mut shader.dxil.clone()).expect("builder DXIL");
        assert_eq!(shader.user_data.iter().find(|u| u.root == count).unwrap().index, 25);
        assert!(!shader.user_data.iter().any(|u| u.root == RootType::Other(super::USER_GROUP_BASE)));
    }
}

// Execute the translated entry branch on the CPU. The value counted by the first
// ballot is the offset of the child pointers after the node headers in each wave.
#[test]
fn threads_past_the_number_do_nothing() {
    use super::bitcode::trace::CONSTANT_WORD;
    if std::env::var_os("BVH_DLL").is_none() { return }
    for name in ["ReloadTriangles", "DecompressHeader"] {
        let word = builder_program(name).unwrap().user_data.iter()
            .find(|u| u.root == RootType::Other(super::USER_BOX_THREADS)).expect(name).index;
        super::path_tests::of_module(move |m| {
            // (0: dispatched by groups)
            let mut runs = Vec::new();
            for count in [0u32, 1, 31, 32, 33, 95] {
                CONSTANT_WORD.set(Some((word, count)));
                for id in 0..count.max(1).next_multiple_of(32) {
                    let touched = std::cell::Cell::new(false);
                    let run = m.trace(0, 1, &|op, _| {
                        if op.starts_with("threadId.") { return Some(u64::from(id)) }
                        if op.starts_with("rawBuffer") || op.starts_with("atomic") { touched.set(true) }
                        None
                    });
                    // (what DecompressHeader is given here has it leave by its own test: only
                    // the threads past the number are asked of it)
                    let runs_on = count == 0 || id < count;
                    assert!(runs_on || !touched.get(), "{name} surplus thread {id} of {count}");
                    if name == "ReloadTriangles" { assert_eq!(touched.get(), runs_on, "{name} thread {id} of {count}") }
                    runs.push(run);
                }
                CONSTANT_WORD.set(None);
            }
            runs
        }, || { builder_program(name).unwrap(); });
    }
}

#[test]
fn partial_box_waves_count_only_their_headers() {
    use super::bitcode::trace::CONSTANT_WORD;
    if std::env::var_os("BVH_DLL").is_none() { return }
    for name in ["Box16Rehydration", "Box32Rehydration"] {
        let word = builder_program(name).unwrap().user_data.iter()
            .find(|u| u.root == RootType::Other(super::USER_BOX_THREADS)).unwrap().index;
        let runs = super::path_tests::of_module(move |m| {
            let mut runs = Vec::new();
            for count in [1u32, 29, 63, 64, 65, 188, 192] {
                CONSTANT_WORD.set(Some((word, count)));
                for id in 0..count.next_multiple_of(64) {
                    let counted = std::cell::Cell::new(false);
                    let touched = std::cell::Cell::new(false);
                    let run = m.trace(0, 1, &|op, _| {
                        if op.starts_with("threadId.") { return Some(u64::from(id)) }
                        if op.starts_with("waveActiveBallot") { counted.set(true) }
                        if op.starts_with("rawBuffer") { touched.set(true) }
                        None
                    });
                    assert_eq!(counted.get(), id < count, "{name} thread {id} of {count}");
                    if id >= count { assert!(!touched.get(), "{name} surplus thread {id}"); }
                    runs.push(run);
                }
                CONSTANT_WORD.set(None);
            }
            runs
        }, || { builder_program(name).unwrap(); });
        assert_eq!(runs.len(), 768);
    }
}

#[test]
fn all_builder_programs_validate_without_a_device() {
    let Some(path) = std::env::var_os("BVH_DLL") else { return };
    let dll = std::fs::read(path).expect("builder DLL");
    let mut validator = validator::Validator::load(validator::Validator::default_path().as_deref()).expect("DXIL validator");
    let mut at = 0;
    let mut programs = 0;
    let mut guarded = 0;
    while let Some(n) = dll[at..].windows(4).position(|w| w == b"DXBC") {
        at += n;
        let size = u32::from_le_bytes(dll[at + 24..at + 28].try_into().unwrap()) as usize;
        assert!((32..=dll.len() - at).contains(&size));
        let data = &dll[at..at + size];
        at += size;
        lower::TEST_LOWERED_WALKS.set(true);
        let translated = super::translate(data);
        lower::TEST_LOWERED_WALKS.set(false);
        let mut shader = translated.expect("builder program translates");
        validator.validate(&mut shader.dxil).unwrap_or_else(|why| panic!("program {programs}: {why}"));
        programs += 1;
        guarded += usize::from(shader.user_data.iter().any(|u| u.root == RootType::Other(super::USER_BOX_THREADS)));
    }
    assert_eq!((programs, guarded), (52, 4));
}

/// The structure builder's `Box32Rehydration` unpacks a full or partial wave of box nodes: the
/// bounds of the children it reads, a bound given outright in the place of one, the children's
/// places in the parent table. A child pointer that leads 4 GiB away reads zeros: through a root
/// view, which has no end, it was memory the card does not have (the program was in flight when
/// an RX 5700 XT was lost in an older renderer).
#[test]
#[ignore = "requires a Shader Model 6.6 device"]
fn packed_box_nodes_are_unpacked_and_a_wild_pointer_reads_zeros() {
    let Some(shader) = builder_program("Box32Rehydration") else {
        return eprintln!("BVH_DLL is not set; skipped");
    };
    assert!(shader.root_uavs.is_empty(), "every view of the builder's has an end: {:?}", shader.root_uavs);
    for live in [1, 29, 60, 63, 64] {
        check_packed_level(&shader, live);
    }
}

fn check_packed_level(shader: &HostShader, live: usize) {
    // By byte from the root views: the nodes made (and packed), leaves, the parent table.
    const MADE: usize = 0x1000;
    const LEAVES: usize = 0x4000;
    const PARENTS: usize = 0x8000;
    /// The byte of a copy the title's address is at.
    const AT: [usize; 2] = [0x114, 0x24C];
    const WILD: u32 = 0x1FFF_FFF8 | 5;
    let mut packed = vec![0u32; 0x4000];
    let mut whole = vec![0u32; 0x4000];
    let mut g = Numbers(0xb0c5);
    let mut set = |byte: usize, w: u32| whole[(AT[1] + byte) / 4] = w;
    // 128 leaves, by turns a triangle of three corners and a 32-bit box node.
    let mut bounds = Vec::new();
    for n in 0..128 {
        let at = LEAVES + 128 * n;
        let mut b = [f32::INFINITY, f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
        let points = if n % 2 == 0 { 3 } else { 8 };
        for k in 0..points {
            let p = g.vector(50.0);
            for a in 0..3 {
                b[a] = b[a].min(p[a]);
                b[3 + a] = b[3 + a].max(p[a]);
                if n % 2 == 0 {
                    set(at + 12 * k + 4 * a, p[a].to_bits());
                }
            }
        }
        if n % 2 == 1 {
            for child in 0..4 {
                for k in 0..6 {
                    set(at + 16 + 24 * child + 4 * k, b[k].to_bits());
                }
            }
        }
        bounds.push(b);
    }
    // One wave of packed nodes: a dword each (the bounds given outright in bits 0 to 23, the children's
    // number in bits 24 to 31), then all children, then all bounds given.
    let empty = |k: usize| if k % 6 < 3 { f32::INFINITY } else { f32::NEG_INFINITY };
    let (mut heads, mut children, mut given) = (Vec::new(), Vec::new(), Vec::new());
    let mut want = Vec::new();
    for n in 0..live {
        let count = 1 + n % 4;
        let (mut node, mut mask) = ([0u32; 32], 0u32);
        for k in 0..24 {
            node[4 + k] = empty(k).to_bits();
        }
        for c in 0..4 {
            node[c] = bvh::NONE;
            if c >= count {
                continue;
            }
            let leaf = (2 * n + c) % 128;
            let wild = n == 9 && c == 1;
            node[c] = if wild { WILD } else { ((LEAVES + 128 * leaf) / 8) as u32 | if leaf % 2 == 0 { 0 } else { 5 } };
            children.push(node[c]);
            for k in 0..6 {
                node[4 + 6 * c + k] = if wild { 0 } else { bounds[leaf][k].to_bits() };
            }
        }
        if n % 3 == 0 {
            mask = 1 << (n % 6) | 1 << 5;
            for k in (0..24).filter(|k| mask >> k & 1 != 0) {
                let f = (1000 + 24 * n + k) as f32;
                given.push(f.to_bits());
                node[4 + k] = f.to_bits();
            }
        }
        heads.push(mask | (count as u32) << 24);
        want.push(node);
    }
    for (k, w) in heads.iter().chain(&children).chain(&given).enumerate() {
        packed[(AT[0] + MADE) / 4 + k] = *w;
    }
    let user = |u: &UserData| match (u.root, u.slot, u.dword) {
        (RootType::Other(super::USER_BOX_THREADS), 0, 0) => live as u32,
        (RootType::Constants, 0, 0) => MADE as u32,
        (RootType::Constants, 0, 1) => PARENTS as u32,
        (RootType::Constants, 0, 2) => MADE as u32,
        (RootType::Constants, 0, 3) => 0,
        (RootType::Other(USER_ROOT_VIEW), s @ (1 | 2), _) => COPIES + u32::from(s),
        (RootType::Other(USER_VIEW_BIAS), s @ (1 | 2), _) => AT[usize::from(s) - 1] as u32,
        other => panic!("user data {other:?}"),
    };
    let _one = GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut ran = 0;
    for (label, warp) in [("hardware", false), ("warp", true)] {
        let Ok(host) = device(warp) else { continue };
        if warp && host.compute_pipeline(shader).is_err() {
            // (its waves are not of 64 lanes, which the program states)
            eprintln!("WARP does not make the program; skipped");
            continue;
        }
        let directory = vec![0u32; 1 << 14];
        let [_, _, got] = go(&host, shader, &[0; 64], &directory, [packed.clone(), whole.clone()], &user);
        for (n, node) in want.iter().enumerate() {
            let at = (AT[1] + MADE + 128 * n) / 4;
            assert_eq!(&got[at..at + 32], node, "{label}: node {n}");
            // Its box children's entries of the parent table name it.
            for &c in node[..4].iter().filter(|&&c| c != bvh::NONE && c != WILD && c & 6 == 4) {
                let entry = (AT[1] + PARENTS + ((((c << 3) & !63) as usize - MADE) >> 4)) / 4;
                let parents: Vec<u32> = (0..live).filter(|&m| want[m][..4].contains(&c)).map(|m| ((MADE + 128 * m) >> 3) as u32 | 5).collect();
                assert!(parents.contains(&got[entry]), "{label}: the parent of {c:#x} is {:#x}", got[entry]);
            }
        }
        let tail = (AT[1] + MADE + 128 * live) / 4..(AT[1] + MADE + 128 * 64) / 4;
        assert_eq!(&got[tail.clone()], &whole[tail], "{label}: write past {live} nodes");
        eprintln!("{label}: {live} packed nodes unpacked");
        ran += 1;
    }
    assert!(ran > 0, "no SM 6.6 device");
}

/// The programs that trace a lamp's shadow rays through the structure its record names by a slot of
/// the view heap translate with their walks. They are files of the title's (`<hash>.bin`):
/// `TITLE_PROGRAMS` names their folder, none without.
#[test]
fn programs_that_pick_a_structure_from_the_heap_keep_their_walks() {
    let Some(dir) = std::env::var_os("TITLE_PROGRAMS") else { return };
    let mut validator = validator::Validator::load(validator::Validator::default_path().as_deref()).expect("DXIL validator");
    for hash in ["002e93a6cc2aa355", "07c93bfb77fecebb", "0e64f14fae060d04", "96ccb14ef981fd85", "dbdbf36298727135"] {
        let container = std::fs::read(std::path::Path::new(&dir).join(format!("{hash}.bin"))).expect(hash);
        lower::TEST_LOWERED_WALKS.set(true);
        let shader = super::translate(&container);
        lower::TEST_LOWERED_WALKS.set(false);
        let shader = shader.unwrap_or_else(|e| panic!("{hash}: {e}"));
        for slot in [super::SLOT_SHIFTS, SLOT_MEMORY] {
            assert!(shader.root_srvs.contains(&slot), "{hash}: t{slot}");
        }
        validator.validate(&mut shader.dxil.clone()).expect(hash);
    }
}

/// The structure builder's programs read the boxes other groups of their dispatch write: with
/// `lowered_walks` every view they write is globally coherent. They are in a file of the title's,
/// which `TITLE_BUILDER` names; none without.
#[test]
fn the_builders_programs_see_what_other_groups_wrote() {
    let Some(file) = std::env::var_os("TITLE_BUILDER") else { return };
    let file = std::fs::read(file).expect("the builder's file");
    let mut validator = validator::Validator::load(validator::Validator::default_path().as_deref()).expect("DXIL validator");
    let mut checked = 0;
    for at in (0..file.len() - 32).filter(|&at| &file[at..at + 4] == b"DXBC") {
        // (the container's size is its dword 6)
        let size = u32::from_le_bytes(file[at + 24..at + 28].try_into().expect("four bytes")) as usize;
        let Some(container) = file.get(at..at + size) else { continue };
        let Ok(native) = crate::Container::parse(container).and_then(|c| super::translated_program(&c)) else {
            continue;
        };
        if !crate::spill::is_spilled(&native) {
            continue;
        }
        lower::TEST_LOWERED_WALKS.set(true);
        let (shader, said) = super::shader::recording(|| super::translate(container));
        lower::TEST_LOWERED_WALKS.set(false);
        let name = format!("builder {at:#x}");
        let shader = match shader {
            Ok(shader) => shader,
            Err(e) => {
                println!("{name}: {e}");
                continue;
            }
        };
        let views: Vec<u32> = said
            .iter()
            .filter_map(|l| l.strip_prefix("handle 0x"))
            .filter_map(|l| u32::from_str_radix(l.split(' ').next()?, 16).ok())
            .collect();
        let read_only = views.iter().filter(|&&v| v & 0x1000 == 0).count();
        println!("{name}: {} views, {read_only} only read", views.len());
        assert!(views.iter().all(|v| v & 0x1000 == 0 || v & 0x4000 != 0), "{name}");
        validator.validate(&mut shader.dxil.clone()).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        checked += 1;
    }
    assert!(checked > 0);
}
