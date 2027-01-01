//! The title's programs as SPIR-V (`LGX_SPIRV`): our translator makes them ([`super::door`]), and the driver compiles them.
//! Their descriptors are the title's own, taken in place from the heap view ([`lgx_vk::mem::HeapView`]) through a descriptor
//! buffer ([`lgx_vk::route`]); their user data is push data.
//!
//! Push words: the vertex program's (or compute's) user words from 0, the pixel program's copy from [`PIXEL_WORDS`]. A vertex
//! program's words 0 and 1 are the address of its vertex buffer table ([`VertexTable`]), as on the console. A mesh program runs
//! as a compute program ([`Half`]); what draws its records has their address in words 0 and 1.
//!
//! What the layer adds to the heaps lies in the view's own part, at fixed places, so a program's SPIR-V, and with it
//! the driver's cache of it, is the same in every run: a null resource at slot 0, samplers from [`SAMPLERS`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use ash::vk;
use lgx_vk::mem::OWN;
use lgx_vk::pipeline::{GraphicsState, Pipeline};
use lgx_vk::spirv::{Module, SAMPLER_SLOT};

use super::{door, key::Hash, translations};
use crate::host::Host;

pub const SPIRV: &str = "LGX_SPIRV";

/// Push words of every stage.
pub const WORDS: usize = 64;
/// Push word of the pixel program's user word 0.
pub const PIXEL_WORDS: usize = 32;
/// Push words of a mesh program that runs as a compute program ([`Half`]), where a graphics pipeline has the pixel
/// program's: the address of its stream, and of the word with the number of its first group there.
pub const STREAM_ADDRESS: usize = PIXEL_WORDS;
pub const STREAM_BASE: usize = STREAM_ADDRESS + 3;

/// Vertex buffer slots of the console.
const VERTEX_SLOTS: usize = 32;
/// A vertex program's table: the descriptor of every vertex buffer, then their sizes in bytes.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VertexTable {
    pub sharps: [[u32; 4]; VERTEX_SLOTS],
    pub bytes: [u32; VERTEX_SLOTS],
}

/// Whether programs take this route (read once).
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(SPIRV))
}

/// Cheaper forms of the title's own light ([`larp_shader::emit::Cheaper`]): the light of the screen's probes for every second
/// pixel, the thousandths of the distance walked by which each step of the fog's march is longer, and the rays of soft light
/// without their walk through the far scenery.
pub const CHEAPER: [&str; 3] = ["LGX_GATHER_HALF", "LGX_FOG_STEPS", "LGX_NEAR_RAYS"];

pub(super) fn cheaper() -> larp_shader::emit::Cheaper {
    static ON: OnceLock<larp_shader::emit::Cheaper> = OnceLock::new();
    *ON.get_or_init(|| larp_shader::emit::Cheaper {
        gather_half: larp_core::switch::on(CHEAPER[0]),
        fog_steps: std::env::var(CHEAPER[1]).ok().and_then(|v| v.trim().parse().ok()).map_or(0, |v: u32| v.min(500)),
        near_rays: larp_core::switch::on(CHEAPER[2]),
    })
}

/// Bytes of the view's own part before its samplers.
const SAMPLERS: u64 = 0x1000;
/// The first sampler there: the one for samplers a program puts together itself.
const PLAIN: u32 = (SAMPLERS / SAMPLER_SLOT) as u32;
/// Samplers of constant words, after it.
const LITERALS: u32 = ((OWN - SAMPLERS) / SAMPLER_SLOT) as u32 - 1;

/// The console's words of the plain sampler: linear, wrapping, every level.
const PLAIN_WORDS: [u32; 4] = [0, 0xFFF << 12, 0x0150_0000 | 2 << 26, 0];

// (`Target::first_sampler` of the translator.)
const _: () = assert!(OWN == 1 << 20 && PLAIN + 1 == larp_shader::vulkan::Target::RX_5000.first_sampler);

/// The slot of the sampler `words` (console form), written there at its first use. The place comes from the words, so
/// it does not depend on the order programs are made in, but where two samplers meet.
pub(super) fn literal(host: &Host, words: [u32; 4]) -> Option<u32> {
    static TAKEN: Mutex<Option<HashMap<u32, [u32; 4]>>> = Mutex::new(None);
    let view = host.memory.heap()?;
    // (Only RDNA4 lays a sampler's words out in another way than the console: no such card comes here, `door::target_of`.)
    let put = |slot: u32, w: [u32; 4]| view.put(u64::from(slot) * SAMPLER_SLOT, &crate::desc::create::bytes(w));
    let mut taken = TAKEN.lock().unwrap_or_else(|e| e.into_inner());
    let taken = taken.get_or_insert_with(|| {
        put(PLAIN, PLAIN_WORDS);
        HashMap::new()
    });
    let hash = blake3::hash(&crate::desc::create::bytes(words));
    let start = u32::from_le_bytes(hash.as_bytes()[..4].try_into().ok()?) % LITERALS;
    for k in 0..LITERALS {
        let slot = PLAIN + 1 + (start + k) % LITERALS;
        match taken.get(&slot) {
            Some(w) if *w == words => return Some(slot),
            Some(_) => {}
            None => {
                put(slot, words);
                taken.insert(slot, words);
                return Some(slot);
            }
        }
    }
    None
}

