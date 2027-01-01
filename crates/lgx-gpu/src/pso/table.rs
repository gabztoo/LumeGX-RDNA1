//! The pipeline table (V1 §3.5): title pipeline template → (programs translated by lgx-isa into a carrier frame,
//! carrier class) → a pipeline made from the carrier's binary with the translated code in place
//! (`lgx_vk::pipeline::Pipelines::make_pipeline`).
//!
//! Programs arrive at title pipeline creation ([`Programs`], the template's translator hook): each container is
//! parsed to its native program once. Pipelines are made at first use on the recording thread (8-134 µs each) and
//! kept by key; a program with no translation (lgx-isa refuses it, or its stage has no frame yet) keeps its key's
//! entry empty and the draw or dispatch is skipped and counted ([`crate::counters::Counter::NoTranslation`]).
//!
//! Push constants: console user data dword i is push-constant dword i, 15 for compute and 28 for graphics
//! (V1-contracts); the carrier declares all of them.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use ash::vk;
use larp_shader::native::{HwStage, NativeProgram, StageIo};
use lgx_vk::frame::{Stage, Translated};
use lgx_vk::pipeline::{Blend, CarrierKey, DepthBias, GraphicsState, Interface, Pipeline, Rare, StageSet, StencilFace, has_stencil};

use super::drawn;
use super::key::{Hash, VertexStage};
use super::queue::{Entry, Hold, Queue, Set, Sets, name};
use super::template::{self, GraphicsTemplate, Parsed, Program, Template, Translate};
use crate::counters::{Counter, bump};
use crate::obj::{This, once};

/// User-data dwords kept in SGPRs (V1-contracts: driver limits on gfx1201).
pub const COMPUTE_PUSH: u8 = 15;
pub const GRAPHICS_PUSH: u8 = 28;
/// User words of the console, all of which the SPIR-V route sends.
pub const COMPUTE_WORDS: u8 = 16;
pub const GRAPHICS_WORDS: u8 = 32;
/// A mesh stage has SGPRs for 26 (the title's mesh programs read 17 at most).
pub const MESH_PUSH: u8 = 24;

/// State few of the title's pipelines ask for, which draws did without: depth bounds, a sample mask, alpha to coverage,
/// edges only.
pub const ALL_STATE: &str = "LGX_ALL_STATE";

/// Depth bias is set at the draw, so pipelines that differ only in its values are one.
pub const BIAS_AT_DRAW: &str = "LGX_BIAS_AT_DRAW";

fn bias_at_draw() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(BIAS_AT_DRAW))
}

/// The title's cable mesh program is made without conservative rasterization: with it, draws of it hang some AMD cards on
/// the Windows driver.
pub const CABLES_PLAIN: &str = "LGX_CABLES_PLAIN";

/// The cable mesh program, by the first bytes of its content hash.
const CABLES: [u8; 8] = [0x38, 0xad, 0x58, 0x2f, 0x52, 0x3f, 0xd7, 0xcf];

/// Whether a pipeline of `vertex` is rasterized conservatively, by the title's rasterizer word.
fn conservative(rasterizer: u32, vertex: &Hash, cables_plain: bool) -> bool {
    (rasterizer >> 8) & 3 == 1 && !(cables_plain && vertex.starts_with(&CABLES))
}

/// Whether `t` has a depth bias. (The clamp alone moves nothing.)
fn biased(t: &GraphicsTemplate) -> bool {
    t.depth_bias.bias != 0 || t.depth_bias.slope != 0.0
}

fn all_state() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(ALL_STATE))
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The title's programs by content hash, as native programs.
#[derive(Default)]
pub struct Programs {
    by_hash: Mutex<HashMap<Hash, Option<Arc<NativeProgram>>>>,
    /// Input signatures (`ISG1`) by program hash: the semantic of each input row.
    inputs: Mutex<HashMap<Hash, Arc<[Semantic]>>>,
}

impl Programs {
    pub fn get(&self, hash: &Hash) -> Option<Arc<NativeProgram>> {
        lock(&self.by_hash).get(hash).cloned().flatten()
    }

    /// The input signature of the program `hash` (empty if it has none).
    pub fn inputs(&self, hash: &Hash) -> Arc<[Semantic]> {
        lock(&self.inputs).get(hash).cloned().unwrap_or_else(|| Arc::from([]))
    }
}

/// One signature row: the register it lives in and its semantic name and index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Semantic {
    pub row: u32,
    pub name: String,
    pub index: u32,
}

/// The rows of a DXBC signature part (`ISG1`: count, then 32-byte elements of stream, name offset, semantic index,
/// system value, component type, register, masks, min precision; names at offsets from the part's start).
pub fn signature(part: &[u8]) -> Vec<Semantic> {
    let word = |at: usize| part.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let Some(count) = word(0) else { return Vec::new() };
    let first = word(4).unwrap_or(8) as usize;
    (0..count.min(64) as usize)
        .filter_map(|k| {
            let e = first + k * 32;
            let name_at = word(e + 4)? as usize;
            let name = part.get(name_at..)?.split(|&b| b == 0).next()?;
            Some(Semantic { row: word(e + 20)?, name: String::from_utf8_lossy(name).into_owned(), index: word(e + 8)? })
        })
        .collect()
}

/// The native program in a title container (DXBC container with a DXIL part holding the console's code).
pub fn native_of(container: &[u8]) -> Option<NativeProgram> {
    use larp_shader::dxbc::{Container, FourCC};
    let c = Container::parse(container).ok()?;
    let d = c.part(FourCC(*b"DXIL"))?;
    larp_shader::native::native_programs(d.data).ok()?.into_iter().next()
}

impl Translate for Programs {
    fn enqueue(&self, program: Program<'_>) {
        let native = native_of(program.container).map(|mut n| {
            // (The SPIR-V route parses the container it keeps: a second copy of the code is read by nobody.)
            if super::spirv::on() && super::translations::on() {
                n.code = Vec::new();
            }
            Arc::new(n)
        });
        if native.is_none() {
            once!(warn, "lgx pso: a title program without console code; its pipelines are skipped");
        }
        lock(&self.by_hash).insert(program.hash, native);
        super::admit::seen(program.hash, program.container);
        super::spirv::keep(program.hash, program.container);
        use larp_shader::dxbc::{Container, FourCC};
        if let Some(p) = Container::parse(program.container).ok().and_then(|c| c.part(FourCC(*b"ISG1")).map(|p| signature(p.data))) {
            lock(&self.inputs).insert(program.hash, p.into());
        }
    }
}

/// The process's programs (installed as the template's translator hook at setup).
pub fn programs() -> &'static Programs {
    static P: OnceLock<Programs> = OnceLock::new();
    P.get_or_init(Programs::default)
}

/// A made pipeline. It lives for the run: what binds it holds a plain reference.
pub struct Made {
    /// Logical compute group size before any padding by the carrier.
    pub threads: [u32; 3],
    /// Its lanes past the number of threads asked for are off ([`super::builder`]).
    pub by_threads: bool,
    pub pipeline: Pipeline,
    /// The mesh program that runs ahead of its draw, on a card without mesh shaders.
    pub stream: Option<super::spirv::Half>,
    /// Made from SPIR-V: descriptors by slot, user data as push data ([`super::spirv`]).
    pub spirv: bool,
    /// User-data dwords its layout holds. More must never be sent: the driver's own values follow them.
    pub push: u8,
    /// User-data dwords the programs read as addresses (tables, heaps: 1 dword; root descriptors: 2), with the
    /// program's hash for the log: a zero there reads address 0 on the card and loses the device.
    pub pointers: Vec<(u8, u8)>,
    /// User-data dwords that take a bound heap's address (SM 6.6 heaps: not root parameters; the console's runtime
    /// writes the `SetDescriptorHeaps` heap there): (dword, sampler heap).
    pub heaps: Vec<(u8, bool)>,
    /// The textures the programs read from descriptor tables: (user dword of the table, dwords into it, stored to).
    pub images: Vec<(u8, u32, bool)>,
    /// The buffers the programs read from descriptor tables: (user dword of the table, dwords into it).
    pub buffers: Vec<(u8, u32)>,
    /// Its programs may write images ([`stores_images`]).
    pub stores: bool,
    pub names: [Hash; 2],
    /// What it has of the state few ask for ([`asks_for`]).
    pub given: (Rare, bool),
    /// A draw or dispatch asked for it in this run ([`note_used`]).
    pub used: AtomicBool,
}

/// The heap dwords of `p`.
fn heaps_of(p: &NativeProgram, out: &mut Vec<(u8, bool)>) {
    use larp_shader::native::RootType as R;
    for r in &p.layout {
        let sampler = match r.root {
            R::ResourceHeap => false,
            R::SamplerHeap => true,
            _ => continue,
        };
        if !out.contains(&(r.user_data, sampler)) {
            out.push((r.user_data, sampler));
        }
    }
}

