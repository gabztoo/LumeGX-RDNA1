//! The console's ray-tracing structure builder (`XboxBvhBuilder.dll`) at its API boundary:
//! the title's calls into it, hooked at the title's imports (`apps/larp` places them), and
//! the two title functions every block of structure memory comes from and goes back through
//! (`xmem_alloc_wc_256_or_break`, `xmem_free_bvh`), detoured beside them. The DLL's prebuild,
//! build, rehydrate and copy are not called while the host has ray tracing: the prebuild is
//! answered with the host device's sizes, so every size the title holds for a structure and
//! its scratch is the host's, and the other three with host structures alone (`crate::rt`).
//! The title's structure memory is then the layer's buffers on the card: each block the title
//! asks for is a host buffer and its card address ([`structure_block`]), and a free of one
//! releases it ([`structure_freed`]); the title's own allocator over its arena's block runs
//! unchanged, over a card address. Of the DLL only its constructor, its destructor and
//! `Set64BitMortonCodes` run. Without host ray tracing the prebuild is the DLL's own and the two
//! memory functions run as they were: the title then sizes, allocates and calls as on the
//! console, and the calls make nothing. The imports and the two detours are placed together
//! or not at all (`apps/larp` `bvh_builder`); without them nothing builds the title's
//! structures, and the builder's own programs never run (`crate::pipeline`, `of_builder`).

#[cfg(feature = "diagnostics")]
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Set once the four are in place (see [`hooked`]).
static HOOKED: AtomicBool = AtomicBool::new(false);

/// The DLL's `GetRaytracingAccelerationStructurePrebuildInfo`, as the title's import was bound.
static CONSOLE_PREBUILD: AtomicUsize = AtomicUsize::new(0);

/// Whether the calls are hooked: only then are host structures built.
pub(crate) fn hooked() -> bool {
    HOOKED.load(Ordering::Relaxed)
}

/// Reads a `T` of title memory at `at` (any title address); None if it is
/// not readable.
fn read<T: Copy + Default>(at: u64) -> Option<T> {
    if at == 0 {
        return None;
    }
    let mut v = T::default();
    // SAFETY: `v` is plain data of that many bytes.
    let bytes = unsafe { std::slice::from_raw_parts_mut((&raw mut v).cast::<u8>(), size_of::<T>()) };
    crate::host::read_into(at as *const u8, bytes).then_some(v)
}

/// The bytes of an index buffer in the console's packed format (DXGI
/// format 53 in a geometry description), at `ib`, as the builder's
/// triangle loaders read it (`ReloadTriangles.ll`, `LoadTriangles.ll`): a
/// 12-byte header whose first dword's low 17 bits count 16-byte block
/// records after it, then a dword per triangle (the second header dword
/// counts them), then 16-bit indices, which a block record places at up
/// to 2 × 0x1FFFF bytes and a triangle's dword up to 254 bytes further.
/// The end is taken from the block records a triangle can name: 2,048 of
/// them, by the 11 bits its dword has for one, however many the header
/// counts; 0 if the header cannot be read. What a decode reads past these
/// bytes is zeros (`crate::rt` `DECODE`). The bytes are read from the system
/// copy of a piece's address.
pub(crate) fn packed_indices(ib: u64) -> u64 {
    // A piece's address is not memory: its system copy is read
    // (`crate::pieces`).
    let ib = crate::pieces::readable(ib, 12, crate::pieces::Reader::PackedIndices);
    let (Some(d0), Some(d1)) = (read::<u32>(ib), read::<u32>(ib + 4)) else {
        return 0;
    };
    let blocks = u64::from(d0 & 0x1FFFF);
    if blocks > NAMED_BLOCKS {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::warn!(blocks, "ray tracing: a packed index buffer has more blocks than a triangle can name"));
    }
    let mut records = vec![0u8; (blocks.min(NAMED_BLOCKS) * 16) as usize];
    let read = crate::host::read_into((ib + 12) as *const u8, &mut records);
    packed_len(d0, d1, read.then_some(&records))
}