/// The ray-tracing structure with nothing in it, in a page (64 KiB) of its own in front of the format table.
const TREE_VA: u64 = lgx_isa::frame::FORMAT_TABLE_VA - 0x1_0000;
/// Its head, the only part of it read: the console's version at +0, no root at +0x30. A program's walk ends at a root
/// that is no node (CS_Primary_GatherVBuffer _WithFar at 0xe6c), so its rays hit nothing.
const NO_TREE: [u32; 16] = [6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, u32::MAX, 0, 0, 0x007F_7F7F];
/// A page (64 KiB) in front of the page of zeros that nothing reads: where programs' stores go that lead out of the
/// title's memory.
const SINK_VA: u64 = lgx_isa::frame::ZERO_PAGE_VA - 0x1_0000;
/// In front of that: a word for each program, where a loop that spent its budget is written down.
const TOLD_VA: u64 = SINK_VA - 0x1_0000;
/// In front of that: the marks of the program `LGX_MARKS` names ([`lgx_vk::marks`]).
const MARKS_VA: u64 = TOLD_VA - lgx_vk::marks::BYTES;
/// Set once those pages are there.
static PLACED: OnceLock<()> = OnceLock::new();

/// Puts the layer's pages that programs read and write in their places.
pub fn place_pages(memory: &lgx_vk::mem::TitleMemory) -> lgx_vk::Result<()> {
    lgx_vk::desc::FormatTable::place_ram(memory, TREE_VA, 0x1_0000)?;
    lgx_vk::desc::FormatTable::place_ram(memory, TOLD_VA, 0x2_0000)?;
    if !marked().is_empty() {
        lgx_vk::desc::FormatTable::place_ram(memory, MARKS_VA, lgx_vk::marks::BYTES)?;
        // SAFETY: just committed.
        unsafe { std::ptr::write_bytes(MARKS_VA as *mut u8, 0xFF, lgx_vk::marks::BYTES as usize) };
    }
    // SAFETY: just committed.
    unsafe { (TREE_VA as *mut [u32; 16]).write_volatile(NO_TREE) };
    _ = PLACED.set(());
    Ok(())
}

/// The address and bytes of the ray-tracing structure with nothing in it, once [`place_pages`] has put it there.
pub fn no_tree() -> Option<(u64, u64)> {
    PLACED.get().map(|()| (TREE_VA, size_of_val(&NO_TREE) as u64))
}

/// Passes an invocation may make through a loop of its program and the loops inside that one (a loop with none inside has
/// fewer: 128 in a pixel program, 256 in a vertex or mesh program, 4,096 in a compute program); a program that spends them
/// leaves the loop with what it has, and is named in the log, but for pixel programs without early tests: those are
/// ended too, and not named. Unset or 0: no budget. For finding loops that never end: the card is not lost, and one run
/// names all of them.
pub const LOOP_LIMIT: &str = "LGX_LOOP_LIMIT";

pub(super) fn budget() -> Option<u32> {
    static LIMIT: OnceLock<Option<u32>> = OnceLock::new();
    *LIMIT.get_or_init(|| {
        let limit = std::env::var(LOOP_LIMIT).ok()?.trim().parse().ok().filter(|&n| n > 0);
        tracing::info!(?limit, "lgx: passes a program may make through its loops");
        limit
    })
}

/// The programs with a budget by their word at [`TOLD_VA`]: which, and whether they were named.
static BUDGETS: Mutex<Option<HashMap<u32, (Vec<Hash>, bool)>>> = Mutex::new(None);

/// The word of the program `hash` at [`TOLD_VA`]. It comes from the program alone, whichever are made before it: it is in
/// the program's code, and with another the driver would compile it again. So some programs share a word.
pub(super) fn budget_slot(hash: &Hash) -> u32 {
    let slot = u32::from_le_bytes(hash[..4].try_into().unwrap()) % (0x1_0000 / 4);
    let mut all = BUDGETS.lock().unwrap_or_else(|e| e.into_inner());
    let (programs, _) = all.get_or_insert_default().entry(slot).or_default();
    if !programs.contains(hash) {
        programs.push(*hash);
    }
    slot
}