/// Whether the program `p`, of hash `h`, may write an image: it has an instruction that does, or one not known here.
/// (What it takes from descriptor tables does not tell: many programs take their images from the bound heap by number.)
fn stores_images(p: &NativeProgram, h: &Hash) -> bool {
    static KNOWN: Mutex<Option<HashMap<Hash, bool>>> = Mutex::new(None);
    let known = || KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&stores) = known().as_ref().and_then(|k| k.get(h)) {
        return stores;
    }
    let stores = has_image_stores(&p.code);
    known().get_or_insert_default().insert(*h, stores);
    stores
}

fn has_image_stores(code: &[u8]) -> bool {
    use larp_shader::gfx10::{Encoding, decode};
    let writes = |name: &str| name.starts_with("image_store") || name.starts_with("image_atomic");
    decode(code).map_or(true, |all| all.iter().any(|i| i.encoding == Encoding::Mimg && i.name().is_none_or(writes)))
}

/// The table textures of `p`.
fn images_of(p: &NativeProgram, out: &mut Vec<(u8, u32, bool)>) {
    use larp_shader::native::{ResourceType, RootType};
    for u in p.used.iter().filter(|u| matches!(u.root, RootType::Table) && u.dwords == 8) {
        let i = (u.user_data, u.table_offset_dwords, matches!(u.kind, ResourceType::Uav));
        if !out.contains(&i) {
            out.push(i);
        }
    }
}

/// The table buffers of `p`.
fn buffers_of(p: &NativeProgram, out: &mut Vec<(u8, u32)>) {
    use larp_shader::native::{ResourceType, RootType};
    for u in p.used.iter().filter(|u| matches!(u.root, RootType::Table) && u.dwords == 4 && !matches!(u.kind, ResourceType::Sampler)) {
        let b = (u.user_data, u.table_offset_dwords);
        if !out.contains(&b) {
            out.push(b);
        }
    }
}

/// The address dwords of `p`'s root parameters: (first user dword, dwords).
fn pointers_of(p: &NativeProgram, out: &mut Vec<(u8, u8)>) {
    use larp_shader::native::RootType as R;
    for r in &p.layout {
        let n = match r.root {
            R::Table | R::ResourceHeap | R::SamplerHeap => 1,
            R::Descriptor => 2,
            _ => continue,
        };
        // the vertex fetch table at dword 1 is written by the layer, never zero when used
        if r.user_data == lgx_isa::frame::VERTEX_TABLE_DWORD as u8 && p.stage != HwStage::Cs && p.stage != HwStage::Ps {
            continue;
        }
        if !out.iter().any(|&(d, _)| d == r.user_data) {
            out.push((r.user_data, n));
        }
    }
}

impl Made {
    /// Writes the bound heaps' addresses (`heaps`: the list's `SetDescriptorHeaps` objects) into their dwords.
    pub fn fill_heaps(&self, heaps: &[usize; 2], user: &mut [u32]) {
        for &(d, sampler) in &self.heaps {
            // D3D12_DESCRIPTOR_HEAP_TYPE: 0 views, 1 samplers
            let want = u32::from(sampler);
            let start = heaps.iter().filter_map(|&h| crate::obj::descriptor_heap::span(h as This)).find(|s| s.0 == want).map(|s| s.1);
            if let (Some(start), Some(w)) = (start, user.get_mut(usize::from(d))) {
                *w = start as u32;
            }
        }
    }

    /// Whether `user` is safe to run with: false (logged once per pipeline and dword, counted) when an address dword
    /// the programs read is zero.
    pub fn user_ok(&self, user: &[u32]) -> bool {
        let Some(d) = self.null_pointer(user) else { return true };
        static SAID: Mutex<Vec<([u8; 32], u8)>> = Mutex::new(Vec::new());
        let mut said = lock(&SAID);
        if said.len() < 256 && !said.contains(&(self.names[0], d)) {
            said.push((self.names[0], d));
            let name = |h: &Hash| String::from_utf8_lossy(h).trim_end_matches('\0').to_string();
            tracing::warn!(program = %name(&self.names[0]), pixel = %name(&self.names[1]), dword = d, user = ?&user[..user.len().min(16)], "lgx: a draw or dispatch with a zero address in user data; skipped");
        }
        bump(Counter::DrawsSkipped);
        false
    }

    /// The first address dword of `user` that is zero, if any.
    pub fn null_pointer(&self, user: &[u32]) -> Option<u8> {
        self.pointers.iter().find(|&&(d, n)| (0..n).all(|k| user.get(usize::from(d + k)).is_none_or(|&v| v == 0))).map(|&(d, _)| d)
    }
}

// SAFETY: Vulkan handles, immutable once made.
unsafe impl Send for Made {}
// SAFETY: as above.
unsafe impl Sync for Made {}

/// What a graphics pipeline is made for beyond its template: the targets' card formats.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Targets {
    /// The first `n` count; the others are undefined.
    pub colour: [vk::Format; 8],
    pub n: u8,
    pub depth: vk::Format,
    pub topology: vk::PrimitiveTopology,
    /// A console rectangle list (triangle-list topology): the vertex program in its rectangle form.
    pub rect: bool,
    /// Single-sample pixel stage with a dynamic quad mask.
    pub masked: bool,
}

impl Targets {
    pub fn colours(&self) -> &[vk::Format] {
        &self.colour[..usize::from(self.n)]
    }
}

/// One pipeline key's state: asked for by a draw and queued, being made by one thread (the others asking wait for it),
/// or made. With it, when a draw first waited for it ([`asked`]).
enum Slot {
    Asked(Instant),
    Making(Option<Instant>),
    Done(Option<&'static Made>),
}

/// Why a draw or dispatch has no pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    /// There is none: refused, or no translation.
    Never,
    /// It is being made.
    NotYet,
}

#[derive(Default)]
struct Tables {
    compute: HashMap<Hash, Slot>,
    /// By the description's content ([`description`]): what the title creates twice is made once.
    graphics: HashMap<(Hash, Targets), Slot>,
}

fn tables() -> &'static (Mutex<Tables>, Condvar) {
    static T: OnceLock<(Mutex<Tables>, Condvar)> = OnceLock::new();
    T.get_or_init(Default::default)
}

/// Counts the keys done, made or refused (from 1): while it stands still, no answer of "not yet" can have changed.
static FINISHED: AtomicU32 = AtomicU32::new(1);

/// Key `k` is `made`, or refused.
fn done<K: Eq + std::hash::Hash>(pick: fn(&mut Tables) -> &mut HashMap<K, Slot>, k: K, made: Option<&'static Made>) {
    let (m, cv) = tables();
    pick(&mut lock(m)).insert(k, Slot::Done(made));
    FINISHED.fetch_add(1, Ordering::Release);
    cv.notify_all();
}

/// What the tables answered for one title pipeline, kept with its object ([`crate::obj::pso`]) so that its draws and
/// dispatches ask them again only when the answer can be another. One link for each different set of targets it is
/// drawn to (a title has few, most often one).
#[derive(Default)]
pub struct Answers(OnceLock<Box<Answer>>);

#[derive(Default)]
struct Answer {
    targets: Targets,
    /// The last word: the pipeline, or that there is none.
    made: OnceLock<Option<&'static Made>>,
    /// [`FINISHED`] before the last ask that was answered "not yet" (0: none was).
    not_yet_at: AtomicU32,
    next: OnceLock<Box<Answer>>,
}

impl Answers {
    fn of(&self, targets: &Targets) -> &Answer {
        let mut link = &self.0;
        loop {
            let a = link.get_or_init(|| Box::new(Answer { targets: *targets, ..Default::default() }));
            if a.targets == *targets {
                return a;
            }
            link = &a.next;
        }
    }

    /// The pipeline for `targets` (a dispatch has none: the default); `ask` asks the tables for it.
    pub fn get(&self, targets: &Targets, ask: impl FnOnce() -> Result<&'static Made, Missing>) -> Result<&'static Made, Missing> {
        self.get_at(targets, FINISHED.load(Ordering::Acquire), ask)
    }

    /// [`Answers::get`], with [`FINISHED`] read before the tables are.
    fn get_at(&self, targets: &Targets, finished: u32, ask: impl FnOnce() -> Result<&'static Made, Missing>) -> Result<&'static Made, Missing> {
        let a = self.of(targets);
        if let Some(made) = a.made.get() {
            return made.ok_or(Missing::Never);
        }
        if a.not_yet_at.load(Ordering::Relaxed) == finished {
            bump(Counter::PipelineNotYet);
            return Err(Missing::NotYet);
        }
        let got = ask();
        match got {
            Err(Missing::NotYet) => a.not_yet_at.store(finished, Ordering::Relaxed),
            // (Another thread may have been first, with the same.)
            _ => _ = a.made.set(got.ok()),
        }
        got
    }
}

/// The pipeline of key `k` in the map `pick` chooses, made by `make` once: a thread asking for a key another thread
/// is making waits for that making instead of making it again.
fn made_once<K: Eq + std::hash::Hash + Clone>(
    pick: fn(&mut Tables) -> &mut HashMap<K, Slot>,
    k: K,
    make: impl FnOnce() -> Option<Made>,
) -> Option<&'static Made> {
    let (m, cv) = tables();
    let mut t = lock(m);
    loop {
        match pick(&mut t).get(&k) {
            Some(Slot::Done(made)) => return *made,
            Some(Slot::Making(_)) => t = cv.wait(t).unwrap_or_else(|e| e.into_inner()),
            Some(Slot::Asked(_)) | None => break,
        }
    }
    let since = if let Some(Slot::Asked(at)) = pick(&mut t).get(&k) { Some(*at) } else { None };
    pick(&mut t).insert(k.clone(), Slot::Making(since));
    drop(t);
    // A making that panics is a refusal: whoever waits for this key, or for a program of it, goes on.
    let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(make)).unwrap_or_else(|_| {
        tracing::error!("lgx pso: the making of a pipeline panicked; it is refused");
        None
    });
    // (Never freed: the tables keep every pipeline for the run.)
    let made = made.map(|made| &*Box::leak(Box::new(made)));
    done(pick, k, made);
    made
}