/// [`packed_indices`], read in place (`crate::buildreads`), the usual way where that fails or where the processor's bytes
/// may not be the buffer's.
fn packed_indices_in_place(ib: u64) -> u64 {
    thread_local! {
        static RECORDS: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let at = crate::pieces::readable(ib, 12, crate::pieces::Reader::PackedIndices);
    let mut head = [0u32; 2];
    if crate::regions::touches_taken(at as usize, 12) || !crate::buildreads::in_place(at, &mut head) {
        return packed_indices(ib);
    }
    let blocks = u64::from(head[0] & 0x1FFFF);
    if blocks > NAMED_BLOCKS {
        return packed_indices(ib);
    }
    RECORDS.with_borrow_mut(|records| {
        let len = (blocks * 16) as usize;
        if records.len() < len {
            records.resize(len, 0);
        }
        let records = &mut records[..len];
        if crate::regions::touches_taken((at + 12) as usize, len) || !crate::buildreads::in_place(at + 12, records) {
            return packed_indices(ib);
        }
        packed_len(head[0], head[1], Some(records))
    })
}

/// The block records a triangle's dword can name (bits 31:21).
const NAMED_BLOCKS: u64 = 1 << 11;

/// [`packed_indices`] of a buffer with header dwords `d0` and `d1` and the block records `records` (`None`: not read,
/// the furthest a record can name).
fn packed_len(d0: u32, d1: u32, records: Option<&[u8]>) -> u64 {
    let triangles = 12 + 16 * u64::from(d0 & 0x1FFFF);
    let indices = triangles + 4 * u64::from(d1);
    let mut furthest = 0u64;
    if let Some(records) = records {
        for r in records.chunks_exact(16) {
            let x = u32::from_le_bytes([r[0], r[1], r[2], r[3]]);
            let y = u32::from_le_bytes([r[4], r[5], r[6], r[7]]);
            furthest = furthest.max(u64::from(((x << 2) & 0x1_0000) | (y & 0xFFFF)));
        }
    } else {
        furthest = 0x1FFFF;
    }
    indices + 2 * furthest + 256 + 4
}

/// The address a view of a ray-tracing structure names, for a shader that takes it as
/// numbers (`draw.rs` `host_word`) or for the host structure mapped there (`crate::rt`): a
/// shader resource view of dimension
/// `D3D12_SRV_DIMENSION_RAYTRACING_ACCELERATION_STRUCTURE` (11), no resource, its `Location`
/// in the description's dwords 4 and 5. The title builds its own structures when
/// the translator implements the node tests, so that path needs no builder hook.
pub(crate) fn structure_view(view: &crate::descriptor::View) -> Option<u64> {
    if !hooked() && !larp_shader::emit::lowered_walks() {
        return None;
    }
    let crate::descriptor::View::Shader(_, Some(d)) = view else {
        return None;
    };
    if d[1] != 11 {
        return None;
    }
    let at = u64::from(d[4]) | u64::from(d[5]) << 32;
    (at != 0).then_some(at)
}

/// In place of `XboxBvhBuilder::GetRaytracingAccelerationStructurePrebuildInfo(inputs,
/// stream, info)`: `info` (result, scratch and update scratch sizes, 24 bytes) is the host's
/// answer for the D3D12 inputs at `inputs` (`crate::rt`), or without host ray tracing the
/// DLL's own.
pub extern "system" fn prebuild(this: usize, inputs: *const u8, stream: *const u8, info: *mut u8) {
    let _zone = larp_tracy::zone!("ray tracing: the title asks a structure's sizes");
    match crate::rt::prebuild(inputs as u64, stream as u64) {
        Some(sizes) if !info.is_null() => {
            // SAFETY: the title's out-parameter, 24 bytes it gave for the answer.
            unsafe { info.cast::<[u64; 3]>().write_unaligned(sizes) };
        }
        Some(_) => {}
        None => {
            // SAFETY: the DLL's function as the title's import was bound (set before any call
            // reaches this hook), called as the title calls it.
            let console: extern "system" fn(usize, *const u8, *const u8, *mut u8) =
                unsafe { std::mem::transmute(CONSOLE_PREBUILD.load(Ordering::Acquire)) };
            console(this, inputs, stream, info);
        }
    }
}

/// In place of `XboxBvhBuilder::BuildRaytracingAccelerationStructureBatched2X(
/// list, count, descs)`: the host structures alone.
pub extern "system" fn build(_this: usize, list: usize, count: u32, descs: *const u8) {
    let _zone = larp_tracy::zone!("ray tracing: the title builds structures");
    crate::rt::built(list, count, descs);
}

/// In place of `XboxBvhBuilder::RehydrateRaytracingAccelerationStructureBatched2X(
/// list, count, descs, cpu addresses of the sources)`: the host structures alone. The DLL's
/// call is an HRESULT (E_INVALIDARG for a source that is not dehydrated); the host
/// build does not read the source, and answers S_OK.
pub extern "system" fn rehydrate(_this: usize, list: usize, count: u32, descs: *const u8, cpu: *const u64) -> i32 {
    let _zone = larp_tracy::zone!("ray tracing: the title rehydrates structures");
    crate::rt::rehydrated(list, count, descs, cpu);
    0
}

/// In place of `XboxBvhBuilder::CopyRaytracingAccelerationStructure(list, destination,
/// source, mode)` (the title compacts with it): the host structures alone (a compaction
/// compacts the host's).
pub extern "system" fn copy(_this: usize, list: usize, dest: u64, source: u64, mode: u32) {
    let _zone = larp_tracy::zone!("ray tracing: the title copies a structure");
    crate::rt::copied(list, dest, source, mode);
}

/// In place of `xmem_alloc_wc_256_or_break(size)`: a block of structure memory of `size`
/// bytes, a host buffer's card address (`crate::rt::block`); the title's own function (`title`)
/// makes it without host ray tracing, or where no buffer could be made.
///
/// Where the title's own builder runs, the title's block, and the memory behind it the card's
/// (`crate::trees`).
pub fn structure_block(size: u64, title: impl FnOnce(u64) -> u64) -> u64 {
    if larp_shader::emit::lowered_walks() {
        let at = title(size);
        crate::trees::block(at, size);
        return at;
    }
    crate::rt::block(size, title)
}

/// In place of `xmem_free_bvh(memory)`: the title gives back the structure memory at `at`
/// (`crate::rt::freed`). True: the title's own function is to run as well (a range its arena
/// handed out goes back to the arena; memory the layer did not make goes where the title sends
/// it).
pub fn structure_freed(at: u64) -> bool {
    if larp_shader::emit::lowered_walks() {
        crate::trees::freed(at);
        return true;
    }
    crate::rt::freed(at)
}

/// The hooks are in place (`apps/larp` detoured the two memory functions, then wrote the
/// title's imports); `console_prebuild` is what the prebuild's import was bound to, called when
/// the host has no ray tracing. Before this, the detoured memory functions run as they were.
pub fn now_hooked(console_prebuild: usize) {
    CONSOLE_PREBUILD.store(console_prebuild, Ordering::Release);
    HOOKED.store(true, Ordering::Release);
    tracing::info!(
        "ray-tracing structure builder: the title's calls into it are hooked (prebuild, build, rehydrate, copy), \
         and its structure memory's two functions (a block, a free); the host answers them while it has ray tracing"
    );
}

/// The builder's own build, rehydrate and copy, as the title's imports were bound ([`own_build`],
/// [`own_rehydrate`], [`own_copy`]).
static OWN: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

/// The three imports go through the functions below, which call these: set before the title runs.
pub fn own_builder(prebuild: usize, build: usize, rehydrate: usize, copy: usize) {
    CONSOLE_PREBUILD.store(prebuild, Ordering::Release);
    for (slot, at) in OWN.iter().zip([build, rehydrate, copy]) {
        slot.store(at, Ordering::Release);
    }
}

/// `D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PERFORM_UPDATE`.
const UPDATE: u32 = 0x20;

/// The word of a build's description that has the address of its scratch memory.
const SCRATCH: usize = 5;

/// `LARP_TREE_ORDER` (on; 0: not): a new structure's scratch memory is reached by address and through root views as one.
///
/// The builder keeps the box of its parts' centres there. The programs that take the parts in widen it by
/// address; the one that gives each part its place on a curve through that box reads it through a root view. The
/// directory of title memory by address does not show memory that only the card has, so what was gathered was lost, the
/// box was empty, every part had the same place, and the tree was cut by the parts' numbers: of a scene of
/// 4,909 things a ray opened some 150 boxes above the meshes, where a tree by place has it open 15 to 20.
fn centres_met() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("LARP_TREE_ORDER").is_ok_and(|v| v.trim() == "0"))
}