/// `words` of `container` with the budget, if one is set.
fn budgeted(container: &[u8], words: Vec<u32>) -> Vec<u32> {
    let Some(limit) = budget().filter(|_| PLACED.get().is_some()) else { return words };
    let hash = *blake3::hash(container).as_bytes();
    let slot = budget_slot(&hash);
    translations::note_told(slot, &hash);
    let report = Some(lgx_vk::loops::Report { at: TOLD_VA + 4 * u64::from(slot) });
    match lgx_vk::loops::bound(&words, limit, report) {
        Some(b) => {
            if !b.open.is_empty() {
                tracing::warn!(program = %super::admit::name_of(&hash).unwrap_or_default(), open = ?b.open, loops = b.loops, "lgx: loops its budget does not end");
            }
            b.words
        }
        None => words,
    }
}

/// Names the programs whose loops spent their budget since the last call (all that share the word); how many words.
pub fn spent_budgets() -> usize {
    if budget().is_none() || PLACED.get().is_none() {
        return 0;
    }
    let mut all = BUDGETS.lock().unwrap_or_else(|e| e.into_inner());
    let mut new = 0;
    for (slot, (programs, named)) in all.iter_mut().flatten().filter(|(_, (_, named))| !named) {
        // SAFETY: a word of the page `place_pages` committed; the card writes it.
        let told = unsafe { ((TOLD_VA + 4 * u64::from(*slot)) as *const u32).read_volatile() };
        if told != 0 {
            (*named, new) = (true, new + 1);
            let name = |h: &Hash| super::admit::name_of(h).unwrap_or_else(|| blake3::Hash::from(*h).to_string());
            tracing::error!(program = %programs.iter().map(name).collect::<Vec<_>>().join(" or "), of_loop = told - 1, "lgx: a program's loops spent their budget; without it the card could be lost");
        }
    }
    new
}

/// The compute program that leaves marks of its way ([`lgx_vk::marks`]): the first digits of the shader index's name.
fn marked() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| std::env::var("LGX_MARKS").unwrap_or_default().trim().to_ascii_lowercase())
}

fn is_marked(cs: &[u8]) -> bool {
    !marked().is_empty() && format!("{:032x}", super::admit::index_name(cs)).starts_with(marked())
}

/// The marks as they are now, for a card that stands: into `dir`, and in the log how many invocations are where.
pub fn say_marks(dir: &std::path::Path) {
    use lgx_vk::marks::{BYTES, ENDED, LANES};
    if marked().is_empty() || PLACED.get().is_none() {
        return;
    }
    // SAFETY: placed by `place_pages`; the card may write it, and any word of it will do.
    let words: Vec<u32> = (0..BYTES / 4).map(|k| unsafe { ((MARKS_VA + 4 * k) as *const u32).read_volatile() }).collect();
    let mut at = std::collections::BTreeMap::<u32, (u32, u32)>::new();
    for (k, &w) in words.iter().enumerate().filter(|&(_, &w)| w != ENDED) {
        let (n, group) = at.entry(w).or_insert((0, k as u32 / LANES));
        (*n, *group) = (*n + 1, (*group).min(k as u32 / LANES));
    }
    tracing::error!(program = marked(), "lgx marks: not ended, as place in the module: invocations (first group): {}", at.iter().map(|(w, (n, g))| format!("{w}: {n} ({g})")).collect::<Vec<_>>().join(", "));
    let _ = std::fs::write(dir.join("marks.bin"), words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<_>>());
}

/// Whether `LGX_FRESH` names the compute program `cs`: the shader index's names or their first digits, with commas.
fn fresh(cs: &[u8]) -> bool {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    let names = NAMES.get_or_init(|| std::env::var("LGX_FRESH").unwrap_or_default().split(',').map(|n| n.trim().to_ascii_lowercase()).filter(|n| !n.is_empty()).collect());
    !names.is_empty() && {
        let name = format!("{:032x}", super::admit::index_name(cs));
        names.iter().any(|n| name.starts_with(n.as_str()))
    }
}