/// The pipeline of key `k` for a draw or dispatch where the driver compiles it, which takes from a tenth of a second to
/// minutes: a worker makes it (`queue` asks for that, once, or says it is refused), and the caller waits until `patience` after the first
/// asked. Later ones do without it until it is made.
fn asked<K: Eq + std::hash::Hash + Clone>(
    pick: fn(&mut Tables) -> &mut HashMap<K, Slot>,
    k: K,
    patience: Duration,
    queue: impl FnOnce() -> bool,
) -> Result<&'static Made, Missing> {
    let (m, cv) = tables();
    let now = Instant::now();
    let mut t = lock(m);
    let mut fresh = false;
    let since = match pick(&mut t).entry(k.clone()).or_insert_with(|| {
        fresh = true;
        Slot::Asked(now)
    }) {
        Slot::Asked(at) => *at,
        Slot::Making(at) => *at.get_or_insert(now),
        Slot::Done(made) => return made.ok_or(Missing::Never),
    };
    if fresh {
        drop(t);
        if !queue() {
            done(pick, k, None);
            return Err(Missing::Never);
        }
        bump(Counter::PsoMisses);
        t = lock(m);
    }
    loop {
        if let Some(Slot::Done(made)) = pick(&mut t).get(&k) {
            return made.ok_or(Missing::Never);
        }
        let left = patience.saturating_sub(since.elapsed());
        if left.is_zero() {
            bump(Counter::PipelineNotYet);
            return Err(Missing::NotYet);
        }
        let start = Instant::now();
        t = cv.wait_timeout(t, left).unwrap_or_else(|e| e.into_inner()).0;
        crate::counters::add(Counter::PsoWaitUs, start.elapsed().as_micros() as u64);
    }
}

/// How long the first draw waits for its pipeline, and the first dispatch: some of those run once, and what they
/// write is missed for good. (Tests wait for the making.)
const DRAW_WAITS: Duration = if cfg!(test) { Duration::from_secs(120) } else { Duration::from_millis(500) };
/// `LGX_DRAW_WAIT`: the milliseconds instead of [`DRAW_WAITS`], 0 to 10000. What such a draw would have shown comes a few frames
/// later; with 0 no draw holds up the frame.
pub const DRAW_WAIT: &str = "LGX_DRAW_WAIT";

fn draw_waits() -> Duration {
    static W: OnceLock<Duration> = OnceLock::new();
    *W.get_or_init(|| {
        let asked = std::env::var(DRAW_WAIT).ok().and_then(|v| v.trim().parse().ok()).filter(|ms| *ms <= 10_000);
        asked.map_or(DRAW_WAITS, Duration::from_millis)
    })
}

const DISPATCH_WAITS: Duration = if cfg!(test) { Duration::from_secs(120) } else { Duration::from_secs(10) };

/// Pipelines queued at their creation, made, and being made (the caption's count; [`wait_until_all_made`]).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub queued: u64,
    pub made: u64,
    pub running: u64,
}

impl Progress {
    pub fn pending(&self) -> u64 {
        self.queued.saturating_sub(self.made)
    }
}

static MADE: AtomicU64 = AtomicU64::new(0);

/// The pipelines of the first lane while the title is held for them, else all.
pub fn progress() -> Progress {
    let of = if held() { &FIRST } else { &ALL };
    let running = lock(&queue().0).running;
    Progress { queued: of[0].load(Ordering::Relaxed), made: of[1].load(Ordering::Relaxed), running }
}

/// All pipelines: made, being made, and those with the queued ones. (For the performance panel.)
pub fn counts() -> [u64; 3] {
    let running = lock(&queue().0).running;
    let [queued, made] = [0, 1].map(|i| ALL[i].load(Ordering::Relaxed));
    [made, running, queued.saturating_sub(made)]
}

// The queue ([`super::queue`]; LumeGX's model, `larp-gpu/src/pipeline/make.rs`): every admitted pipeline the title
// creates is made by workers from its creation on, not at its first draw. Those play is known to ask for go first,
// and the title is held at its menu ([`holding_input`]) and where it waits for its own pipeline jobs
// ([`wait_until_all_made`]) until they are made; the rest is made beside the game. A draw whose pipeline is being
// made waits for that making ([`made_once`]).

enum Job {
    Compute(Hash),
    Graphics(Box<GraphicsTemplate>, Targets),
}

impl Job {
    fn id(&self) -> drawn::Id {
        match self {
            Job::Compute(cs) => drawn::compute_id(cs),
            Job::Graphics(t, targets) => drawn::graphics_id(&description(t), targets),
        }
    }

    /// Whether a draw or dispatch has asked for it, or it is made or being made.
    fn in_tables(&self) -> bool {
        match self {
            Job::Compute(cs) => lock(&tables().0).compute.contains_key(cs),
            Job::Graphics(t, targets) => {
                let key = (description(t), *targets);
                lock(&tables().0).graphics.contains_key(&key)
            }
        }
    }

    /// Makes it, on a worker; with [`drawn::KEEP_DRAWN`] not one that no draw asked for yet, in this run or before, and
    /// that the store has. (A draw that asks for it right after this look queues it again, as wanted.)
    fn run(&self) {
        let make = || match self {
            Job::Compute(cs) => compute(cs),
            Job::Graphics(t, targets) => graphics(t, targets),
        };
        if !drawn::on() {
            _ = make();
            return;
        }
        let id = self.id();
        // (In this order: a draw that comes after the second look finds it may be late, and one before is seen by it.)
        if drawn::let_go(&id) && !self.in_tables() {
            drawn::passed_over();
            return;
        }
        let (made, asked) = lgx_vk::store::log::asked_of(make);
        if let Ok(made) = made {
            drawn::note_made(id, made, &asked);
        }
    }
}

/// Queued and done, of the first lane and of all.
static FIRST: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static ALL: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Whether a title thread is held in [`wait_until_all_made`].
static HOLDING: AtomicBool = AtomicBool::new(false);
/// Whether the menu is held ([`Hold`]).
static HELD: AtomicBool = AtomicBool::new(false);
static HOLD: Mutex<Option<Hold>> = Mutex::new(None);

fn queue() -> &'static (Mutex<Queue<Job>>, Condvar) {
    static Q: OnceLock<(Mutex<Queue<Job>>, Condvar)> = OnceLock::new();
    Q.get_or_init(Default::default)
}

/// What the title is held for (`LGX_PIPELINE_HOLD`): `listed`, the default, the program sets of the lists; `all`,
/// every pipeline it creates, as with no list; `none`, nothing.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HoldFor {
    Listed,
    All,
    None,
}

fn hold_for() -> HoldFor {
    static H: OnceLock<HoldFor> = OnceLock::new();
    *H.get_or_init(|| match std::env::var("LGX_PIPELINE_HOLD").unwrap_or_default().trim() {
        "all" => HoldFor::All,
        "none" => HoldFor::None,
        _ if lock(lists()).is_empty() => HoldFor::All,
        _ => HoldFor::Listed,
    })
}

static SHIPPED: OnceLock<&'static str> = OnceLock::new();
static USED_FILE: OnceLock<std::path::PathBuf> = OnceLock::new();
/// Lines of sets this run was the first to use, not yet written.
static USED_NEW: Mutex<String> = Mutex::new(String::new());

/// The program sets shipped for this build of the title. Before its first pipeline.
pub fn use_list(text: &'static str) {
    let _ = SHIPPED.set(text);
}

/// The folder this PC's own list is kept in. Before the title's first pipeline.
pub fn use_dir(dir: std::path::PathBuf) {
    drawn::use_dir(&dir);
    let _ = USED_FILE.set(dir.join("used-programs.txt"));
}

// A masked draw reuses the regular pipeline description but needs another
// pixel stage. Keep its full key with the shipped and the local list, never the mask value.
static MASKED: OnceLock<Mutex<HashSet<Hash>>> = OnceLock::new();

fn masked_keys(text: &str) -> HashSet<Hash> {
    text.lines().filter_map(|line| {
        let key = line.strip_prefix("q ")?;
        Some(*blake3::Hash::from_hex(key).ok()?.as_bytes())
    }).collect()
}