/// The descriptions of a call as the builder is given them, `W` eight-byte words each: the title's,
/// with the addresses of the triangles its programs read by address stood in for
/// (`crate::memory::stand_in`). Those are the programs of an update and of an unpacking; a new
/// structure's get their buffers as root views, all but the geometry's matrix ([`by_address`]). And a new
/// structure's scratch memory ([`scratch`]), and a scene's list of parts ([`parts`]).
/// The builder copies the descriptions within the call.
struct Given<const W: usize> {
    descs: Vec<[u64; W]>,
    /// What `descs` point to.
    _geometries: Vec<Vec<[u64; 7]>>,
}

impl<const W: usize> Given<W> {
    /// `None`: nothing to stand in for, the title's own are passed on. `takes`: by a build's flags.
    /// `scratch`: how many bytes of its scratch memory entry `i` of the call uses, where the programs reach it by address.
    /// `ready`: the title's descriptions where they are read already; `whole`: how the geometries are (`crate::buildreads`).
    fn new(
        list: usize,
        count: u32,
        descs: *const u8,
        ready: Option<Vec<[u64; W]>>,
        whole: bool,
        takes: impl Fn(u32) -> bool,
        scratch: &[u64],
    ) -> Option<Given<W>> {
        let mut out = match ready {
            Some(ready) => ready,
            None => word_by_word(descs as u64, u64::from(count))?,
        };
        let mut geometries = Vec::new();
        let mut changed = false;
        for (d, &len) in out.iter_mut().zip(scratch).filter(|(_, len)| **len != 0) {
            let at = d[SCRATCH];
            match crate::list::with_recording(list as crate::object::This, |l, _| crate::memory::stand_in_with_views(l, at, len)) {
                Some(Ok(stand)) => (d[SCRATCH], changed) = (stand, true),
                other => {
                    let why = other.map_or("no list", |r| r.err().unwrap_or_default());
                    static SAID: AtomicUsize = AtomicUsize::new(0);
                    if SAID.fetch_add(1, Ordering::Relaxed) < 40 {
                        tracing::warn!(why, len, at = format_args!("{at:#x}"), "the title's ray structures: a new one is built in the order of its parts' numbers, not by their places");
                    }
                }
            }
        }
        for d in out.iter_mut().filter(|_| parts_met()) {
            let Some((at, len)) = parts(d) else { continue };
            // The copy its views bind where one holds it all, else what holds it all.
            let got = crate::list::with_recording(list as crate::object::This, |l, _| {
                let views = crate::memory::stand_in_with_views(l, at, len);
                static SEEN: [std::sync::Once; 2] = [const { std::sync::Once::new() }; 2];
                SEEN[usize::from(views.is_err())].call_once(|| {
                    tracing::info!(
                        len, at = format_args!("{at:#x}"), views = views.as_ref().err().copied().unwrap_or("one copy, taken"),
                        "the title's ray structures: a scene's list of parts, first of its kind (not one copy: the one that holds it all is asked for)"
                    );
                });
                views.or_else(|_| crate::memory::stand_in(l, at, len))
            });
            crate::trees::stood(matches!(got, Some(Ok(_))));
            match got {
                Some(Ok(stand)) => (d[PARTS], changed) = (stand, true),
                other => {
                    let why = other.map_or("no list", |r| r.err().unwrap_or_default());
                    static SAID: AtomicUsize = AtomicUsize::new(0);
                    if SAID.fetch_add(1, Ordering::Relaxed) < 40 {
                        tracing::warn!(why, len, at = format_args!("{at:#x}"), "the title's ray structures: the builder reads a scene's list of parts by page");
                    }
                }
            }
        }
        for d in &mut out {
            // Destination; type and flags; count and layout; the geometries.
            let (bottom, flags, n, plain) = (d[1] as u32 == 1, (d[1] >> 32) as u32, d[2] as u32, d[2] >> 32 == 0);
            if !bottom || !plain || n == 0 || n > 1 << 16 {
                continue;
            }
            let all_words = takes(flags);
            if !all_words && !matrices_met() {
                continue;
            }
            let at_once = whole.then(|| crate::buildreads::records::<7>(d[3], n as usize)).flatten();
            let Some(mut all) = at_once.or_else(|| word_by_word(d[3], u64::from(n))) else { continue };
            // (Whole: each geometry's ranges found once, and before the list is held.)
            let found: Option<Vec<_>> = whole.then(|| all.iter().map(|g| by_address(g, all_words, true)).collect());
            let any = match &found {
                Some(found) => found.iter().flatten().any(Option::is_some),
                None => all.iter().any(|g| by_address(g, all_words, false).iter().any(Option::is_some)),
            };
            if !any {
                continue;
            }
            let stood = crate::list::with_recording(list as crate::object::This, |l, _| {
                for (i, g) in all.iter_mut().enumerate() {
                    let ranges = found.as_ref().map_or_else(|| by_address(g, all_words, false), |found| found[i]);
                    stand_in(l, g, ranges);
                }
            });
            if stood.is_some() {
                d[3] = all.as_ptr() as u64;
                geometries.push(all);
            }
        }
        (changed || !geometries.is_empty()).then_some(Given { descs: out, _geometries: geometries })
    }
}