/// The title's shadow programs (`CS_ShadowRenderTiled*`), by the shader index's names, in order. The first of them
/// loses the card with the scalar loads the driver makes of its reads; with vector loads it does not. Why is not known. The others are made from the same source.
#[rustfmt::skip]
const SHADOWS: [u128; 18] = [
    0x1908488d11c8cab4c49e5d3fe6c0f294, // Cascades
    0x25ff07bfbae0fcad08b0597e2a00665d, // MiscAlphaPPPC
    0x2704f66fc035483a78fbda3d8e6c790d, // MiscPPPC
    0x284f9cf9cd031df9994e865c62e10e9c, // CascadesAlphaCBPPPC
    0x2ff5a32991e29631e1728cd93e0f4116, // CascadesAlpha
    0x58f743b8e3b698cc18b6417c8f468517, // MiscAlpha
    0x6af9eacdd292de7b773c5ea2e2f2ab16, // MiscCB
    0x79e10a5333bd2b8fac12c159cc4e6cf7, // Misc
    0x7b11948d3d1b6bd352fffd03cf163239, // CascadesPPPC
    0x7d28c5729e8666d0d6a0261807d95eae, // CascadesAlphaCB
    0x882f61832139f27d0d3aa903cb2036f4, // CascadesAlphaPPPC
    0x90982c4762eb85d7553cd29f7f394c83, // MiscHairAlpha
    0x977b38b5715cc477c3001b6616120c67, // MiscCBPPPC
    0xb17ace2601c675a608daea340cf1eacb, // MiscHairPPPC
    0xb7e800e9c4205ad5cf378f379fb7c479, // MiscHairAlphaPPPC
    0xe3b62e5962d057093bbec624a439f9a1, // CascadesCB
    0xf3911b99f513a2f48e3c557ca514cd8b, // CascadesCBPPPC
    0xfd15536af7a144ad281b78e99b9dadd5, // MiscHair
];

/// Programs whose memory reads are volatile, which the driver makes vector loads of where it made scalar ones: names of
/// the shader index or their first digits, with commas. Unset: [`SHADOWS`]. `0`: none.
const BY_VECTOR: &str = "LGX_BY_VECTOR";

/// Whether [`BY_VECTOR`] takes in the compute program `cs`.
pub(super) fn by_vector(cs: &[u8]) -> bool {
    static NAMES: OnceLock<Option<Vec<String>>> = OnceLock::new();
    let names = NAMES.get_or_init(|| {
        let v = std::env::var(BY_VECTOR).ok()?;
        Some(v.split(',').map(|n| n.trim().to_ascii_lowercase()).filter(|n| !n.is_empty() && n != "0").collect())
    });
    match names {
        None => SHADOWS.binary_search(&super::admit::index_name(cs)).is_ok(),
        Some(names) if names.is_empty() => false,
        Some(names) => {
            let name = format!("{:032x}", super::admit::index_name(cs));
            names.iter().any(|n| name.starts_with(n.as_str()))
        }
    }
}

/// Whether `name` is one of [`SHADOWS`].
pub(super) fn is_shadow(name: u128) -> bool {
    SHADOWS.binary_search(&name).is_ok()
}

/// The pipeline of a compute program.
pub fn compute(host: &Host, cs: &[u8]) -> Result<Pipeline, String> {
    if fresh(cs) || is_marked(cs) {
        return lgx_vk::spirv::unkept(|| translated_compute(host, cs));
    }
    let name = super::admit::index_name(cs);
    if super::own::wants(name) {
        return translated_compute(host, cs).inspect(|p| super::own::known(name, p.raw));
    }
    if !super::native::trial() && let Some(p) = super::ours::compute(host, name) {
        return p;
    }
    if let Some(raw) = super::native::in_place(host, name, cs) {
        return Ok(lgx_vk::spirv::of_raw(raw, true));
    }
    translations::made(host, &translations::Wanted::compute(cs), true, || translated_compute(host, cs)).inspect(|p| super::native::beside(host, name, cs, p.raw))
}

/// A module to a file, for a test that sends nothing to the driver: what its maker says then.
#[cfg(test)]
fn written(dir: &str, of: &[u8], what: &str, m: &Module) -> String {
    let name = format!("{dir}/{}_{what}.{}.spv", &blake3::hash(of).to_hex()[..16], if m.wave64 { 64 } else { 32 });
    let bytes: Vec<u8> = m.words.iter().flat_map(|w| w.to_le_bytes()).collect();
    std::fs::write(name, bytes).map_or_else(|e| e.to_string(), |()| "written to files".into())
}

fn translated_compute(host: &Host, cs: &[u8]) -> Result<Pipeline, String> {
    let name = super::admit::index_name(cs);
    let made = door::compute(host, cs)?;
    let mut words = budgeted(cs, made.words);
    if by_vector(cs) {
        let reads = lgx_vk::marks::volatile_reads(&mut words);
        tracing::info!(program = format_args!("{name:032x}"), reads, "lgx: this program reads by vector loads ({BY_VECTOR})");
    }
    if is_marked(cs) {
        let _ = std::fs::create_dir_all("stall");
        let _ = std::fs::write(format!("stall/{name:032x}.spv"), words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<_>>());
        let with = lgx_vk::marks::put(&words, MARKS_VA);
        tracing::warn!(program = format_args!("{name:032x}"), possible = with.is_some(), "lgx marks: this program leaves marks of its way");
        words = with.unwrap_or(words);
    }
    let module = Module { stage: vk::ShaderStageFlags::COMPUTE, words: &words, wave64: made.wave64 };
    #[cfg(test)]
    if let Ok(dir) = std::env::var("LGX_SPV_OUT") {
        return Err(written(&dir, cs, "cs", &module));
    }
    if super::own::wants(name) && let Some(host) = crate::host::vk() {
        super::own::offer(host, name, &module);
    }
    translations::pipeline(host, &[module], None)
}