/// The shipped sets and those this PC's draws and dispatches used, in this run too.
fn lists() -> &'static Mutex<Sets> {
    static L: OnceLock<Mutex<Sets>> = OnceLock::new();
    L.get_or_init(|| {
        let mut sets = Sets::default();
        let text = SHIPPED.get().copied().unwrap_or_default();
        sets.read(text);
        let shipped = sets.len();
        let mut masked = masked_keys(text);
        if let Some(text) = USED_FILE.get().and_then(|p| std::fs::read_to_string(p).ok()) {
            sets.read(&text);
            masked.extend(masked_keys(&text));
        }
        tracing::info!(shipped, own = sets.len() - shipped, masked = masked.len(), "lgx pso: program sets made before the menu takes input");
        if super::door::quad_word().is_some() {
            _ = MASKED.set(Mutex::new(masked));
        }
        Mutex::new(sets)
    })
}

/// A draw or dispatch used `made` for the first time in this run.
fn note_used(compute: bool, made: &Made) {
    let set = [name(&made.names[0]), name(&made.names[1])];
    if lock(lists()).add(set) {
        lock(&USED_NEW).push_str(&super::queue::line(compute, &set));
    }
}

/// Appends the new sets to this PC's list (from the hold's thread, every few seconds).
fn save_used() {
    drawn::save();
    let Some(path) = USED_FILE.get() else { return };
    let new = std::mem::take(&mut *lock(&USED_NEW));
    if new.is_empty() {
        return;
    }
    let write = || {
        use std::io::Write;
        std::fs::create_dir_all(path.parent().unwrap_or(path))?;
        std::fs::OpenOptions::new().create(true).append(true).open(path)?.write_all(new.as_bytes())
    };
    if let Err(e) = write() {
        once!(warn, "lgx pso: this PC's list of used programs was not written: {e}");
    }
}

/// Whether the title gets no input yet: its menu stands while the pipelines play asks for are made or loaded.
pub fn holding_input() -> bool {
    HELD.load(Ordering::Relaxed)
}

/// Whether the title is held for pipelines, at its menu or at its load.
pub fn held() -> bool {
    holding_input() || HOLDING.load(Ordering::Relaxed)
}

/// The driver's compiler recurses deeply on the larger programs: 2 MiB overflow.
const WORKER_STACK: usize = 64 << 20;

/// Workers: the host's threads less four for the title (2 to 16). A quarter of them, 2 at least, also make what is
/// not of the first lane.
fn workers() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let n = std::thread::available_parallelism().map_or(4, |n| n.get()).saturating_sub(4).clamp(2, 16);
        let rest = (n / 4).max(2);
        for i in 0..n {
            let t = std::thread::Builder::new().name(format!("lgx pso {i}")).stack_size(WORKER_STACK);
            let _ = t.spawn(move || work(i < rest));
        }
        let _ = std::thread::Builder::new().name("lgx pso hold".into()).spawn(hold);
        tracing::info!(workers = n, rest, "lgx pso: pipelines are made from their creation on");
    });
}

/// The count and a bar under it (the D3D12 layer's panel, without its estimate of the time left).
fn progress_panel(made: u64, of: u64) -> lgx_present::overlay::Panel {
    use larp_core::i18n::{display_width, text};
    use lgx_present::overlay::{Band, Panel, Row, Span, Tone};
    const COLUMNS: u16 = 68;
    let made = made.min(of);
    let count = format!("{made} / {of}");
    let at = COLUMNS.saturating_sub(display_width(&count) as u16);
    let filled = (made * u64::from(u16::MAX)).checked_div(of).unwrap_or(0) as u16;
    let spans = vec![
        Span { column: 0, text: text("overlay.compiling_pipelines").into(), tone: Tone::Text },
        Span { column: at, text: count, tone: Tone::Value },
    ];
    let bar = Band::Meter { parts: vec![(filled, [120, 170, 255])], mark: None, thick: 4 };
    Panel { columns: COLUMNS, rows: vec![Row { band: Band::Plain, spans }, Row { band: bar, spans: Vec::new() }] }
}

/// Ends the menu's hold when its pipelines are made, says how far it is, and keeps this PC's list.
fn hold() {
    let (mut said, mut saved) = (std::time::Instant::now(), std::time::Instant::now());
    let mut shown = None;
    loop {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let now = std::time::Instant::now();
        if saved.elapsed().as_secs() >= 5 {
            saved = now;
            save_used();
        }
        // On the picture too, as the D3D12 layer has it: how many of how many are made while the menu waits for them.
        let count = held().then(|| [1, 0].map(|i| FIRST[i].load(Ordering::Relaxed)));
        if count != shown {
            match count {
                Some([made, of]) => lgx_present::overlay::show_at_top(progress_panel(made, of)),
                None => lgx_present::overlay::hide_top(),
            }
            shown = count;
        }
        if !holding_input() {
            continue;
        }
        let q = lock(&queue().0);
        // (The batch still being read counts too: the menu must not open before it is queued.)
        let (waiting, stuck) = (q.first_waiting(now) + usize::from(super::batch::reading()), q.stuck(now).map(|s| format!("{:016x} {:016x}", s[0], s[1])).collect::<Vec<_>>());
        let all = q.waiting();
        drop(q);
        let ended = lock(&HOLD).as_mut().and_then(|h| h.look(waiting, now));
        let made = FIRST[1].load(Ordering::Relaxed);
        if let Some(took) = ended {
            HELD.store(false, Ordering::Relaxed);
            tracing::info!(made, seconds = took.as_secs_f32(), left_beside_the_game = all, not_waited_for = %stuck.join(", "), "lgx pso: the menu takes input");
            drawn::report();
        } else if said.elapsed().as_secs() >= 5 {
            said = now;
            tracing::info!(made, waiting, "lgx pso: the menu is held until its pipelines are made");
        }
    }
}

thread_local! {
    static WORKER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Pipelines made on a title thread at a draw or dispatch: not queued at creation, or for other targets than the
/// description names (the prewarm's misses).
static LATE: AtomicU64 = AtomicU64::new(0);

fn work(rest: bool) {
    WORKER.set(true);
    let (m, cv) = queue();
    let mut low = false;
    loop {
        let e = {
            let mut q = lock(m);
            loop {
                if let Some(e) = q.pop(rest, std::time::Instant::now()) {
                    break e;
                }
                q = cv.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };
        if low == e.first {
            low = !e.first;
            use windows_sys::Win32::System::Threading as th;
            let p = if low { th::THREAD_PRIORITY_BELOW_NORMAL } else { th::THREAD_PRIORITY_NORMAL };
            // SAFETY: this thread's own handle.
            unsafe { th::SetThreadPriority(th::GetCurrentThread(), p) };
        }
        e.job.run();
        lock(m).done(&e.set, e.first);
        ALL[1].fetch_add(1, Ordering::Relaxed);
        if e.first {
            FIRST[1].fetch_add(1, Ordering::Relaxed);
        }
        cv.notify_all();
    }
}

/// Queues `job`; whether in the first lane.
fn push(job: Job, set: Set, wanted: bool) -> bool {
    let first = wanted
        || match hold_for() {
            HoldFor::All => true,
            HoldFor::None => false,
            HoldFor::Listed => lock(lists()).has(&set),
        };
    workers();
    ALL[0].fetch_add(1, Ordering::Relaxed);
    if first {
        FIRST[0].fetch_add(1, Ordering::Relaxed);
        let mut hold = lock(&HOLD);
        let hold = hold.get_or_insert_default();
        hold.begin(std::time::Instant::now());
        HELD.store(hold.held(), Ordering::Relaxed);
    }
    let (m, cv) = queue();
    lock(m).push(Entry { job, set, first }, wanted);
    cv.notify_all();
    first
}

/// Only what play is known to ask for is made ahead. The title creates every form a material could take and draws
/// with few: the rest, over 30,000, was made beside the game for nothing. A draw that asks for one of those has it made
/// then, and this PC's list names it for the next start.
pub const LISTED_ONLY: &str = "LGX_LISTED_ONLY";

fn listed_only() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(LISTED_ONLY) && hold_for() == HoldFor::Listed)
}

/// Whether pipelines of `programs` are made from their creation on: those play is known to ask for always, the others
/// if none of them is for later (and not at all with [`LISTED_ONLY`]).
fn from_creation(programs: &[Hash; 2], set: &Set) -> bool {
    lock(lists()).has(set) || !listed_only() && super::admit::at_creation(if set[1] == 0 { &programs[..1] } else { programs })
}

/// The title created a pipeline: it is queued, and one of those the title is held for that comes after the menu is
/// kept for the next start's menu ([`super::batch`]).
pub fn created(p: &Parsed<'_>) {
    super::batch::start(USED_FILE.get().and_then(|f| f.parent()).map(Into::into));
    let after_menu = !holding_input() && !super::batch::reading();
    if make_ahead(&p.template) && after_menu {
        super::batch::note(&p.template, &p.programs);
    }
}