/// `n` records of `W` words from `at` on; none if one of them cannot be read.
fn word_by_word<const W: usize>(at: u64, n: u64) -> Option<Vec<[u64; W]>> {
    let mut out = Vec::with_capacity(n.min(4096) as usize);
    for i in 0..n {
        let mut d = [0u64; W];
        for (k, word) in d.iter_mut().enumerate() {
            *word = read::<u64>(at + (i * W as u64 + k as u64) * 8)?;
        }
        out.push(d);
    }
    Some(out)
}

/// The word of a build's description that has the address of a scene's list of parts, or of the geometries.
const PARTS: usize = 3;

/// `LARP_TREE_PARTS` (on; 0: not): the builder reads a scene's list of parts from the buffer that holds it.
///
/// It reads the list by address, and the directory of title memory by address shows one copy a page of 64 KiB, which
/// need not be that buffer's where the page has others too. The list of far things begins within such a page: from its
/// start to the page's end the builder read what else had lain there, 196 to 568 of some 1,370 things, so those were not in
/// the scene. Read as parts, some of that was 1e17 to 5e34 long, all centres then had one place on the builder's
/// curve, and a ray opened some 75 boxes of that tree and not 10 to 15.
fn parts_met() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("LARP_TREE_PARTS").is_ok_and(|v| v.trim() == "0"))
}

/// Where the parts of a scene lie in title memory, and their bytes: of a description whose parts lie one behind the
/// other (not behind pointers), 64 bytes each.
fn parts(d: &[u64]) -> Option<(u64, u64)> {
    let (top, n, plain) = (d[1] as u32 == 0, u64::from(d[2] as u32), d[2] >> 32 == 0);
    (top && plain && n != 0 && n <= 1 << 20 && d[PARTS] != 0).then_some((d[PARTS], n * 64))
}

/// The ranges of title memory a geometry description's triangles are read from: which of its words
/// has the address, how far before that the range begins, and its bytes.
///
/// Of boxes instead of triangles (24 bytes each, `g[3]` apart): in the vertices' place. Only an update reads them by address.
/// `whole`: how the head of a packed index buffer is read (`crate::buildreads`).
fn ranges(g: &[u64; 7], whole: bool) -> [Option<(usize, u64, u64)>; 3] {
    if g[0] as u32 != 0 {
        let boxes = g[0] as u32 == 1 && g[2] != 0 && (1..=1 << 24).contains(&g[1]) && g[3] < 1 << 16;
        return [None, None, boxes.then(|| (2, 0, (g[1] - 1) * g[3] + 24))];
    }
    let (index_format, vertex_format) = (g[2] as u32, (g[2] >> 32) as u32);
    let (indices, vertices) = (g[3] & 0xFFFF_FFFF, g[3] >> 32);
    let index = match index_format {
        57 => indices * 2,
        42 => indices * 4,
        53 if whole => packed_indices_in_place(g[4]),
        53 => packed_indices(g[4]),
        _ => 0,
    };
    let before = if vertex_format == 16 { crate::rt::HEADER } else { 0 };
    let vertex = if vertices == 0 { 0 } else { before + (vertices - 1) * (g[6] & 0x7FFF) + crate::rt::vertex_bytes(vertex_format) };
    let of = |word: usize, before: u64, len: u64| (g[word] > before && len != 0).then_some((word, before, len));
    [of(1, 0, 48), of(4, 0, index), of(5, before, vertex)]
}

/// `LARP_TREE_MATRIX` (on; 0: not): a new structure's programs reach a geometry's matrix as an update's do.
fn matrices_met() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("LARP_TREE_MATRIX").is_ok_and(|v| v.trim() == "0"))
}

/// Of [`ranges`], those the programs read by address: `all` of an update's and an unpacking's, a new structure's matrix
/// alone.
///
/// The matrix lies in a small buffer that shares its 64 KiB with others, and the directory of title memory by address
/// shows one copy a page, which need not be that buffer's: the programs read what else had lain there. Of leaf cards of two
/// crossed halves the second, the one with a matrix, came out 1e13 to 1e30 long, 45 to 50 of 56 such structures at some frame
/// resets and none at others. Where that reached the scene's tree (193 of 3,801 parts), it stretched the box of all centres,
/// in which nearly every part then had the same place on the builder's curve: a ray opened 242 boxes of that tree and
/// not 20, until a reset had the cards built again.
fn by_address(g: &[u64; 7], all: bool, whole: bool) -> [Option<(usize, u64, u64)>; 3] {
    if whole && !all {
        // (The others are not looked for: a packed index buffer's bytes are found by reading its head.)
        return [(g[0] as u32 == 0 && g[1] != 0).then_some((1, 0, 48)), None, None];
    }
    let [matrix, index, vertex] = ranges(g, whole);
    if all { [matrix, index, vertex] } else { [matrix, None, None] }
}