/// What a pixel program's output to a target of `f` is: 1 unsigned, 2 signed integers, 0 the rest.
fn output_kind(f: vk::Format) -> u8 {
    let name = format!("{f:?}");
    if name.contains("_UINT") {
        1
    } else if name.contains("_SINT") {
        2
    } else {
        0
    }
}

/// `state` as the card may have it: a target the pixel program does not write keeps its contents (undefined values
/// would go there), and integers are not blended.
pub(super) fn settled(state: &GraphicsState, written: u8) -> GraphicsState {
    let mut state = state.clone();
    for (k, (format, blend)) in state.targets.iter_mut().enumerate() {
        if *format == vk::Format::UNDEFINED || written & 1u8.checked_shl(k as u32).unwrap_or(0) == 0 {
            blend.write_mask = vk::ColorComponentFlags::empty();
        }
        blend.enable &= *format != vk::Format::UNDEFINED && output_kind(*format) == 0;
    }
    state
}

/// Whether the first target blends with a second source.
pub(super) fn dual_source(state: &GraphicsState) -> bool {
    use vk::BlendFactor as F;
    state.targets.first().is_some_and(|(f, b)| {
        let second = [b.src_color, b.dst_color, b.src_alpha, b.dst_alpha].iter().any(|f| matches!(*f, F::SRC1_COLOR | F::ONE_MINUS_SRC1_COLOR | F::SRC1_ALPHA | F::ONE_MINUS_SRC1_ALPHA));
        b.enable && second && *f != vk::Format::UNDEFINED && output_kind(*f) == 0
    })
}

/// A graphics pipeline's programs.
pub struct Graphics<'a> {
    /// The vertex program's container, or the mesh program's.
    pub first: &'a [u8],
    pub mesh: bool,
    pub pixel: Option<&'a [u8]>,
    pub layout: &'a [super::template::InputElement],
    /// Three vertices a rectangle.
    pub rect: bool,
    pub masked: bool,
}

/// The pipeline of a vertex or mesh program and a pixel program.
pub fn graphics(host: &Host, g: &Graphics, state: &GraphicsState) -> Result<Pipeline, String> {
    translations::made(host, &translations::Wanted::graphics(g, state), true, || translated_graphics(host, g, state))
}

fn translated_graphics(host: &Host, g: &Graphics, state: &GraphicsState) -> Result<Pipeline, String> {
    let made = door::graphics(host, g, dual_source(state))?;
    let state = &settled(state, made.targets);
    let first = if g.mesh { made.first.words } else { budgeted(g.first, made.first.words) };
    let pixel = made.pixel.map(|m| (budgeted(g.pixel.unwrap_or_default(), m.words), m.wave64));
    let mut modules = vec![Module { stage: vk::ShaderStageFlags::VERTEX, words: &first, wave64: made.first.wave64 }];
    if let Some(words) = &made.rect {
        modules.push(Module { stage: vk::ShaderStageFlags::GEOMETRY, words, wave64: false });
    }
    if let Some((words, wave64)) = &pixel {
        modules.push(Module { stage: vk::ShaderStageFlags::FRAGMENT, words, wave64: *wave64 });
    }
    #[cfg(test)]
    if let Ok(dir) = std::env::var("LGX_SPV_OUT") {
        // The modules to files, for `lgx-vk`'s `spirv-pipeline`; nothing goes to the driver.
        let all = [g.first, g.pixel.unwrap_or_default()].concat();
        return Err(modules.iter().enumerate().map(|(k, m)| written(&dir, &all, &k.to_string(), m)).next_back().unwrap_or_default());
    }
    translations::pipeline(host, &modules, Some(state))
}

/// The part of a mesh pipeline that runs ahead of its draw ([`crate::rec::stream`]).
pub struct Half {
    pub pipeline: Pipeline,
    pub layout: crate::rec::own_stream::Own,
}