/// A pipeline of `template` is made by a worker if admitted ([`from_creation`]), a graphics one for the targets and
/// topology its description names ([`template_targets`]); once for each content. Whether it is now queued as one the
/// title is held for.
pub fn make_ahead(template: &Template) -> bool {
    static QUEUED: Mutex<Option<HashSet<Hash>>> = Mutex::new(None);
    let (what, programs, id) = match template {
        Template::Graphics(t) => {
            let vertex = match t.vertex {
                VertexStage::Vs(h) | VertexStage::Ms(h) => h,
            };
            ("graphics", [vertex, t.ps], description(t))
        }
        Template::Compute(c) => ("compute", [c.cs, [0; 32]], c.cs),
    };
    let set = programs.map(|p| name(&p));
    let named = if matches!(template, Template::Compute(_)) { &programs[..1] } else { &programs[..] };
    if !super::admit::admitted(what, named) || !from_creation(&programs, &set) || !lock(&QUEUED).get_or_insert_default().insert(id) {
        return false;
    }
    let job = match template {
        Template::Graphics(t) => {
            let targets = template_targets(t);
            if t.samples == 1 && t.ps != [0; 32] && super::door::quad_word().is_some()
                && MASKED.get().is_some_and(|keys| lock(keys).contains(&id))
            {
                push(Job::Graphics(Box::new(*t), Targets { masked: true, ..targets }), set, false);
            }
            Job::Graphics(Box::new(*t), targets)
        }
        Template::Compute(c) => Job::Compute(c.cs),
    };
    push(job, set, false)
}

/// What tells one graphics description from another: all of its content that [`make_graphics`] reads.
pub(super) fn description(t: &GraphicsTemplate) -> Hash {
    let depth_bias = match biased(t) {
        false => Default::default(),
        true if bias_at_draw() => template::DepthBias { bias: 1, ..Default::default() },
        true => t.depth_bias,
    };
    let t = GraphicsTemplate { flags: 0, quality: 0, strip_cut: 0, depth_bias, ..*t };
    *blake3::hash(&super::batch::graphics_bytes(&t)).as_bytes()
}

/// The topology class a pipeline is made for: the list of its kind. The list or strip a draw uses is set at the
/// draw (dynamic state), so a pipeline serves both.
pub fn topology_class(t: vk::PrimitiveTopology) -> vk::PrimitiveTopology {
    use vk::PrimitiveTopology as P;
    match t {
        P::POINT_LIST => P::POINT_LIST,
        P::LINE_LIST | P::LINE_STRIP => P::LINE_LIST,
        _ => P::TRIANGLE_LIST,
    }
}

/// The targets a description names: its render target formats up to the last one set, its depth format, its
/// topology type's class; a rectangle list (19) in its rectangle form.
pub fn template_targets(t: &GraphicsTemplate) -> Targets {
    let n = t.rtv.iter().rposition(|&f| f != 0).map_or(0, |i| i + 1);
    let fmt = |f: u8| if f == 0 { vk::Format::UNDEFINED } else { crate::tex::image::target_format(u32::from(f)) };
    let topology = match t.topology {
        1 => vk::PrimitiveTopology::POINT_LIST,
        2 => vk::PrimitiveTopology::LINE_LIST,
        _ => vk::PrimitiveTopology::TRIANGLE_LIST,
    };
    let colour = std::array::from_fn(|i| if i < n { fmt(t.rtv[i]) } else { vk::Format::UNDEFINED });
    Targets { colour, n: n as u8, depth: fmt(t.dsv), topology, rect: t.topology == 19, masked: false }
}

/// Holds the calling title thread until the pipelines of the first lane are made: called where the title waits for
/// its own pipeline jobs (`frame_render_phases_create`), which create its second batch after the menu. The watchdog
/// is fed meanwhile ([`feed_watchdog_at`]).
pub fn wait_until_all_made() {
    let began = std::time::Instant::now();
    HOLDING.store(true, Ordering::Relaxed);
    let (m, cv) = queue();
    let mut said = began;
    let mut q = lock(m);
    let at_start = q.first_waiting(began);
    loop {
        let waiting = q.first_waiting(std::time::Instant::now());
        if waiting == 0 {
            break;
        }
        q = cv.wait_timeout(q, std::time::Duration::from_millis(250)).unwrap_or_else(|e| e.into_inner()).0;
        if said.elapsed().as_secs() >= 5 {
            said = std::time::Instant::now();
            tracing::info!(waiting, "lgx pso: the title is held until its pipelines are made");
        }
    }
    let left_beside_the_game = q.waiting();
    drop(q);
    HOLDING.store(false, Ordering::Relaxed);
    tracing::info!(
        at_start,
        made = FIRST[1].load(Ordering::Relaxed),
        left_beside_the_game,
        made_at_draws = LATE.load(Ordering::Relaxed),
        seconds = began.elapsed().as_secs_f32(),
        "lgx pso: the pipelines play asks for are made; the title goes on"
    );
}

/// The title's watchdog heartbeat is at `at`: while pipelines are queued or a title thread is held for them, it is
/// advanced every half second (the title's start maps its pool for long stretches beside the workers; LumeGX
/// `make.rs:896-934`).
pub fn feed_watchdog_at(at: usize) {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new().name("lgx watchdog feed".into()).spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_millis(500));
                if held() || FIRST[1].load(Ordering::Relaxed) < FIRST[0].load(Ordering::Relaxed) {
                    // SAFETY: the title's heartbeat for this build (`larp_loader::watchdog_heartbeat`), an aligned
                    // 8-byte value in its mapped data; the title only stores times there and compares them.
                    unsafe { (*(at as *const AtomicU64)).fetch_add(1, Ordering::Relaxed) };
                }
            }
        });
    });
}

fn no_translation(what: std::fmt::Arguments<'_>) {
    bump(Counter::NoTranslation);
    // The first ones where a run's log shows them, the rest for a debug log.
    static SAID: AtomicU64 = AtomicU64::new(0);
    if SAID.fetch_add(1, Ordering::Relaxed) < 64 {
        tracing::info!("lgx pso: no pipeline: {what}");
    } else {
        tracing::debug!("lgx pso: no pipeline: {what}");
    }
}

/// Whether the converter's code (without `LGX_SPIRV`) is for this card. It is RDNA4 code: on any other card it must not run.
fn converted(host: &crate::host::Host) -> bool {
    let card = host.dev.caps.card.generation;
    let fits = card == Some(lgx_vk::card::Generation::Gfx12);
    if !fits {
        no_translation(format_args!("without LGX_SPIRV=1 the programs become RDNA4 code, and this card is {card:?}"));
    }
    fits
}

/// `made`, noted as used unless a worker asked. `id`: with [`drawn::KEEP_DRAWN`].
fn used(compute: bool, id: Option<drawn::Id>, made: Result<&'static Made, Missing>) -> Result<&'static Made, Missing> {
    if let Ok(m) = made
        && !WORKER.get()
        && !m.used.load(Ordering::Relaxed)
        && !m.used.swap(true, Ordering::Relaxed)
    {
        note_used(compute, m);
        if let Some(id) = id {
            drawn::note_drawn(id);
        }
    }
    made
}

/// The compute pipeline of program `cs`, made at its first use. Takes the tables' lock: a dispatch asks through its
/// pipeline's [`Answers`].
pub fn compute(cs: &Hash) -> Result<&'static Made, Missing> {
    let id = (drawn::on() && !WORKER.get()).then(|| drawn::compute_id(cs));
    if super::spirv::on() && !WORKER.get() {
        let made = asked(|t| &mut t.compute, *cs, DISPATCH_WAITS, || {
            if !super::admit::admitted("compute", &[*cs]) {
                return false;
            }
            LATE.fetch_add(1, Ordering::Relaxed);
            push(Job::Compute(*cs), [name(cs), 0], true);
            super::batch::learned_compute(*cs);
            true
        });
        return used(true, id, made);
    }
    let made = made_once(|t| &mut t.compute, *cs, || {
        if !WORKER.get() {
            LATE.fetch_add(1, Ordering::Relaxed);
        }
        make_compute(cs)
    });
    used(true, id, made.ok_or(Missing::Never))
}

fn make_compute(cs: &Hash) -> Option<Made> {
    if !super::admit::admitted("compute", &[*cs]) {
        return None;
    }
    let host = crate::host::vk()?;
    let Some(prog) = programs().get(cs) else {
        no_translation(format_args!("compute program not known"));
        return None;
    };
    let StageIo::Cs(io) = &prog.io else {
        no_translation(format_args!("compute program without compute inputs"));
        return None;
    };
    if super::spirv::on() {
        super::simple::made(cs);
        let container = super::spirv::container(cs)?;
        let pipeline = super::spirv::compute(host, &container);
        let pipeline = pipeline.map_err(|e| no_translation(format_args!("compute {}: {e}", index_name(cs)))).ok()?;
        return Some(made_of(pipeline, true, COMPUTE_WORDS, &[&prog], [*cs, [0; 32]]));
    }
    if !converted(host) {
        return None;
    }
    // A wave64 group under 64 threads runs in a 64x1x1 wave64 carrier: lgx-isa masks the extra lanes (the driver
    // would give a smaller group a wave32 frame).
    let small = prog.wave64 && io.threads.iter().product::<u32>() < 64;
    let local_size = if small { [64, 1, 1] } else { io.threads.map(|t| t as u16) };
    let iface = Interface { push_dwords: COMPUTE_PUSH, local_size, wave64: prog.wave64, ..Default::default() };
    let key = CarrierKey { set: StageSet::Compute, iface, state: None };
    let carrier = host.pipelines.carrier(&key).map_err(|e| no_translation(format_args!("carrier: {e}"))).ok()?;
    let frame = carrier.frame(Stage::Compute)?;
    let t = lgx_isa::translate(&prog, frame).map_err(|e| no_translation(format_args!("translate: {e}"))).ok()?;
    let pipeline = host.pipelines.make_pipeline(&carrier, &[(Stage::Compute, &t)]).map_err(|e| no_translation(format_args!("pipeline: {e}"))).ok()?;
    Some(made_of(pipeline, false, COMPUTE_PUSH, &[&prog], [*cs, [0; 32]]))
}

