//! The title's ray-tracing structure builder under lgx: the builder is the
//! title's own DLL (`XboxBvhBuilder.dll`, loaded beside the title; beta2's host structures are not installed under
//! lgx, C6 `bvh_*`), and its calls that carry addresses go through the hooks here, which hand every address argument
//! to `lgx_gpu::diag::builder_call` (its allocation, its class, `bvh.calls`, `bvh.above_40_bits`) and then call the
//! builder as it was, with the arguments as they came.
//!
//! With `LGX_TREES=1` the calls that make trees (build, rehydrate, copy) go to `lgx_gpu::trees` instead, and the
//! library's own are not run; it still answers how large a tree is, which is not hooked.
//!
//! Import slots (title 1.0.2.1): 0x146793F78 the constructor, 0x146793F88
//! `BuildRaytracingAccelerationStructureBatched2X`, 0x146793F90 `CopyRaytracingAccelerationStructure`, 0x146793F98
//! `GetRaytracingAccelerationStructurePrebuildInfo`, 0x146793FA0 `RehydrateRaytracingAccelerationStructureBatched2X`,
//! 0x146793FA8 `Set64BitMortonCodes`. A list (F78/88/A0/A8) names the constructor and `Set64BitMortonCodes` where the
//! calls with addresses are Build (F88), Rehydrate (FA0) and Copy (F90); those three are hooked, and the constructor,
//! for its one line (the device the builder is made on).
//!
//! The batched descriptor (80 bytes) as `bvh_build_batched` 0x140FE4E50 fills it (read in its body): +0 the result
//! address, +8 the inputs' type, flags, count and layout (16 bytes), +24 the instance descriptors' address (top
//! level) or the geometry descriptors' pointer (bottom level), +32 the source (an update's), +40 the scratch, +48 the
//! post-build info count, +56 its pointer (`{address, type}`). Rehydrate takes D3D12's build descriptor (48 bytes:
//! result, the same 24 bytes of inputs, source, scratch) and the sources' CPU addresses. A geometry descriptor is
//! read in D3D12's layout (56 bytes: type, flags, then triangles' transform +8, formats and counts, index buffer +32,
//! vertex buffer +40; the console's header names the same structure; checked readable first).

use std::sync::atomic::{AtomicUsize, Ordering};

/// The builder's functions as they were.
static BUILD: AtomicUsize = AtomicUsize::new(0);
static REHYDRATE: AtomicUsize = AtomicUsize::new(0);
static COPY: AtomicUsize = AtomicUsize::new(0);
static MAKE: AtomicUsize = AtomicUsize::new(0);

/// The DLL as the title imports it, and the symbols hooked here (each a prefix of the decorated name).
pub const DLL: &str = "xboxbvhbuilder";
pub const MAKE_SYMBOL: &str = "??0XboxBvhBuilder@@";
pub const BUILD_SYMBOL: &str = "?BuildRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@";
pub const REHYDRATE_SYMBOL: &str = "?RehydrateRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@";
pub const COPY_SYMBOL: &str = "?CopyRaytracingAccelerationStructure@XboxBvhBuilder@@";

/// Bytes of one batched descriptor, of D3D12's build descriptor, of a geometry descriptor.
pub const BATCHED: usize = 80;
pub const BUILD_DESC: usize = 48;
pub const GEOMETRY: usize = 56;
/// Geometry descriptors read per structure at most (the rest are not logged).
const GEOMETRIES: usize = 64;

/// The hooks for the symbols, with the cell each keeps its original in (for the system layer's import hooking).
pub fn hooks() -> [(&'static str, usize, &'static AtomicUsize); 4] {
    [
        (MAKE_SYMBOL, made as *const () as usize, &MAKE),
        (BUILD_SYMBOL, build as *const () as usize, &BUILD),
        (REHYDRATE_SYMBOL, rehydrate as *const () as usize, &REHYDRATE),
        (COPY_SYMBOL, copy as *const () as usize, &COPY),
    ]
}