/// The compute pipeline of the mesh program of `g`, whose records the draws of [`graphics`] read; `None` for a vertex program.
pub fn half(host: &Host, g: &Graphics) -> Result<Option<Half>, String> {
    if !g.mesh {
        return Ok(None);
    }
    let layout = door::records(host, g)?;
    let pipeline = translations::made(host, &translations::Wanted::half(g), true, || {
        let m = door::half(host, g)?;
        let words = budgeted(g.first, m.words);
        let module = Module { stage: vk::ShaderStageFlags::COMPUTE, words: &words, wave64: m.wave64 };
        #[cfg(test)]
        if let Ok(dir) = std::env::var("LGX_SPV_OUT") {
            return Err(written(&dir, g.first, "half", &module));
        }
        translations::pipeline(host, &[module], None)
    })?;
    Ok(Some(Half { pipeline, layout }))
}

/// The title's containers by program hash, for this route's own parse of them.
static CONTAINERS: Mutex<Option<HashMap<Hash, Arc<[u8]>>>> = Mutex::new(None);

pub fn keep(hash: Hash, container: &[u8]) {
    if on() {
        CONTAINERS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).entry(hash).or_insert_with(|| container.into());
    }
}

pub fn container(hash: &Hash) -> Option<Arc<[u8]>> {
    CONTAINERS.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(hash).cloned()
}

/// Sends a draw's or dispatch's words, with the heaps bound first unless `bound` says they are.
pub fn send(host: &Host, cb: vk::CommandBuffer, bound: &mut bool, words: &[u32; WORDS]) {
    send_range(host, cb, bound, words, 0..WORDS);
}