/// The index's name of a program, for the log.
fn index_name(h: &Hash) -> String {
    super::admit::name_of(h).unwrap_or_else(|| "-".into())
}

/// A pipeline with what `programs` read of its user data.
fn made_of(pipeline: Pipeline, spirv: bool, push: u8, programs: &[&NativeProgram], names: [Hash; 2]) -> Made {
    MADE.fetch_add(1, Ordering::Relaxed);
    let (mut pointers, mut heaps, mut images, mut buffers) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for p in programs {
        pointers_of(p, &mut pointers);
        heaps_of(p, &mut heaps);
        images_of(p, &mut images);
        buffers_of(p, &mut buffers);
    }
    let threads = match programs.first().map(|p| &p.io) {
        Some(StageIo::Cs(io)) => io.threads,
        _ => [0; 3],
    };
    let by_threads = spirv && super::admit::name(&names[0]).is_some_and(super::builder::by_threads);
    // (None given: a program of the layer's own in place of the title's.)
    let stores = programs.is_empty() || programs.iter().zip(&names).any(|(p, h)| stores_images(p, h));
    Made { pipeline, stream: None, threads, by_threads, spirv, push, pointers, heaps, images, buffers, stores, names, given: Default::default(), used: AtomicBool::new(false) }
}

/// The graphics pipeline of description `t` for `targets`, made at its first use. Takes the tables' lock: a draw asks
/// through its pipeline's [`Answers`].
pub fn graphics(t: &GraphicsTemplate, targets: &Targets) -> Result<&'static Made, Missing> {
    if super::spirv::on() && !WORKER.get() {
        let id = description(t);
        if targets.masked && lock(MASKED.get_or_init(Mutex::default)).insert(id) {
            lock(&USED_NEW).push_str(&format!("q {}\n", blake3::Hash::from(id).to_hex()));
        }
        let kept_as = drawn::on().then(|| drawn::graphics_id(&id, targets));
        // One that was not made at the start is asked for by its first draw, and comes from the store: no draw goes on
        // without it, whatever `LGX_DRAW_WAIT` says.
        let patience = if kept_as.as_ref().is_some_and(drawn::may_be_late) { DISPATCH_WAITS } else { draw_waits() };
        let made = asked(|t| &mut t.graphics, (id, *targets), patience, || {
            let vertex = match t.vertex {
                VertexStage::Vs(h) | VertexStage::Ms(h) => h,
            };
            if !super::admit::admitted("graphics", &[vertex, t.ps]) {
                return false;
            }
            LATE.fetch_add(1, Ordering::Relaxed);
            tracing::debug!(?targets, described = ?template_targets(t), "lgx pso: a pipeline first asked for at its draw");
            push(Job::Graphics(Box::new(*t), *targets), [name(&vertex), name(&t.ps)], true);
            true
        });
        return used(false, kept_as, made);
    }
    let made = made_once(|t| &mut t.graphics, (description(t), *targets), || {
        if !WORKER.get() {
            LATE.fetch_add(1, Ordering::Relaxed);
            tracing::debug!(?targets, described = ?template_targets(t), "lgx pso: a pipeline made at its draw");
        }
        make_graphics(t, targets)
    });
    // (Not from SPIR-V, or a worker: [`drawn::on`] has no use for it.)
    used(false, None, made.ok_or(Missing::Never))
}

/// Card blend of a packed title blend word (`template::pack_blend`): D3D12 blend factors and operations.
fn blend_of(w: u32) -> Blend {
    let f = |v: u32| match v {
        1 => vk::BlendFactor::ZERO,
        2 => vk::BlendFactor::ONE,
        3 => vk::BlendFactor::SRC_COLOR,
        4 => vk::BlendFactor::ONE_MINUS_SRC_COLOR,
        5 => vk::BlendFactor::SRC_ALPHA,
        6 => vk::BlendFactor::ONE_MINUS_SRC_ALPHA,
        7 => vk::BlendFactor::DST_ALPHA,
        8 => vk::BlendFactor::ONE_MINUS_DST_ALPHA,
        9 => vk::BlendFactor::DST_COLOR,
        10 => vk::BlendFactor::ONE_MINUS_DST_COLOR,
        11 => vk::BlendFactor::SRC_ALPHA_SATURATE,
        14 => vk::BlendFactor::CONSTANT_COLOR,
        15 => vk::BlendFactor::ONE_MINUS_CONSTANT_COLOR,
        16 => vk::BlendFactor::SRC1_COLOR,
        17 => vk::BlendFactor::ONE_MINUS_SRC1_COLOR,
        18 => vk::BlendFactor::SRC1_ALPHA,
        19 => vk::BlendFactor::ONE_MINUS_SRC1_ALPHA,
        _ => vk::BlendFactor::ONE,
    };
    let op = |v: u32| match v {
        2 => vk::BlendOp::SUBTRACT,
        3 => vk::BlendOp::REVERSE_SUBTRACT,
        4 => vk::BlendOp::MIN,
        5 => vk::BlendOp::MAX,
        _ => vk::BlendOp::ADD,
    };
    Blend {
        enable: w & 1 != 0,
        src_color: f((w >> 2) & 31),
        dst_color: f((w >> 7) & 31),
        color_op: op((w >> 12) & 7),
        src_alpha: f((w >> 15) & 31),
        dst_alpha: f((w >> 20) & 31),
        alpha_op: op((w >> 25) & 7),
        write_mask: vk::ColorComponentFlags::from_raw(w >> 28),
    }
}

fn compare_of(func: u32) -> vk::CompareOp {
    // D3D12_COMPARISON_FUNC - 1 (packed): never, less, equal, less-equal, greater, not-equal, greater-equal, always.
    vk::CompareOp::from_raw(func as i32)
}

/// Card form of a title stencil face (D3D12 operations and comparisons are Vulkan's plus one; 0, none given: keep,
/// always).
fn face_of(f: &super::template::Face) -> StencilFace {
    let op = |v: i32| vk::StencilOp::from_raw((v - 1).clamp(0, 7));
    let compare = if (1..=8).contains(&f.func) { vk::CompareOp::from_raw(f.func - 1) } else { vk::CompareOp::ALWAYS };
    StencilFace { fail: op(f.fail), depth_fail: op(f.depth_fail), pass: op(f.pass), compare, read: f.read, write: f.write }
}

/// What `t` asks for of the state few do; whether it draws edges only.
pub fn asks_for(t: &GraphicsTemplate) -> (Rare, bool) {
    let rare = Rare {
        depth_bounds: t.depth_stencil & 1 << 6 != 0,
        sample_mask: (t.sample_mask != u32::MAX).then_some(t.sample_mask),
        alpha_to_coverage: t.rasterizer & 1 << 15 != 0,
        bias_at_draw: false,
    };
    (rare, t.rasterizer & 1 == 0)
}

/// What of it a card pipeline over depth of `depth` gets: with `LGX_ALL_STATE`, all the card can do.
fn given(t: &GraphicsTemplate, depth: vk::Format, caps: &lgx_vk::device::Caps) -> (Rare, bool) {
    let bias_at_draw = bias_at_draw() && super::spirv::on() && biased(t);
    if !all_state() {
        static BOUNDS: OnceLock<bool> = OnceLock::new();
        let depth_bounds = *BOUNDS.get_or_init(|| larp_core::switch::on("LGX_DEPTH_BOUNDS"))
            && super::spirv::on() && caps.depth_bounds && depth != vk::Format::UNDEFINED && asks_for(t).0.depth_bounds;
        return (Rare { depth_bounds, bias_at_draw, ..Default::default() }, false);
    }
    let (mut rare, edges) = asks_for(t);
    rare.bias_at_draw = bias_at_draw;
    rare.depth_bounds &= caps.depth_bounds && depth != vk::Format::UNDEFINED;
    (rare, edges && caps.wireframe)
}