fn read_u64(at: usize) -> u64 {
    // SAFETY: callers check `at` readable for 8 bytes (or own it).
    unsafe { (at as *const u64).read_unaligned() }
}

fn read_u32(at: usize) -> u32 {
    // SAFETY: as above, 4 bytes.
    unsafe { (at as *const u32).read_unaligned() }
}

/// The inputs' part (+8 in both descriptors): type (0 top level, 1 bottom level), count, layout (0 an array, 1 an
/// array of pointers), and the word at +24 (instance address or geometry pointer). The address arguments it names.
fn input_args(desc: usize, out: &mut Vec<(&'static str, u64)>) {
    let (kind, count, layout, word) = (read_u32(desc + 8), read_u32(desc + 16) as usize, read_u32(desc + 20), read_u64(desc + 24));
    if kind == 0 {
        out.push(("instances", word));
        return;
    }
    let base = word as usize;
    for i in 0..count.min(GEOMETRIES) {
        let geometry = match layout {
            0 => base.wrapping_add(i * GEOMETRY),
            1 if super::readable(base + i * 8, 8) => read_u64(base + i * 8) as usize,
            _ => break,
        };
        if !super::readable(geometry, GEOMETRY) {
            break;
        }
        // Type 0: triangles (transform, index and vertex buffers); 1: procedural boxes (AABBs at +16).
        if read_u32(geometry) == 0 {
            out.push(("transform", read_u64(geometry + 8)));
            out.push(("index", read_u64(geometry + 32)));
            out.push(("vertex", read_u64(geometry + 40)));
        } else {
            out.push(("aabbs", read_u64(geometry + 16)));
        }
    }
}

/// The address arguments of one batched descriptor at `desc` (80 readable bytes).
pub fn batched_args(desc: usize) -> Vec<(&'static str, u64)> {
    let mut out = vec![("result", read_u64(desc)), ("source", read_u64(desc + 32)), ("scratch", read_u64(desc + 40))];
    if read_u32(desc + 8) == 0 {
        lgx_gpu::diag::top_level(read_u64(desc), read_u64(desc + 24), read_u32(desc + 16));
    }
    if !lgx_gpu::diag::builder_detail() {
        return out;
    }
    input_args(desc, &mut out);
    let (posts, post) = (read_u32(desc + 48) as usize, read_u64(desc + 56) as usize);
    for i in 0..posts.min(4) {
        if super::readable(post + i * 16, 16) {
            out.push(("postbuild", read_u64(post + i * 16)));
        }
    }
    out
}

/// The address arguments of one D3D12 build descriptor at `desc` (48 readable bytes) and its source's CPU address.
pub fn build_desc_args(desc: usize, cpu_source: Option<u64>) -> Vec<(&'static str, u64)> {
    let mut out = vec![("result", read_u64(desc)), ("source", read_u64(desc + 32)), ("scratch", read_u64(desc + 40))];
    if lgx_gpu::diag::builder_detail() {
        input_args(desc, &mut out);
    }
    if let Some(cpu) = cpu_source {
        out.push(("source_cpu", cpu));
    }
    out
}

/// Whether the builder's own arguments at `at` can be read here. The builder reads the same bytes right after, so the
/// system is asked only while the calls' details are logged.
fn given(at: usize, len: usize) -> bool {
    if lgx_gpu::mem::fewer_queries() && !lgx_gpu::diag::builder_detail() {
        return at != 0;
    }
    super::readable(at, len)
}

/// The first two words at `at`, if they can be read. (A copy by the system fails where a page has no memory; asking it
/// for the page's state walks the pages around it.)
fn head_of(at: usize) -> Option<[u32; 2]> {
    if !lgx_gpu::mem::fewer_queries() {
        return super::readable(at, 8).then(|| [read_u32(at), read_u32(at + 4)]);
    }
    let mut b = [0u8; 8];
    lgx_gpu::obj::resource::read_guarded(at as u64, &mut b).then(|| {
        let w = u64::from_le_bytes(b);
        [w as u32, (w >> 32) as u32]
    })
}

fn original<T>(cell: &AtomicUsize) -> Option<T> {
    let at = cell.load(Ordering::Acquire);
    // SAFETY: the cell holds the builder's function of type `T` (set at the import's hooking) or 0.
    (at != 0).then(|| unsafe { std::mem::transmute_copy::<usize, T>(&at) })
}

/// In place of `XboxBvhBuilder::XboxBvhBuilder(device, flag)`: the builder made as it was, on the device the title
/// passes (lgx's), said once.
extern "system" fn made(this: usize, device: usize, flag: u8) -> usize {
    tracing::info!(builder = format_args!("{this:#x}"), device = format_args!("{device:#x}"), flag, "lgx bvh: the title's builder made");
    match original::<extern "system" fn(usize, usize, u8) -> usize>(&MAKE) {
        Some(f) => f(this, device, flag),
        None => this,
    }
}

/// Whether nothing reads the title's trees: with the light without rays every view of one shows an empty tree. Its calls
/// make nothing then, as on our D3D12 path.
fn left_out() -> bool {
    let out = lgx_gpu::trees::simple();
    if out {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::info!("lgx bvh: no ray-tracing structures are built: the light without rays is drawn"));
    }
    out
}