/// `ranges`: of [`by_address`].
fn stand_in(list: &crate::host::HostList, g: &mut [u64; 7], ranges: [Option<(usize, u64, u64)>; 3]) {
    for (word, before, len) in ranges.into_iter().flatten() {
        let at = g[word] - before;
        let got = crate::memory::stand_in(list, at, len);
        crate::trees::stood(got.is_ok());
        match got {
            Ok(stand) => g[word] = stand + before,
            Err(why) => {
                static SAID: AtomicUsize = AtomicUsize::new(0);
                if SAID.fetch_add(1, Ordering::Relaxed) < 40 {
                    let what = ["", "transform", "boxes", "", "indices", "vertices", ""][word];
                    tracing::warn!(
                        what, why, len,
                        at = format_args!("{at:#x}"),
                        formats = format_args!("{}/{}", g[2] as u32, g[2] >> 32),
                        "the title's ray structures: the builder reads this by page"
                    );
                }
            }
        }
    }
}

/// The title has its own builder build structures: counted, as the title asked. Where it asks for
/// a new one's size, what the builder says is the most such a one takes is noted
/// (`crate::trees::size_asked`).
pub extern "system" fn own_build(this: usize, list: usize, count: u32, descs: *const u8) {
    /// Bytes of one entry of the call's array.
    const ENTRY: u64 = 80;
    crate::trees::builds(count);
    let (mut call, frame, whole) = (crate::buildreads::Call::begin(), crate::frame::current(), crate::buildreads::whole());
    let ready = (whole && count <= 4096).then(|| crate::buildreads::records::<10>(descs as u64, count as usize)).flatten();
    // The arena's size entry, looked up once for the call.
    let arena = std::cell::Cell::new(None);
    let size_of = |at: u64| {
        if whole && arena.get().is_none() {
            arena.set(arena_entry(SIZE_ENTRY));
        }
        if whole { arena.get().map_or(0, |found| handed_out_by(found, at)) } else { handed_out(at) }
    };
    let mut news = 0;
    let mut scratch = vec![0; count.min(4096) as usize];
    for (i, (entry, scratch)) in (0..).map(|i| descs as u64 + i * ENTRY).zip(&mut scratch).enumerate() {
        let words = ready.as_ref().map(|all| &all[i]);
        let word_at = |k: usize| words.map_or_else(|| read::<u64>(entry + 8 * k as u64), |w| Some(w[k]));
        let slots = words.map_or_else(|| crate::rt::post_asks(entry), |w| crate::rt::post_asks_at(w[6] as u32, w[7], true));
        // Type and flags; the scratch memory.
        let flags = words.map_or_else(|| read::<u32>(entry + 12), |w| Some((w[1] >> 32) as u32));
        let new = flags.is_some_and(|flags| flags & UPDATE == 0);
        news += u64::from(new);
        // Its memory, and its scratch memory where that is the arena's too.
        for (word, at) in [0, SCRATCH].into_iter().filter_map(|word| Some((word, word_at(word)?))) {
            if at != 0 && (word == 0 || new) {
                crate::trees::taken(at, new, size_of);
            }
        }
        let centres = new && centres_met() && word_at(SCRATCH).is_some_and(|at| at != 0);
        if slots.is_empty() && !centres {
            continue;
        }
        let mut info = [0u64; 3];
        // SAFETY: the DLL's function as the title's import was bound, with the inputs the title
        // passes to the build and no stream description, as the title asks it.
        unsafe {
            let sizes: extern "system" fn(usize, *const u8, *const u8, *mut u8) =
                std::mem::transmute(CONSOLE_PREBUILD.load(Ordering::Acquire));
            sizes(this, (entry + 8) as *const u8, std::ptr::null(), info.as_mut_ptr().cast());
        }
        slots.into_iter().for_each(|slot| crate::trees::size_asked(list, slot, info[0]));
        if centres {
            *scratch = info[1];
        }
    }
    // SAFETY: the DLL's function as the title's import was bound, called as the title calls it.
    let own: extern "system" fn(usize, usize, u32, *const u8) = unsafe { std::mem::transmute(OWN[0].load(Ordering::Acquire)) };
    let given = Given::<10>::new(list, count, descs, ready, whole, |flags| flags & UPDATE != 0, &scratch);
    call.own(|| own(this, list, count, given.as_ref().map_or(descs, |g| g.descs.as_ptr().cast())));
    drop(given);
    call.end(frame, whole, count, news);
}

/// The title has its own builder unpack structures it ships: their bytes go up first, and one
/// already on its way is left out (`crate::trees`).
pub extern "system" fn own_rehydrate(this: usize, list: usize, count: u32, descs: *const u8, cpu: *const u64) -> i32 {
    crate::trees::unpack(list, count, descs, cpu, |count, descs, cpu| {
        // SAFETY: as in `own_build`; the arrays hold `count` of what the title gave.
        let own: extern "system" fn(usize, usize, u32, *const u8, *const u64) -> i32 =
            unsafe { std::mem::transmute(OWN[1].load(Ordering::Acquire)) };
        let whole = crate::buildreads::whole();
        let ready = (whole && count <= 4096).then(|| crate::buildreads::records::<6>(descs as u64, count as usize)).flatten();
        let given = Given::<6>::new(list, count, descs, ready, whole, |_| true, &[]);
        own(this, list, count, given.as_ref().map_or(descs, |g| g.descs.as_ptr().cast()), cpu)
    })
}

/// The title has its own builder copy a structure: counted, as the title asked.
pub extern "system" fn own_copy(this: usize, list: usize, dest: u64, source: u64, mode: u32) {
    crate::trees::copied();
    crate::trees::taken(dest, true, handed_out);
    // SAFETY: as in `own_build`.
    let own: extern "system" fn(usize, usize, u64, u64, u32) = unsafe { std::mem::transmute(OWN[2].load(Ordering::Acquire)) };
    own(this, list, dest, source, mode);
}