pub(crate) fn send_range(host: &Host, cb: vk::CommandBuffer, bound: &mut bool, words: &[u32; WORDS], range: std::ops::Range<usize>) {
    let (Some(layouts), Some(view)) = (host.dev.buffer_route.as_ref(), host.memory.heap()) else { return };
    // SAFETY: a recording command buffer of the calling thread, of this device, whose family has the points bound.
    unsafe {
        if !std::mem::replace(bound, true) {
            let points = [vk::PipelineBindPoint::COMPUTE, vk::PipelineBindPoint::GRAPHICS];
            let points = if lgx_vk::queues::is_compute(cb) { &points[..1] } else { &points[..] };
            layouts.bind(&host.dev.db, cb, view.address, view.address, points);
        }
        if !range.is_empty() {
            layouts.push(&host.dev.raw, cb, range.start as u32, &words[range]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pso::template::InputElement as Element;
    use larp_shader::{Container, FourCC};
    use lgx_vk::pipeline::Blend;

    #[test]
    fn the_shadow_programs_can_be_searched() {
        assert!(SHADOWS.is_sorted_by(|a, b| a < b));
    }

    /// The title's containers in this PC's cache, by the start of their hash.
    fn cached() -> Option<HashMap<u64, Vec<u8>>> {
        let path = std::path::Path::new(&std::env::var("LOCALAPPDATA").ok()?).join(r"larp\cache\pipelines\created-shaders.bin");
        let bytes = std::fs::read(path).ok()?;
        let (mut rest, mut out) = (bytes.strip_prefix(b"VICPSHD1")?, HashMap::new());
        while let Some((n, tail)) = rest.split_first_chunk::<4>() {
            let (c, next) = tail.split_at_checked(u32::from_le_bytes(*n) as usize)?;
            out.insert(u64::from_be_bytes(blake3::hash(c).as_bytes()[..8].try_into().unwrap()), c.to_vec());
            rest = next;
        }
        Some(out)
    }

    /// An input layout a program could have been drawn with: every input four floats of the first buffer.
    fn some_layout(container: &[u8]) -> Vec<Element> {
        let c = Container::parse(container).unwrap();
        let rows = c.part(FourCC(*b"ISG1")).map(|p| crate::pso::table::signature(p.data)).unwrap_or_default();
        rows.iter().filter(|s| !s.name.starts_with("SV_")).map(|s| Element { name: s.name.clone(), index: s.index, format: 2, slot: 0, offset: u32::MAX, class: 0, step: 0 }).collect()
    }

    /// Processor seconds this thread has used.
    fn spent() -> f64 {
        use windows_sys::Win32::{Foundation::FILETIME, System::Threading as th};
        let mut t = [FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }; 4];
        let [a, b, kernel, user] = &mut t;
        // SAFETY: this thread's own handle and four places to write.
        unsafe { th::GetThreadTimes(th::GetCurrentThread(), a, b, kernel, user) };
        [t[2], t[3]].iter().map(|f| (u64::from(f.dwHighDateTime) << 32 | u64::from(f.dwLowDateTime)) as f64 / 1e7).sum()
    }

    /// A program's budget word is the same whichever programs came before it; two may share one.
    #[test]
    fn a_budget_word_comes_from_the_program_alone() {
        let program = |low: u32, k: u8| -> Hash { std::array::from_fn(|i| if i < 4 { low.to_le_bytes()[i] } else { k }) };
        let (a, b) = (program(5, 0xEE), program(5 + 0x4000, 0xED));
        assert_eq!([budget_slot(&b), budget_slot(&a), budget_slot(&b)], [5; 3]);
        assert_eq!(BUDGETS.lock().unwrap().as_ref().unwrap()[&5].0.iter().filter(|h| **h == a || **h == b).count(), 2);
    }

    /// Makes the program sets of the list in `LGX_SETS` (`c <program>`, `g <vertex or mesh> <pixel>`; a
    /// program by its key in the cache, or by its index name in 32 digits), every
    /// `LGX_EVERY`th, on `LGX_THREADS` threads, and says which fail and why. A check of the route, not of its speed.
    /// `LGX_KEEP=1`: they are all kept to the end, as in a run, and what memory they hold is said.
    #[test]
    #[ignore = "needs this PC's program cache and a list"]
    fn listed_sets_have_pipelines() {
        let (Some(host), Ok(list)) = (crate::host::vk(), std::env::var("LGX_SETS")) else { return println!("skipped") };
        assert!(on(), "set {SPIRV}=1");
        let number = |n: &str, or: usize| std::env::var(n).ok().and_then(|v| v.parse().ok()).unwrap_or(or);
        let (every, from) = (number("LGX_EVERY", 1), number("LGX_FROM", 0));
        let kept = (number("LGX_KEEP", 0) == 1).then(|| Mutex::new(Vec::<Pipeline>::new()));
        let cache = cached().unwrap();
        let list = std::fs::read_to_string(list).unwrap();
        let sets: Vec<Vec<&str>> = list.lines().skip(from).step_by(every).map(|l| l.split_whitespace().collect()).collect();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let costs = Mutex::new(Vec::<(f64, String)>::new());
        let results = Mutex::new((0usize, 0usize, std::collections::BTreeMap::<String, Vec<String>>::new()));
        // (With `LGX_ADMIT` only the listed programs, as in a run.)
        let runs = |c: &[u8]| crate::pso::admit::listed().is_none_or(|l| l.contains_key(&crate::pso::admit::index_name(c)));
        let named: HashMap<u128, u64> = if list.lines().any(|l| l.split_whitespace().any(|w| w.len() == 32)) {
            cache.iter().map(|(&k, c)| (crate::pso::admit::index_name(c), k)).collect()
        } else {
            HashMap::new()
        };
        let key = |h: &str| if h.len() == 32 { u128::from_str_radix(h, 16).ok().and_then(|n| named.get(&n).copied()) } else { u64::from_str_radix(h, 16).ok() };
        let of = |h: &str| key(h).and_then(|h| cache.get(&h)).filter(|c| runs(c));
        let streams = Mutex::new(Vec::<(u32, String)>::new());
        let one = |set: &[&str]| -> Option<Result<Pipeline, String>> {
            let first = of(set[1])?;
            if set[0] == "c" {
                return Some(compute(host, first));
            }
            let pixel = match set.get(2).filter(|h| h.trim_matches('0') != "") {
                Some(h) => Some(&of(h)?[..]),
                None => None,
            };
            let mesh = door::stage_of(first) == Ok(door::Stage::Mesh);
            let layout = if mesh { Vec::new() } else { some_layout(first) };
            let state = GraphicsState {
                topology: vk::PrimitiveTopology::TRIANGLE_LIST,
                cull: vk::CullModeFlags::NONE,
                front_ccw: false,
                wireframe: false,
                targets: vec![(vk::Format::R16G16B16A16_SFLOAT, Blend::OPAQUE); if pixel.is_some() { 5 } else { 0 }],
                depth_format: vk::Format::D32_SFLOAT,
                depth_test: true,
                depth_write: true,
                depth_compare: vk::CompareOp::GREATER_OR_EQUAL,
                stencil: None,
                depth_bias: None,
                depth_clip: true,
                conservative: false,
                samples: 1,
                rare: Default::default(),
            };
            let g = Graphics { first, mesh, pixel, layout: &layout, rect: false, masked: false };
            // (Both halves of a mesh program have to be made.)
            let half = half(host, &g);
            Some(graphics(host, &g, &state).and_then(|p| {
                if let Some(half) = half? {
                    streams.lock().unwrap().push((half.layout.group_bytes(), set.join(" ")));
                }
                Ok(p)
            }))
        };
        let committed = || {
            use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
            let mut c = PROCESS_MEMORY_COUNTERS::default();
            // SAFETY: this process, and a local of the size given.
            let _ = unsafe { K32GetProcessMemoryInfo(windows::Win32::System::Threading::GetCurrentProcess(), &mut c, size_of_val(&c) as u32) };
            c.PagefileUsage as f64 / f64::from(1 << 20)
        };
        let before = committed();
        std::thread::scope(|s| {
            for _ in 0..number("LGX_THREADS", 4) {
                let work = || {
                    use windows_sys::Win32::System::Threading as th;
                    // SAFETY: this thread's own handle.
                    unsafe { th::SetThreadPriority(th::GetCurrentThread(), th::THREAD_PRIORITY_BELOW_NORMAL) };
                    while let Some(set) = sets.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                        let before = spent();
                        eprintln!("start {}", set.join(" "));
                        let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| one(set)));
                        eprintln!("end {} {:.2}", set.join(" "), spent() - before);
                        if let Ok(Some(Err(e))) = &got {
                            eprintln!("fail {}: {e}", set.join(" "));
                        }
                        costs.lock().unwrap().push((spent() - before, set.join(" ")));
                        let mut r = results.lock().unwrap();
                        match got {
                            Ok(None) => r.1 += 1,
                            Ok(Some(Ok(p))) => {
                                r.0 += 1;
                                match &kept {
                                    Some(k) => k.lock().unwrap().push(p),
                                    // (Equal ones share one of the driver's.)
                                    None if translations::on() => {}
                                    // SAFETY: just made, used by nothing.
                                    None => unsafe { host.dev.raw.destroy_pipeline(p.raw, None) },
                                }
                            }
                            Ok(Some(Err(e))) => r.2.entry(e).or_default().push(set.join(" ")),
                            Err(_) => r.2.entry("panic".into()).or_default().push(set.join(" ")),
                        }
                    }
                };
                std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(s, work).unwrap();
            }
        });
        if let Some(kept) = kept {
            let (full, mut kept) = (committed(), kept.into_inner().unwrap());
            // (With early keys equal ones share one of the driver's.)
            kept.sort_unstable_by_key(|p| p.raw);
            kept.dedup_by_key(|p| p.raw);
            let n = kept.len();
            // SAFETY: made above, used by nothing.
            kept.into_iter().for_each(|p| unsafe { host.dev.raw.destroy_pipeline(p.raw, None) });
            println!("memory: {before:.0} MiB before, {full:.0} with {n} pipelines, {:.0} without them again", committed());
        }
        let (made, absent, failed) = results.into_inner().unwrap();
        let mut costs = costs.into_inner().unwrap();
        costs.sort_by(|a, b| b.0.total_cmp(&a.0));
        let all: f64 = costs.iter().map(|c| c.0).sum();
        println!("processor time {all:.1} s; the middle one {:.2} s; the most:", costs[costs.len() / 2].0);
        for (total, set) in costs.iter().take(number("LGX_MOST", 12)) {
            println!("  {total:6.2} s {set}");
        }
        if let Some(s) = lgx_vk::store::store() {
            println!("store: {} found, {} added", s.found.load(std::sync::atomic::Ordering::Relaxed), s.added.load(std::sync::atomic::Ordering::Relaxed));
        }
        if let Some(log) = lgx_vk::store::log() {
            // (The process ends without a word to the writer.)
            log.settle();
            println!("early keys: {:?} found, translated", translations::counts());
        }
        let mut streams = streams.into_inner().unwrap();
        streams.sort_unstable();
        if let [.., (most, set)] = &streams[..] {
            println!("{} mesh sets run through a stream: {} bytes a group in the middle one, {most} at most ({set})", streams.len(), streams[streams.len() / 2].0);
        }
        println!("{} sets: {made} made, {absent} not in the cache, {} failed", sets.len(), failed.values().map(Vec::len).sum::<usize>());
        for (why, sets) in &failed {
            println!("{:4} {why}\n       {}", sets.len(), sets[..sets.len().min(3)].join("; "));
        }
    }
}

#[cfg(test)]
mod targets {
    use super::*;
    use lgx_vk::pipeline::Blend;

    /// A program that writes targets 0 and 2: target 1 keeps its contents, and an integer target is not blended.
    #[test]
    fn unwritten_targets_keep_their_contents_and_integers_are_not_blended() {
        let blended = Blend { enable: true, ..Blend::OPAQUE };
        let f = [vk::Format::R8G8B8A8_UNORM, vk::Format::R8G8B8A8_UNORM, vk::Format::R32_UINT];
        let targets: Vec<_> = f.into_iter().map(|f| (f, blended)).collect();
        let state = GraphicsState { targets, ..GraphicsState::simple(f[0], blended) };
        let got: Vec<_> = settled(&state, 0b101).targets.iter().map(|t| (t.1.enable, t.1.write_mask.is_empty())).collect();
        assert_eq!(got, [(true, false), (true, true), (false, false)]);
    }
}