/// In place of `BuildRaytracingAccelerationStructureBatched2X(list, count, descs)`.
extern "system" fn build(this: usize, list: usize, count: u32, descs: usize) {
    if lgx_gpu::trees::on() {
        return lgx_gpu::trees::build(list, count, descs as u64);
    }
    if left_out() {
        return;
    }
    for i in 0..count as usize {
        let desc = descs + i * BATCHED;
        if given(desc, BATCHED) {
            lgx_gpu::diag::builder_call("build", &batched_args(desc));
        }
    }
    if let Some(f) = original::<extern "system" fn(usize, usize, u32, usize)>(&BUILD) {
        f(this, list, count, descs);
    }
}

/// In place of `RehydrateRaytracingAccelerationStructureBatched2X(list, count, descs, cpu sources)`: the builder's
/// HRESULT as it gives it.
extern "system" fn rehydrate(this: usize, list: usize, count: u32, descs: usize, cpu: usize) -> i32 {
    if lgx_gpu::trees::on() {
        lgx_gpu::trees::rehydrate(list, count, descs as u64);
        return S_OK;
    }
    if left_out() {
        return S_OK;
    }
    let mut unpacked = Vec::new();
    for i in 0..count as usize {
        let desc = descs + i * BUILD_DESC;
        if given(desc, BUILD_DESC) {
            let source = head_of(cpu + i * 8).map(|[lo, hi]| u64::from(lo) | u64::from(hi) << 32);
            let head = source.and_then(|s| head_of(s as usize));
            let (at, from) = (read_u64(desc), read_u64(desc + 32));
            lgx_gpu::diag::tree_unpacked(at, from, head);
            unpacked.extend(head.and_then(|h| tree_in_place(at, from, h)));
            lgx_gpu::diag::builder_call("rehydrate", &build_desc_args(desc, source));
        }
    }
    // (The card unpacks its own copy of one in card memory, so that has to be what the title sees now.)
    if lgx_gpu::mem::moved::trees_on_card() {
        unpacked.iter().for_each(|r: &std::ops::Range<u64>| lgx_gpu::mem::moved::written(r.start, r.end - r.start));
    }
    let done = match original::<extern "system" fn(usize, usize, u32, usize, usize) -> i32>(&REHYDRATE) {
        Some(f) => f(this, list, count, descs, cpu),
        None => E_NOTIMPL,
    };
    if done >= 0 && lgx_gpu::rec::home::trees_on() {
        lgx_gpu::rec::home::to_ram(list, &unpacked);
    }
    done
}

/// The bytes of the tree at `at`, if it is unpacked where it lies. `head`: its header's first words, the kind and the
/// packed mark, and its size in 64 bytes less one.
fn tree_in_place(at: u64, from: u64, head: [u32; 2]) -> Option<std::ops::Range<u64>> {
    const PACKED: u32 = 1 << 24;
    /// Larger than any tree the title ships.
    const MOST: u32 = 1 << 22;
    (at != 0 && at == from && head[0] & 0xffff == 6 && head[0] & PACKED != 0 && head[1] < MOST).then(|| at..at + (u64::from(head[1]) + 1) * 64)
}