fn make_graphics(t: &GraphicsTemplate, targets: &Targets) -> Option<Made> {
    let vertex = match t.vertex {
        VertexStage::Vs(h) | VertexStage::Ms(h) => h,
    };
    if !super::admit::admitted("graphics", &[vertex, t.ps]) {
        return None;
    }
    let host = crate::host::vk()?;
    let (vs, mesh) = match t.vertex {
        VertexStage::Vs(h) => (h, false),
        VertexStage::Ms(h) => (h, true),
    };
    if t.dhg.iter().any(Option::is_some) {
        no_translation(format_args!("tessellation and geometry stages"));
        return None;
    }
    let Some(vprog) = programs().get(&vs) else {
        no_translation(format_args!("vertex program not known"));
        return None;
    };
    let pprog = (t.ps != [0; 32]).then(|| programs().get(&t.ps)).flatten();
    let mut local_size = Interface::default().local_size;
    if mesh {
        // (An amplification stage's pair has a key no program answers to: refused above.)
        let StageIo::Ms(io) = &vprog.io else {
            no_translation(format_args!("mesh program without mesh limits"));
            return None;
        };
        // The driver's limits: 128 lanes a group, 256 vertices and primitives.
        if io.topology != 2 || io.lds_bytes != 0 || !(1..=128).contains(&io.threads) || !(1..=256).contains(&io.max_vertices) || !(1..=256).contains(&io.max_primitives) {
            no_translation(format_args!("mesh limits {} lanes, {} vertices, {} primitives, topology {}, {} bytes", io.threads, io.max_vertices, io.max_primitives, io.topology, io.lds_bytes));
            return None;
        }
        local_size = [io.threads as u16, io.max_vertices as u16, io.max_primitives as u16];
    } else if !matches!(vprog.stage, HwStage::Vs | HwStage::Gs | HwStage::Es) {
        no_translation(format_args!("vertex-side program of stage {:?}", vprog.stage));
        return None;
    }
    let ps_inputs = match pprog.as_deref().map(|p| &p.io) {
        Some(StageIo::Ps { input_addr, .. }) => lgx_isa::frame::PsInputs::carrier_ena(*input_addr),
        _ => 0,
    };
    let ps_stores = pprog.as_deref().is_some_and(|p| targets.colours().is_empty() || p.used.iter().any(|u| matches!(u.kind, larp_shader::native::ResourceType::Uav)));
    // `DB_SHADER_CONTROL`: DEPTH_BEFORE_SHADER, and no depth, stencil or mask export that would come too late for it.
    let ps_early = matches!(pprog.as_deref().map(|p| &p.io), Some(StageIo::Ps { db_shader_control: c, .. }) if c & 1 << 12 != 0 && c & (0b111 | 1 << 8) == 0);
    let (set, first, push) = if mesh { (StageSet::MeshPs, Stage::Mesh, MESH_PUSH) } else { (StageSet::VsPs, Stage::Vertex, GRAPHICS_PUSH) };
    let topology = targets.topology;
    let cull = match (t.rasterizer >> 2) & 3 {
        1 => vk::CullModeFlags::FRONT,
        2 => vk::CullModeFlags::BACK,
        _ => vk::CullModeFlags::NONE,
    };
    let ds = t.depth_stencil;
    let given = given(t, targets.depth, &host.dev.caps);
    let state = GraphicsState {
        topology,
        cull,
        front_ccw: t.rasterizer & (1 << 4) != 0,
        wireframe: given.1,
        targets: targets.colours().iter().enumerate().map(|(i, &f)| (f, blend_of(t.blend[i]))).collect(),
        depth_format: targets.depth,
        depth_test: ds & 1 != 0 && targets.depth != vk::Format::UNDEFINED,
        depth_write: ds & 2 != 0 && targets.depth != vk::Format::UNDEFINED,
        depth_compare: compare_of((ds >> 2) & 7),
        stencil: (ds & (1 << 5) != 0 && has_stencil(targets.depth)).then(|| [face_of(&t.stencil[0]), face_of(&t.stencil[1])]),
        depth_bias: (biased(t) && !given.0.bias_at_draw).then(|| DepthBias::new(t.depth_bias.bias as f32, t.depth_bias.clamp, t.depth_bias.slope)),
        depth_clip: t.rasterizer & (1 << 5) != 0,
        conservative: {
            let plain = larp_core::switch::on(CABLES_PLAIN);
            if vs.starts_with(&CABLES) {
                tracing::info!(asked = conservative(t.rasterizer, &vs, false), made = conservative(t.rasterizer, &vs, plain), "lgx pso: the cable mesh pipeline, conservative rasterization");
            }
            conservative(t.rasterizer, &vs, plain)
        },
        samples: t.samples.max(1),
        rare: given.0,
    };
    let mut programs: Vec<&NativeProgram> = vec![&vprog];
    programs.extend(pprog.as_deref());
    if super::spirv::on() {
        if t.ps != [0; 32] && pprog.is_none() {
            no_translation(format_args!("pixel program not known"));
            return None;
        }
        let first = super::spirv::container(&vs)?;
        let pixel = if pprog.is_some() { Some(super::spirv::container(&t.ps)?) } else { None };
        let layout = super::template::input_layout(&t.input);
        let mut g = super::spirv::Graphics { first: &first, mesh, pixel: pixel.as_deref(), layout: layout.as_ref().map_or(&[], |l| &l.elements), rect: targets.rect, masked: targets.masked };
        g.masked &= super::door::masks(host, &g);
        let pipeline = super::door::in_code(host, &g, &state).unwrap_or_else(|| super::spirv::graphics(host, &g, &state));
        let pipeline = pipeline.and_then(|p| Ok((p, super::spirv::half(host, &g)?)));
        let (pipeline, stream) = pipeline.map_err(|e| no_translation(format_args!("graphics {} {}: {e}", index_name(&vs), index_name(&t.ps)))).ok()?;
        return Some(Made { given, stream, ..made_of(pipeline, true, GRAPHICS_WORDS, &programs, [vs, t.ps]) });
    }
    if !converted(host) {
        return None;
    }
    // The attribute count settles in two passes: the translation reports what it exports (vertex) or reads (pixel).
    let mut attrs = 1u8;
    for _ in 0..3 {
        let key = CarrierKey { set, iface: Interface { push_dwords: push, attributes: attrs, ps_inputs, ps_stores, ps_early: ps_stores && ps_early, local_size, ..Default::default() }, state: Some(state.clone()) };
        let carrier = host.pipelines.carrier(&key).map_err(|e| no_translation(format_args!("carrier: {e}"))).ok()?;
        let vframe = carrier.frame(first)?;
        let tv = if targets.rect { lgx_isa::translate_rect_list(&vprog, vframe) } else { lgx_isa::translate(&vprog, vframe) };
        let tv = tv.map_err(|e| no_translation(format_args!("translate vs: {e}"))).ok()?;
        let tp = match &pprog {
            Some(p) => lgx_isa::translate(p, carrier.frame(Stage::Pixel)?).map_err(|e| no_translation(format_args!("translate ps: {e}"))).ok()?,
            None => {
                let f = carrier.frame(Stage::Pixel)?;
                Translated { code: f.template.code.clone(), sgprs: f.sgprs, vgprs: f.vgprs, ..Default::default() }
            }
        };
        let want = tv.uses.attributes.max(if pprog.is_some() { tp.uses.interp_attrs } else { 0 }).max(1);
        if want != attrs {
            attrs = want;
            continue;
        }
        let pipeline = host
            .pipelines
            .make_pipeline(&carrier, &[(first, &tv), (Stage::Pixel, &tp)])
            .map_err(|e| no_translation(format_args!("pipeline: {e}")))
            .ok()?;
        return Some(Made { given, ..made_of(pipeline, false, push, &programs, [vs, t.ps]) });
    }
    no_translation(format_args!("attribute count did not settle"));
    None
}

#[cfg(test)]
mod queue_tests {
    use super::*;

    /// A draw asks for its pipeline once and waits once; the ones after it go on without it until a worker has made
    /// it; one that is refused is never asked for again.
    #[test]
    fn a_draw_waits_once_for_a_pipeline_the_driver_is_long_at() {
        let pick: fn(&mut Tables) -> &mut HashMap<Hash, Slot> = |t| &mut t.compute;
        let (slow, refused, times) = ([0xA5; 32], [0xA6; 32], std::cell::Cell::new(0));
        let ask = |k, wait| {
            let began = Instant::now();
            let got = asked(pick, k, Duration::from_millis(wait), || {
                times.set(times.get() + 1);
                k == slow
            });
            (got.map(|_| ()), began.elapsed())
        };
        let totals = &crate::counters::COUNTERS;
        let before = (totals.total(Counter::PsoWaitUs), totals.total(Counter::PsoMisses));
        let (got, took) = ask(slow, 60);
        assert!(totals.total(Counter::PsoWaitUs) >= before.0 + 40_000);
        assert!(totals.total(Counter::PsoMisses) > before.1);
        assert!(got == Err(Missing::NotYet) && took >= Duration::from_millis(60));
        let (release, held) = std::sync::mpsc::channel::<()>();
        let worker = std::thread::spawn(move || {
            made_once(pick, slow, || {
                held.recv().unwrap();
                None
            })
        });
        while !matches!(lock(&tables().0).compute.get(&slow), Some(Slot::Making(Some(_)))) {
            std::thread::yield_now();
        }
        let (got, took) = ask(slow, 60);
        assert!(got == Err(Missing::NotYet) && took < Duration::from_millis(40), "{took:?}: no second wait");
        release.send(()).unwrap();
        assert!(worker.join().unwrap().is_none());
        assert_eq!((ask(slow, 60).0, times.get()), (Err(Missing::Never), 1));
        assert_eq!((ask(refused, 60).0, ask(refused, 60).0, times.get()), (Err(Missing::Never), Err(Missing::Never), 2));
    }