/// The title's global that holds its ray-tracing structure arena (`g_mem_bvh_arena_q`, an
/// allocator object or null), in the image (0: not known for this build).
static ARENA: AtomicUsize = AtomicUsize::new(0);

/// The title's allocation-failure counts of structure memory (`g_mem_bvh_alloc_fail_count_q`,
/// two qwords), in the image (0: not known for this build).
static FAILURES: AtomicUsize = AtomicUsize::new(0);

/// The addresses of the title's `g_mem_bvh_arena_q` and `g_mem_bvh_alloc_fail_count_q`.
pub fn arena_at(global: usize, failures: Option<usize>) {
    ARENA.store(global, Ordering::Release);
    FAILURES.store(failures.unwrap_or(0), Ordering::Release);
}

/// The title's arena object and its vtable entry at `slot`; `None` without one (not known for
/// this build, none made yet, or after the device's end).
fn arena_entry(slot: u64) -> Option<(u64, u64)> {
    let global = ARENA.load(Ordering::Acquire) as u64;
    let arena = read::<u64>(global).filter(|&a| a != 0)?;
    let entry = read::<u64>(read::<u64>(arena)? + slot).filter(|&f| f != 0)?;
    Some((arena, entry))
}

/// The size of the range the title's structure arena handed out at `at` (on its 256 bytes), 0
/// for an address it did not hand out or without an arena. By the allocator's own size entry
/// (its vtable's +0x48, (this, address)), which takes a lock of the title's: call it with no
/// lock of the layer held.
pub(crate) fn handed_out(at: u64) -> u64 {
    arena_entry(SIZE_ENTRY).map_or(0, |found| handed_out_by(found, at))
}

/// The size entry's place in the arena's vtable.
const SIZE_ENTRY: u64 = 0x48;

/// [`handed_out`], by the arena and its size entry as [`arena_entry`] found them.
fn handed_out_by((arena, entry): (u64, u64), at: u64) -> u64 {
    // SAFETY: the title's allocator's size entry, called as the title calls it.
    let size: extern "system" fn(u64, u64) -> u64 = unsafe { std::mem::transmute(entry as usize) };
    size(arena, at)
}

/// Whether `at` lies in the title's structure arena's block (its vtable's +0xC0, (this,
/// address), what `xmem_free_bvh` asks); false without an arena. A title lock, as
/// [`handed_out`].
pub(crate) fn in_arena(at: u64) -> bool {
    let Some((arena, entry)) = arena_entry(0xC0) else { return false };
    // SAFETY: the title's allocator's owns entry, called as `xmem_free_bvh` calls it.
    let owns: extern "system" fn(u64, u64) -> u8 = unsafe { std::mem::transmute(entry as usize) };
    owns(arena, at) != 0
}

/// The title's count of failed allocations of structure memory since its start (the larger of
/// its two qwords: `rt_scene_render_update` copies the one into the other at each update and
/// the allocators add to one); `None` where not known for this build.
#[cfg(feature = "diagnostics")]
pub(crate) fn alloc_failures() -> Option<u64> {
    let at = FAILURES.load(Ordering::Acquire) as u64;
    if at == 0 {
        return None;
    }
    Some(read::<u64>(at)?.max(read::<u64>(at + 8)?))
}

/// Binds since the last report of each program that walks structures ([`walker_bound`]).
#[cfg(feature = "diagnostics")]
static WALKS: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());

/// A compute program that reads title memory by address, or traces a host structure, is bound for a dispatch (diagnostics): one of the title's programs with a node
/// test, the only ones that do either (64 of them; [`WALKERS`] names the 13 read so far).
/// Counted by program for the report.
#[cfg(feature = "diagnostics")]
pub(crate) fn walker_bound(hash: &str) {
    let mut w = WALKS.lock().unwrap_or_else(|e| e.into_inner());
    match w.iter_mut().find(|e| e.0 == hash) {
        Some(e) => e.1 += 1,
        None => w.push((hash.to_owned(), 1)),
    }
}

/// The frame line (diagnostics).
#[cfg(feature = "diagnostics")]
pub(crate) fn report(frames: f64) {
    let mut walks = std::mem::take(&mut *WALKS.lock().unwrap_or_else(|e| e.into_inner()));
    if !walks.is_empty() {
        walks.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let text: Vec<String> = walks
            .iter()
            .map(|(hash, n)| {
                let name = WALKERS.iter().find(|w| w.0 == hash).map_or("", |w| w.1);
                format!("{hash} {name} {:.2}", *n as f64 / frames)
            })
            .collect();
        tracing::debug!(
            "  programs that walk structures, binds for a dispatch per frame ({} programs): {}",
            walks.len(),
            text.join(", ")
        );
    }
    crate::memory::report(frames);
}

/// The title's programs that walk structures (`image_bvh*`): larp hash,
/// name.
#[cfg(feature = "diagnostics")]
const WALKERS: [(&str, &str); 13] = [
    ("0873f80dd84a3c5c", "RaytraceShadows_Mixed"),
    ("17829ac71aab4e8d", "RTDistantShadowTraceTemporalUpsample4X32_Tiled"),
    ("32ed072b9f845048", "LaserLightShadowRaytracing"),
    ("3592426e3e9142d8", "Primary_GatherVBuffer_WithFar"),
    ("36f04a4ed0ad1d9b", "GatherAlphaVBuffer_WithFar"),
    ("559d9f0184e15fe3", "TraceShadowRays_Checkerboard"),
    ("6d7fe7745ab9c6d8", "RaytraceVBuffer_RayBinning_ShaderBinning_Mixed_WithFar"),
    ("a1b20bc47e3c9597", "RTDistantShadowTrace32_Tiled"),
    ("afeea48bbb9913ad", "RTDistantShadowTraceLeakPlugTemporalUpsample4X32_Tiled"),
    ("b58eb3ca6ee46427", "IrradianceCache_GatherVBuffer_WithFar"),
    ("e8c962358d862e3f", "RTDistantShadowTraceLeakPlug32_Tiled"),
    ("f22a76fcb967ee59", "ScreenProbes_TraceRays_RayBinning_BVH_Mixed_ShaderBinning_WithFar"),
    ("f607780aa8e502d0", "IrradianceCache_ShadowTrace_WithFar"),
];