const S_OK: i32 = 0;
const E_NOTIMPL: i32 = 0x8000_4001_u32 as i32;

/// In place of `CopyRaytracingAccelerationStructure(list, destination, source, mode)`.
extern "system" fn copy(this: usize, list: usize, dest: u64, source: u64, mode: u32) {
    if lgx_gpu::trees::on() {
        return lgx_gpu::trees::copy(list, dest, source);
    }
    if left_out() {
        return;
    }
    lgx_gpu::diag::builder_call("copy", &[("result", dest), ("source", source)]);
    if let Some(f) = original::<extern "system" fn(usize, usize, u64, u64, u32)>(&COPY) {
        f(this, list, dest, source, mode);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// What the synthetic builder functions saw.
    static SEEN: Mutex<Vec<(&str, usize, usize, u32, u64)>> = Mutex::new(Vec::new());
    /// One test swaps the cells at a time.
    static CELLS: Mutex<()> = Mutex::new(());

    extern "system" fn fake_build(this: usize, list: usize, count: u32, descs: usize) {
        SEEN.lock().unwrap().push(("build", this, list, count, descs as u64));
    }
    extern "system" fn fake_rehydrate(this: usize, list: usize, count: u32, descs: usize, _cpu: usize) -> i32 {
        SEEN.lock().unwrap().push(("rehydrate", this, list, count, descs as u64));
        7
    }
    extern "system" fn fake_copy(this: usize, list: usize, dest: u64, _source: u64, mode: u32) {
        SEEN.lock().unwrap().push(("copy", this, list, mode, dest));
    }

    fn calls() -> u64 {
        lgx_gpu::counters::COUNTERS.total(lgx_gpu::counters::Counter::BvhCalls)
    }

    fn above() -> u64 {
        lgx_gpu::counters::COUNTERS.total(lgx_gpu::counters::Counter::BvhAbove40)
    }

    /// A batched descriptor naming `memory`: a bottom level of two triangle geometries (an array).
    fn bottom_level(memory: u64, geometries: &[u8]) -> [u8; BATCHED] {
        let mut d = [0u8; BATCHED];
        d[0..8].copy_from_slice(&memory.to_le_bytes());
        d[8..12].copy_from_slice(&1u32.to_le_bytes());
        d[16..20].copy_from_slice(&2u32.to_le_bytes());
        d[24..32].copy_from_slice(&(geometries.as_ptr() as u64).to_le_bytes());
        d[40..48].copy_from_slice(&(memory + 0x1000).to_le_bytes());
        d
    }

    #[test]
    fn batched_and_build_descriptors_give_every_address_argument() {
        let mut geometries = [0u8; 2 * GEOMETRY];
        for (i, g) in geometries.chunks_mut(GEOMETRY).enumerate() {
            let i = i as u64;
            g[8..16].copy_from_slice(&(0x100 + i).to_le_bytes());
            g[32..40].copy_from_slice(&(0x200 + i).to_le_bytes());
            g[40..48].copy_from_slice(&(0x300 + i).to_le_bytes());
        }
        let d = bottom_level(0x5000, &geometries);
        let got = batched_args(d.as_ptr() as usize);
        assert_eq!(
            got,
            [
                ("result", 0x5000),
                ("source", 0),
                ("scratch", 0x6000),
                ("transform", 0x100),
                ("index", 0x200),
                ("vertex", 0x300),
                ("transform", 0x101),
                ("index", 0x201),
                ("vertex", 0x301),
            ]
        );
        // A top level names its instance descriptors; a rehydrate its source's CPU address too.
        let mut top = [0u8; BUILD_DESC];
        top[0..8].copy_from_slice(&0x7000u64.to_le_bytes());
        top[24..32].copy_from_slice(&0x8000u64.to_le_bytes());
        let got = build_desc_args(top.as_ptr() as usize, Some(0x9000));
        assert_eq!(got, [("result", 0x7000), ("source", 0), ("scratch", 0), ("instances", 0x8000), ("source_cpu", 0x9000)]);
        assert_eq!(BUILD_DESC, size_of::<windows::Win32::Graphics::Direct3D12::D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC>());
    }

    #[test]
    fn a_tree_unpacked_in_place_is_known_by_its_header() {
        let head = [0x8102_0006, 0x24];
        assert_eq!(tree_in_place(0x4d_94e4_f100, 0x4d_94e4_f100, head), Some(0x4d_94e4_f100..0x4d_94e4_fa40));
        assert_eq!(tree_in_place(0x1000, 0x2000, head), None, "unpacked elsewhere");
        assert_eq!(tree_in_place(0x1000, 0x1000, [0x8002_0006, 0x24]), None, "not packed");
        assert_eq!(tree_in_place(0x1000, 0x1000, [0x8102_0006, u32::MAX]), None, "no header");
    }

    #[test]
    fn an_unreadable_geometry_pointer_is_not_followed() {
        let d = bottom_level(0x5000, &[]);
        let mut d = d;
        d[24..32].copy_from_slice(&0x10u64.to_le_bytes());
        assert_eq!(batched_args(d.as_ptr() as usize).len(), 3, "result, source, scratch only");
        d[20..24].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(batched_args(d.as_ptr() as usize).len(), 3, "pointer array not readable");
    }

    /// The hooks log every address and call the builder as it was, with the arguments as they came.
    #[test]
    fn hooked_builder_calls_are_counted_and_reach_the_builder_unchanged() {
        let _cells = CELLS.lock().unwrap_or_else(|e| e.into_inner());
        BUILD.store(fake_build as *const () as usize, Ordering::Release);
        REHYDRATE.store(fake_rehydrate as *const () as usize, Ordering::Release);
        COPY.store(fake_copy as *const () as usize, Ordering::Release);
        let block = vec![0u8; 1 << 16];
        let memory = block.as_ptr() as u64;
        let mut geometries = [0u8; 2 * GEOMETRY];
        geometries[40..48].copy_from_slice(&(1u64 << 41).to_le_bytes());
        let descs = [bottom_level(memory, &geometries), bottom_level(memory + 0x2000, &[0u8; 0])];
        let (c0, a0) = (calls(), above());
        build(0x11, 0x22, 2, descs.as_ptr() as usize);
        assert!(calls() >= c0 + 2, "one call per structure");
        assert!(above() > a0, "the vertex buffer at 2^41 is counted");
        let mut rd = [0u8; BUILD_DESC];
        rd[0..8].copy_from_slice(&memory.to_le_bytes());
        rd[24..32].copy_from_slice(&memory.to_le_bytes());
        let cpu = [memory + 8];
        assert_eq!(rehydrate(0x11, 0x33, 1, rd.as_ptr() as usize, cpu.as_ptr() as usize), 7, "the builder's HRESULT");
        copy(0x11, 0x44, memory, memory + 64, 2);
        let seen = std::mem::take(&mut *SEEN.lock().unwrap());
        assert_eq!(
            seen,
            [
                ("build", 0x11, 0x22, 2, descs.as_ptr() as u64),
                ("rehydrate", 0x11, 0x33, 1, rd.as_ptr() as u64),
                ("copy", 0x11, 0x44, 2, memory),
            ]
        );
        for cell in [&BUILD, &REHYDRATE, &COPY] {
            cell.store(0, Ordering::Release);
        }
    }

    #[test]
    fn hooks_name_the_four_symbols_once() {
        let names: Vec<_> = hooks().iter().map(|h| h.0).collect();
        assert_eq!(names, [MAKE_SYMBOL, BUILD_SYMBOL, REHYDRATE_SYMBOL, COPY_SYMBOL]);
        assert!(hooks().iter().all(|h| h.1 != 0));
    }
}