    /// A thousand draws of a refused pipeline ask the tables once, and so do those of one that is not made yet while
    /// nothing is finished; its answer is asked for again once something is, and for each set of targets of its own.
    #[test]
    fn answers_are_kept_with_the_pipeline() {
        let asks = std::cell::Cell::new(0);
        let answer = |with| {
            asks.set(asks.get() + 1);
            Err::<&'static Made, _>(with)
        };
        let one = Targets { colour: [vk::Format::R8G8B8A8_UNORM; 8], n: 1, ..Default::default() };
        let two = Targets { n: 2, ..one };
        let refused = Answers::default();
        for _ in 0..1000 {
            let ask = || asked(|t| &mut t.compute, [0xA7; 32], Duration::ZERO, || answer(Missing::Never).is_ok());
            assert_eq!(refused.get(&one, ask).map(|_| ()), Err(Missing::Never));
        }
        assert_eq!(asks.replace(0), 1, "the tables");
        for finished in [5, 6] {
            for _ in 0..1000 {
                assert_eq!(refused.get_at(&two, finished, || answer(Missing::NotYet)).map(|_| ()), Err(Missing::NotYet));
            }
        }
        assert_eq!(asks.replace(0), 2, "once each time something was finished");
        for finished in 7..1007 {
            assert_eq!(refused.get_at(&two, finished, || answer(Missing::Never)).map(|_| ()), Err(Missing::Never));
            assert_eq!(refused.get_at(&one, finished, || answer(Missing::NotYet)).map(|_| ()), Err(Missing::Never));
        }
        assert_eq!(asks.get(), 1, "a refusal is the last word");
    }

    /// What a pipeline holds of the card, and that one passed over at the start is there for its first draw. `LGX_CACHE` is a
    /// copy of a run's cache folder, without `drawn-pipelines.txt`; `LGX_EVERY`: of its menu batch every how many. The first
    /// run makes them and draws with a quarter; the second passes over the others, then draws with all.
    #[test]
    #[ignore = "needs a copy of a run's cache folder, and to be run twice"]
    fn what_no_draw_asked_for_is_passed_over_and_there_for_its_first_draw() {
        let (Some(host), Some(dir)) = (crate::host::vk(), crate::pso::cache::dir()) else { return println!("skipped") };
        assert!(drawn::on() && lgx_vk::store::log().is_some(), "set LGX_SPIRV, LGX_KEEP_DRAWN, LGX_PIPELINE_STORE and LGX_EARLY_KEYS");
        use_dir(dir.clone());
        let used = || host.dev.heap_budgets().iter().filter(|h| h.2).map(|h| h.0).sum::<u64>();
        let made = || lgx_vk::ledger::PIPELINES.load(Ordering::Relaxed);
        let done = || while ALL[1].load(Ordering::Relaxed) < ALL[0].load(Ordering::Relaxed) { std::thread::sleep(Duration::from_millis(20)) };
        let every = std::env::var("LGX_EVERY").ok().and_then(|v| v.parse().ok()).unwrap_or(10usize).max(1);
        let (mut seen, mut all) = (0usize, Vec::new());
        // (The programs come before the pipelines: nothing is made, and the budget read, until all are known.)
        super::super::batch::each(&dir, |p| {
            p.programs.iter().for_each(|&program| programs().enqueue(program));
            if seen.is_multiple_of(every) {
                all.push(p.template);
            }
            seen += 1;
        });
        let (before, none) = (used(), made());
        all.iter().for_each(|t| _ = make_ahead(t));
        done();
        let (bytes, n) = (used().saturating_sub(before), made() - none);
        let passed = drawn::passed();
        println!("{} descriptions: {n} pipelines made in {} MiB of the card ({:.1} KiB each), {passed} passed over", all.len(), bytes >> 20, bytes as f64 / 1024.0 / n.max(1) as f64);
        let step = if passed == 0 { 4 } else { 1 };
        let (mut slowest, mut whole, mut there) = (Duration::ZERO, Duration::ZERO, 0);
        for t in all.iter().step_by(step) {
            let began = Instant::now();
            let got = match t {
                Template::Compute(c) => compute(&c.cs),
                Template::Graphics(t) => graphics(t, &template_targets(t)),
            };
            let took = began.elapsed();
            (slowest, whole, there) = (slowest.max(took), whole + took, there + usize::from(got.is_ok()));
            assert_ne!(got.map(|_| ()), Err(Missing::NotYet), "a draw without its pipeline");
        }
        println!("{there} drawn with; {whole:?} in all, {slowest:?} the slowest; {} pipelines made by now", made() - none);
        drawn::save();
        lgx_vk::store::log().unwrap().settle();
    }

    /// The title's stencil face (D3D12 numbers) in the card's terms; one with nothing given keeps and always passes.
    #[test]
    fn only_the_cables_lose_conservative_rasterization() {
        let mut cables = [7u8; 32];
        cables[..8].copy_from_slice(&CABLES);
        assert!(conservative(1 << 8, &cables, false));
        assert!(!conservative(1 << 8, &cables, true));
        assert!(conservative(1 << 8, &[7; 32], true));
        assert!(!conservative(0, &[7; 32], false));
    }

    #[test]
    fn stencil_faces() {
        use vk::{CompareOp as C, StencilOp as O};
        let f = face_of(&crate::pso::template::Face { fail: 1, depth_fail: 2, pass: 3, func: 6, read: 0x80, write: 0x7f });
        assert_eq!(f, StencilFace { fail: O::KEEP, depth_fail: O::ZERO, pass: O::REPLACE, compare: C::NOT_EQUAL, read: 0x80, write: 0x7f });
        let wrap = face_of(&crate::pso::template::Face { fail: 6, depth_fail: 7, pass: 8, func: 8, ..Default::default() });
        assert_eq!((wrap.fail, wrap.depth_fail, wrap.pass, wrap.compare), (O::INVERT, O::INCREMENT_AND_WRAP, O::DECREMENT_AND_WRAP, C::ALWAYS));
        let none = face_of(&Default::default());
        assert_eq!((none.pass, none.compare), (O::KEEP, C::ALWAYS));
    }

    /// The state few ask for is read where the template packs it.
    #[test]
    fn quad_variants_follow_exact_descriptions() {
        let id = blake3::hash(b"masked");
        let text = format!("q {id}\nq broken\nq {id}\ng 0123456789abcdef\n");
        assert_eq!(masked_keys(&text), HashSet::from([*id.as_bytes()]));
        let mut regular = Sets::default();
        regular.read(&text);
        assert_eq!(regular.len(), 1);
    }

    #[test]
    fn rare_state_is_read_from_the_template() {
        let mut t: GraphicsTemplate = unsafe { std::mem::zeroed() };
        t.vertex = VertexStage::Vs([1; 32]);
        (t.rasterizer, t.sample_mask) = (1, u32::MAX);
        assert_eq!(asks_for(&t), (Rare::default(), false));
        (t.rasterizer, t.sample_mask, t.depth_stencil) = (1 << 15, 0, 1 << 6);
        assert_eq!(asks_for(&t), (Rare { depth_bounds: true, sample_mask: Some(0), alpha_to_coverage: true, bias_at_draw: false }, true));
    }

    /// A description's targets: formats up to the last one set (a gap stays undefined), its depth, its topology
    /// type's list, the rectangle form for type 19; strips and lists of a kind share a class.
    #[test]
    fn described_targets_and_classes() {
        let mut t: GraphicsTemplate = unsafe { std::mem::zeroed() };
        t.vertex = VertexStage::Vs([1; 32]);
        t.rtv = [28, 0, 10, 0, 0, 0, 0, 0];
        t.dsv = 40;
        t.topology = 3;
        let k = template_targets(&t);
        assert_eq!(k.colours().len(), 3);
        assert_eq!(k.colour[1], vk::Format::UNDEFINED);
        assert_eq!(k.colour[0], crate::tex::image::vk_format(28));
        assert_eq!(k.depth, crate::tex::image::vk_format(40));
        assert_eq!((k.topology, k.rect), (vk::PrimitiveTopology::TRIANGLE_LIST, false));
        t.topology = 19;
        assert!(template_targets(&t).rect);
        t.rtv = [0; 8];
        assert!(template_targets(&t).colours().is_empty());
        assert_eq!(topology_class(vk::PrimitiveTopology::TRIANGLE_STRIP), vk::PrimitiveTopology::TRIANGLE_LIST);
        assert_eq!(topology_class(vk::PrimitiveTopology::LINE_STRIP), vk::PrimitiveTopology::LINE_LIST);
        assert_eq!(topology_class(vk::PrimitiveTopology::POINT_LIST), vk::PrimitiveTopology::POINT_LIST);
    }
}