/// In the timing run (`LARP_GPU_TIMING`): the card's time of each program that walks
/// structures (diagnostics). `by`: the commands' time by what they ran (`copystat.rs`): count,
/// microseconds, the longest.
#[cfg(feature = "diagnostics")]
pub(crate) fn timing_line(by: &[(String, (u64, u64, u64))], frames: f64) {
    let hash_of = |what: &str| -> Option<String> {
        let at = what.find("[compute ")? + "[compute ".len();
        Some(what[at..].chars().take(16).collect())
    };
    let ms = |us: u64| us as f64 / 1e3 / frames;
    let mut walks: Vec<(&'static str, u64, u64, u64)> = Vec::new();
    for (what, (n, us, longest)) in by {
        let Some(hash) = hash_of(what) else { continue };
        if let Some((_, name)) = WALKERS.iter().find(|(h, _)| *h == hash) {
            match walks.iter_mut().find(|w| w.0 == *name) {
                Some(w) => (w.1, w.2, w.3) = (w.1 + n, w.2 + us, w.3.max(*longest)),
                None => walks.push((name, *n, *us, *longest)),
            }
        }
    }
    walks.sort_by_key(|w| std::cmp::Reverse(w.2));
    let walk_text: Vec<String> = walks
        .iter()
        .map(|(name, n, us, longest)| {
            format!("{name} {:.2} ms in {:.1} (longest {:.2} ms)", ms(*us), *n as f64 / frames, *longest as f64 / 1e3)
        })
        .collect();
    tracing::debug!(
        "  the card's time (timing run), ray tracing: the programs that walk structures {:.1} ms a frame: {}",
        ms(walks.iter().map(|w| w.2).sum()),
        if walk_text.is_empty() { "none".to_owned() } else { walk_text.join(", ") },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bytes reach the furthest index of every block a triangle can name, the last one's too, and only those.
    #[test]
    fn a_packed_buffer_reaches_its_last_nameable_block() {
        let mut records = vec![0u8; NAMED_BLOCKS as usize * 16];
        let last = records.len() - 16;
        records[last..last + 4].copy_from_slice(&(1u32 << 14).to_le_bytes());
        records[last + 4..last + 8].copy_from_slice(&0xFFFFu32.to_le_bytes());
        let start = |blocks: u64, triangles: u64| 12 + 16 * blocks + 4 * triangles;
        // The last index a triangle of that block reads: 127 past the block's base.
        assert!(packed_len(5000, 9000, Some(&records)) >= start(5000, 9000) + 2 * (0x1FFFF + 127) + 2);
        assert_eq!(packed_len(2, 3, Some(&records[..32])), start(2, 3) + 260);
        assert_eq!(packed_len(2, 3, None), start(2, 3) + 2 * 0x1FFFF + 260);
    }

    /// A scene's parts are found where they lie one behind the other; a structure of triangles, a list of pointers and an
    /// empty scene have none.
    #[test]
    fn a_scene_names_the_range_its_parts_are_read_from() {
        let d = |kind: u64, n: u64, layout: u64, at: u64| [0x9000, kind | 4 << 32, n | layout << 32, at, 0, 0x7000, 0, 0, 0, 0];
        assert_eq!(parts(&d(0, 1368, 0, 0x4_B900)), Some((0x4_B900, 0x1_5600)));
        for none in [d(1, 1368, 0, 0x4_B900), d(0, 1368, 1, 0x4_B900), d(0, 0, 0, 0x4_B900), d(0, 5, 0, 0)] {
            assert_eq!(parts(&none), None);
        }
    }

    /// What a geometry's triangles are read from: quantised positions with their header ahead of
    /// them, indices by their format, a transform if it has one; nothing for one without vertices.
    #[test]
    fn a_geometry_names_the_ranges_its_triangles_are_read_from() {
        let g = |index: u64, vertex: u64, indices: u64, vertices: u64, transform: u64| {
            [0, transform, index | vertex << 32, indices | vertices << 32, 0x1000, 0x2000, 0x800C]
        };
        assert_eq!(ranges(&g(57, 6, 30, 10, 0), false), [None, Some((4, 0, 60)), Some((5, 0, 9 * 12 + 12))]);
        assert_eq!(ranges(&g(42, 16, 30, 10, 0x3000), false), [Some((1, 0, 48)), Some((4, 0, 120)), Some((5, 32, 32 + 9 * 12 + 8))]);
        assert_eq!(ranges(&g(0, 6, 0, 0, 0), false), [None; 3]);
        // A new structure's programs read the matrix alone by address.
        assert_eq!(by_address(&g(42, 16, 30, 10, 0x3000), false, false), [Some((1, 0, 48)), None, None]);
        assert_eq!(by_address(&g(42, 16, 30, 10, 0x3000), true, false), ranges(&g(42, 16, 30, 10, 0x3000), false));
        assert_eq!(by_address(&g(57, 6, 30, 10, 0), false, false), [None; 3]);
        let mut boxes = g(57, 6, 30, 10, 0);
        boxes[0] = 1;
        assert_eq!(ranges(&boxes, false), [None; 3]);
        // Boxes: their count, address and stride. A new structure's programs have them as a view.
        let boxes = [1, 10, 0x4000, 32, 0, 0, 0];
        assert_eq!(ranges(&boxes, false), [None, None, Some((2, 0, 9 * 32 + 24))]);
        assert_eq!(by_address(&boxes, false, false), [None; 3]);
    }

    /// A small generator, so that each run has the same numbers.
    fn numbers(seed: u64) -> impl FnMut() -> u64 {
        let mut x = seed;
        move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        }
    }

    /// A packed index buffer with `blocks` records.
    fn packed(blocks: u32, next: &mut impl FnMut() -> u64) -> Vec<u8> {
        let mut bytes: Vec<u8> = [blocks | (next() as u32) << 17, next() as u32 & 0xFFFF, 0].iter().flat_map(|w| w.to_le_bytes()).collect();
        bytes.extend((0..blocks * 2).flat_map(|_| next().to_le_bytes()));
        bytes
    }

    /// Read in place, a packed index buffer has the same bytes as read through the system: whole, cut off in its head, cut
    /// off in its records, with none, with more than a triangle can name, and at no address.
    #[test]
    fn a_packed_buffer_has_the_same_bytes_read_in_place() {
        let mut next = numbers(0x9E37_79B9_7F4A_7C15);
        for blocks in [0, 1, 2, 7, 64, 700, 2047, 2048, 2049, 3000] {
            let bytes = packed(blocks, &mut next);
            for there in [bytes.len(), bytes.len().saturating_sub(4).max(4), 12, 8, 4] {
                let at = crate::buildreads::before_a_gap(&bytes, there);
                assert_eq!(packed_indices_in_place(at), packed_indices(at), "{blocks} blocks, {there} bytes there");
            }
        }
        assert_eq!(packed_indices_in_place(0), 0);
    }

    /// The builder is given the same either way: descriptions, geometries, their ranges and the sizes asked for.
    #[test]
    fn a_call_is_read_the_same_whole_and_word_by_word() {
        let mut next = numbers(0xD1B5_4A32_D192_ED03);
        let bytes = |words: &[u64]| words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
        for round in 0..200 {
            let n = 1 + (next() % 48) as usize;
            let mut geometries = Vec::new();
            for _ in 0..n {
                let index = [57, 42, 53, 0][(next() % 4) as usize];
                let at = if index == 53 {
                    let buffer = packed((next() % 40) as u32, &mut next);
                    crate::buildreads::before_a_gap(&buffer, buffer.len())
                } else {
                    0x7000_0000 + next() % 0x1_0000
                };
                let vertex = [6, 16, 10][(next() % 3) as usize];
                let matrix = if next() % 3 == 0 { 0x6000_0000 } else { 0 };
                let kind = u64::from(next() % 9 == 0);
                geometries.extend([kind, matrix, index | vertex << 32, next() % 3000 | (next() % 900) << 32, at, 0x5000_0000, 12]);
            }
            // Every tenth list ends in memory that is not there.
            let all = bytes(&geometries);
            let at = crate::buildreads::before_a_gap(&all, all.len() - if round % 10 == 9 { 8 } else { 0 });
            let by_word = word_by_word::<7>(at, n as u64);
            let whole = crate::buildreads::records::<7>(at, n).or_else(|| word_by_word::<7>(at, n as u64));
            assert_eq!(whole, by_word);
            assert_eq!(by_word.is_none(), round % 10 == 9);
            for (g, all) in by_word.iter().flatten().flat_map(|g| [(g, false), (g, true)]) {
                assert_eq!(by_address(g, all, true), by_address(g, all, false));
            }
            let asks: Vec<u64> = (0..n as u64).flat_map(|i| [i * 8, 0]).collect();
            let list = bytes(&asks);
            let list = crate::buildreads::before_a_gap(&list, list.len() - if round % 10 == 9 { 4 } else { 0 });
            assert_eq!(crate::rt::post_asks_at(n as u32, list, true), crate::rt::post_asks_at(n as u32, list, false));
        }
        assert!(crate::rt::post_asks_at(3, 0, true).is_empty());
    }

    /// How long both ways take for a frame like a camera cut's: 80 updates and 100 new structures of 8 geometries.
    #[test]
    #[ignore = "a measurement: says two times"]
    fn time_of_a_frames_reads() {
        let mut next = numbers(3);
        let buffer = packed(60, &mut next);
        let ib = crate::buildreads::before_a_gap(&buffer, buffer.len());
        let geometries: Vec<[u64; 7]> = vec![[0, 0, 53 | 16 << 32, 3000 | 900 << 32, ib, 0x5000_0000, 8]; 8];
        let descs = [[1u64, 1 | 4 << 32, 8, geometries.as_ptr() as u64, 0, 0x8000, 0, 0, 0, 0]; 16];
        for whole in [false, true, false, true] {
            let from = std::time::Instant::now();
            let mut found = 0;
            for i in 0..180 * 100 {
                let d = if whole && i % 16 != 0 {
                    descs[0]
                } else if whole {
                    crate::buildreads::records::<10>(descs.as_ptr() as u64, 16).unwrap()[0]
                } else {
                    word_by_word::<10>(descs.as_ptr() as u64, 1).unwrap()[0]
                };
                let g = if whole { crate::buildreads::records::<7>(d[3], 8) } else { word_by_word::<7>(d[3], 8) }.unwrap();
                let update = i % 180 < 80;
                found += g.iter().flat_map(|g| by_address(g, update, whole)).flatten().count();
            }
            println!("whole {whole}: {:.3} ms a frame ({found} ranges)", from.elapsed().as_secs_f64() * 10.0);
        }
    }
}
