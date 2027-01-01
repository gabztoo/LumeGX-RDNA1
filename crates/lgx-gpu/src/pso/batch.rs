//! The pipelines the title creates after its menu, made while the menu stands (`LGX_MENU_BATCH`).
//!
//! The title creates its second batch, the world's, once the start is pressed. The menu's hold ends before that, so
//! the batch was waited for on a black screen after it. A run now keeps what the title creates past its menu, of the
//! pipelines the title is held for: the description with its programs, in one file of the cache folder. The next start
//! reads the file at the title's first pipeline and queues each as the title's own creation does. The menu's hold then
//! covers them, and the title's creation finds them made.
//!
//! The file is only added to: a mark, then records of a length, a check, a kind and the bytes. Programs and input
//! layouts come before the pipelines that name them. Reading ends at the first record that is not whole (a run ended
//! while writing it), and the next record goes there.

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, Once, OnceLock};

use super::key::{Hash, VertexStage};
use super::template::{
    ComputeTemplate, DepthBias, Face, GraphicsTemplate, InputElement, Parsed, Program, Stage, Template, input_layout, intern_input_layout, program_hash,
};

pub const VAR: &str = "LGX_MENU_BATCH";
const FILE: &str = "menu-pipelines.bin";
const MAGIC: [u8; 8] = *b"lgxmenu1";
/// Length, check, kind.
const HEAD: usize = 4 + 4 + 1;
/// Past any program: a length over it is a damaged record.
const MOST: u32 = 64 << 20;
const SHARE_READ: u32 = 1;

const PROGRAM: u8 = 1;
const LAYOUT: u8 = 2;
const GRAPHICS: u8 = 3;
const COMPUTE: u8 = 4;

const STAGES: [Stage; 8] = [Stage::Vs, Stage::Ps, Stage::Ds, Stage::Hs, Stage::Gs, Stage::Amplification, Stage::Mesh, Stage::Compute];

/// What the file holds, by content.
#[derive(Default)]
struct Known {
    programs: HashSet<Hash>,
    layouts: HashSet<Hash>,
    pipelines: HashSet<Hash>,
}

/// The file being read: the menu waits for that too.
static READING: AtomicBool = AtomicBool::new(false);
static KNOWN: Mutex<Option<Known>> = Mutex::new(None);
static WRITER: OnceLock<Sender<Vec<u8>>> = OnceLock::new();

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(VAR))
}

pub fn reading() -> bool {
    READING.load(Ordering::Acquire)
}

/// The title creates its first pipeline: queues what an earlier run kept in `dir`, on a thread of its own.
pub fn start(dir: Option<PathBuf>) {
    static STARTED: Once = Once::new();
    if !on() {
        return;
    }
    STARTED.call_once(|| {
        let Some(dir) = dir else { return };
        READING.store(true, Ordering::Release);
        let read = move || {
            let began = std::time::Instant::now();
            let path = dir.join(FILE);
            let mut queued = 0u32;
            let (known, end) = read(&path, |p| {
                queued += 1;
                p.enqueue();
                _ = super::table::make_ahead(&p.template);
            });
            tracing::info!(queued, programs = known.programs.len(), mb = end >> 20, ms = began.elapsed().as_millis() as u64, "lgx pso: what the title creates after its menu is made before it ({VAR})");
            match writer(&path, end) {
                Ok(w) => {
                    _ = WRITER.set(w);
                    *KNOWN.lock().unwrap_or_else(|e| e.into_inner()) = Some(known);
                }
                Err(e) => tracing::warn!("lgx pso: {FILE} takes nothing new in this run: {e}"),
            }
            READING.store(false, Ordering::Release);
        };
        // (A thread that panics must not leave the menu held.)
        let guarded = move || {
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(read)).is_err() {
                tracing::error!("lgx pso: reading {FILE} panicked");
                READING.store(false, Ordering::Release);
            }
        };
        if std::thread::Builder::new().name("lgx menu batch".into()).spawn(guarded).is_err() {
            READING.store(false, Ordering::Release);
        }
    });
}

/// The title created `template` after its menu, one the title is held for: kept for the next start.
pub fn note(template: &Template, programs: &[Program<'_>]) {
    let Some(writer) = WRITER.get() else { return };
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(known) = known.as_mut() {
        let mut out = Vec::new();
        put(known, template, programs, &mut out);
        if !out.is_empty() {
            _ = writer.send(out);
        }
    }
}

/// A compute program first requested after creation may have missed the menu writer.
/// Queue its description with its program, so the next start can make it even before title creation.
pub(super) fn learned_compute(cs: Hash) {
    if WRITER.get().is_some() && larp_core::switch::on("LGX_LEARN_COMPUTE")
        && let Some(code) = super::spirv::container(&cs)
    {
        note(&Template::Compute(ComputeTemplate { cs }), &[Program { stage: Stage::Compute, hash: cs, container: &code }]);
    }
}

/// Appends the records of `template` that `known` lacks.
fn put(known: &mut Known, template: &Template, programs: &[Program<'_>], out: &mut Vec<u8>) {
    let (kind, bytes) = match template {
        Template::Graphics(t) => (GRAPHICS, graphics_bytes(t)),
        Template::Compute(c) => (COMPUTE, c.cs.to_vec()),
    };
    if !known.pipelines.insert(program_hash(&bytes)) {
        return;
    }
    for p in programs {
        if known.programs.insert(p.hash) {
            let stage = STAGES.iter().position(|s| *s == p.stage).unwrap_or(0) as u8;
            record(PROGRAM, &[&[stage], p.container], out);
        }
    }
    if let Template::Graphics(t) = template
        && t.input != [0; 32]
        && !known.layouts.contains(&t.input)
        && let Some(layout) = input_layout(&t.input)
    {
        known.layouts.insert(t.input);
        record(LAYOUT, &[&layout_bytes(&layout.elements)], out);
    }
    record(kind, &[&bytes], out);
}

fn check(kind: u8, parts: &[&[u8]]) -> [u8; 4] {
    let mut h = blake3::Hasher::new();
    h.update(&[kind]);
    for p in parts {
        h.update(p);
    }
    let h = h.finalize();
    [h.as_bytes()[0], h.as_bytes()[1], h.as_bytes()[2], h.as_bytes()[3]]
}

fn record(kind: u8, parts: &[&[u8]], out: &mut Vec<u8>) {
    let n: usize = parts.iter().map(|p| p.len()).sum();
    out.extend_from_slice(&(n as u32).to_le_bytes());
    out.extend_from_slice(&check(kind, parts));
    out.push(kind);
    for p in parts {
        out.extend_from_slice(p);
    }
}

/// Each pipeline of the file in `dir`, for tests.
#[cfg(test)]
pub(super) fn each(dir: &Path, take: impl FnMut(Parsed<'_>)) {
    _ = read(&dir.join(FILE), take);
}

/// Reads the file at `path`: each pipeline whose programs are there goes to `take`. What it holds, and where its whole
/// records end (0: no file of ours).
fn read(path: &Path, mut take: impl FnMut(Parsed<'_>)) -> (Known, u64) {
    let mut known = Known::default();
    let Ok(file) = File::open(path) else { return (known, 0) };
    let mut from = BufReader::with_capacity(1 << 20, file);
    let mut magic = [0; 8];
    if from.read_exact(&mut magic).is_err() || magic != MAGIC {
        return (known, 0);
    }
    let mut end = MAGIC.len() as u64;
    // The programs, until the layer has taken each with its first pipeline: it keeps its own copy.
    let mut waiting: Vec<(Stage, Hash, Vec<u8>)> = Vec::new();
    loop {
        let mut head = [0; HEAD];
        if from.read_exact(&mut head).is_err() {
            break;
        }
        let n = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
        let kind = head[8];
        if n > MOST {
            break;
        }
        let mut bytes = vec![0; n as usize];
        if from.read_exact(&mut bytes).is_err() || check(kind, &[&bytes])[..] != head[4..8] {
            break;
        }
        let template = match kind {
            PROGRAM => {
                let Some(&stage) = bytes.first().and_then(|&s| STAGES.get(usize::from(s))) else { break };
                let container = bytes.split_off(1);
                let hash = program_hash(&container);
                known.programs.insert(hash);
                waiting.push((stage, hash, container));
                None
            }
            LAYOUT => {
                let Some(elements) = layout_of(&bytes) else { break };
                known.layouts.insert(intern_input_layout(elements));
                None
            }
            GRAPHICS => {
                let Some(t) = graphics_of(&bytes) else { break };
                Some(Template::Graphics(t))
            }
            COMPUTE => {
                let Ok(cs) = Hash::try_from(&bytes[..]) else { break };
                Some(Template::Compute(ComputeTemplate { cs }))
            }
            _ => break,
        };
        end += (HEAD + n as usize) as u64;
        if let Some(template) = template {
            known.pipelines.insert(program_hash(&bytes));
            let programs = waiting.iter().map(|(stage, hash, c)| Program { stage: *stage, hash: *hash, container: c }).collect();
            take(Parsed { template, programs });
            waiting.clear();
        }
    }
    (known, end)
}

/// The thread that adds records from `end` on.
fn writer(path: &Path, end: u64) -> std::io::Result<Sender<Vec<u8>>> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // (Others may read it; one process at a time adds.)
    let mut file = File::options().read(true).write(true).create(true).truncate(false).share_mode(SHARE_READ).open(path)?;
    file.set_len(end)?;
    file.seek(SeekFrom::Start(end))?;
    if end == 0 {
        file.write_all(&MAGIC)?;
    }
    let (to, from) = channel::<Vec<u8>>();
    std::thread::Builder::new().name("lgx menu batch file".into()).spawn(move || {
        while let Ok(mut out) = from.recv() {
            while out.len() < 4 << 20
                && let Ok(more) = from.try_recv()
            {
                out.extend_from_slice(&more);
            }
            if let Err(e) = file.write_all(&out) {
                tracing::warn!("lgx pso: {FILE} takes nothing more in this run: {e}");
                return;
            }
        }
    })?;
    Ok(to)
}

/// All of a graphics description, in a fixed order; also what tells one from another ([`super::table`]).
pub fn graphics_bytes(t: &GraphicsTemplate) -> Vec<u8> {
    // (By name, all of them: a new field does not compile until it is written here. [`MAGIC`] then changes too.)
    let GraphicsTemplate {
        vertex,
        ps,
        dhg,
        blend,
        rasterizer,
        depth_stencil,
        rtv,
        dsv,
        samples,
        quality,
        topology,
        strip_cut,
        flags,
        sample_mask,
        depth_bias: DepthBias { bias, clamp, slope },
        stencil,
        input,
    } = t;
    let mut b = Vec::with_capacity(320);
    let (mesh, hash) = match vertex {
        VertexStage::Vs(h) => (0, h),
        VertexStage::Ms(h) => (1, h),
    };
    b.push(mesh);
    b.extend_from_slice(hash);
    b.extend_from_slice(ps);
    for p in dhg {
        b.push(u8::from(p.is_some()));
        b.extend_from_slice(&p.unwrap_or_default());
    }
    for w in blend.iter().chain([rasterizer, depth_stencil, flags, sample_mask, &(*bias as u32), &clamp.to_bits(), &slope.to_bits()]) {
        b.extend_from_slice(&w.to_le_bytes());
    }
    b.extend_from_slice(rtv);
    b.extend_from_slice(&[*dsv, *samples, *quality, *topology, *strip_cut]);
    for Face { fail, depth_fail, pass, func, read, write } in stencil {
        for w in [fail, depth_fail, pass, func] {
            b.extend_from_slice(&w.to_le_bytes());
        }
        b.extend_from_slice(&[*read, *write]);
    }
    b.extend_from_slice(input);
    b
}

/// Bytes read in order; None past their end.
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn some(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(a)
    }
    fn all<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.some(N)?.try_into().ok()
    }
    fn byte(&mut self) -> Option<u8> {
        self.all::<1>().map(|b| b[0])
    }
    fn word(&mut self) -> Option<u32> {
        self.all().map(u32::from_le_bytes)
    }
}

fn graphics_of(bytes: &[u8]) -> Option<GraphicsTemplate> {
    let mut b = Bytes(bytes);
    let mesh = b.byte()?;
    let hash = b.all()?;
    let vertex = if mesh == 1 { VertexStage::Ms(hash) } else { VertexStage::Vs(hash) };
    let ps = b.all()?;
    let mut dhg = [None; 3];
    for p in &mut dhg {
        let (some, hash) = (b.byte()? == 1, b.all()?);
        *p = some.then_some(hash);
    }
    let mut blend = [0; 8];
    for w in &mut blend {
        *w = b.word()?;
    }
    let [rasterizer, depth_stencil, flags, sample_mask] = [b.word()?, b.word()?, b.word()?, b.word()?];
    let depth_bias = DepthBias { bias: b.word()? as i32, clamp: f32::from_bits(b.word()?), slope: f32::from_bits(b.word()?) };
    let rtv = b.all()?;
    let [dsv, samples, quality, topology, strip_cut] = b.all()?;
    let mut stencil = [Face::default(); 2];
    for f in &mut stencil {
        let [fail, depth_fail, pass, func] = [b.word()? as i32, b.word()? as i32, b.word()? as i32, b.word()? as i32];
        *f = Face { fail, depth_fail, pass, func, read: b.byte()?, write: b.byte()? };
    }
    let input = b.all()?;
    b.0.is_empty().then_some(GraphicsTemplate {
        vertex,
        ps,
        dhg,
        blend,
        rasterizer,
        depth_stencil,
        rtv,
        dsv,
        samples,
        quality,
        topology,
        strip_cut,
        flags,
        sample_mask,
        depth_bias,
        stencil,
        input,
    })
}

fn layout_bytes(elements: &[InputElement]) -> Vec<u8> {
    let mut b = Vec::new();
    for e in elements {
        b.extend_from_slice(&(e.name.len() as u32).to_le_bytes());
        b.extend_from_slice(e.name.as_bytes());
        for w in [e.index, e.format as u32, e.slot, e.offset, e.class as u32, e.step] {
            b.extend_from_slice(&w.to_le_bytes());
        }
    }
    b
}

fn layout_of(bytes: &[u8]) -> Option<Vec<InputElement>> {
    let mut b = Bytes(bytes);
    let mut out = Vec::new();
    while !b.0.is_empty() {
        let n = b.word()? as usize;
        let name = std::str::from_utf8(b.some(n)?).ok()?.to_owned();
        out.push(InputElement { name, index: b.word()?, format: b.word()? as i32, slot: b.word()?, offset: b.word()?, class: b.word()? as i32, step: b.word()? });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pso::testdir::TestDir;

    fn graphics(n: u32, input: Hash) -> GraphicsTemplate {
        let b = n as u8;
        GraphicsTemplate {
            vertex: if n.is_multiple_of(2) { VertexStage::Ms(program_hash(&[b; 40])) } else { VertexStage::Vs(program_hash(&[b; 40])) },
            ps: program_hash(&[b + 1; 50]),
            dhg: [None, Some([b; 32]), None],
            blend: std::array::from_fn(|i| n * 100 + i as u32),
            rasterizer: n + 1,
            depth_stencil: n + 2,
            rtv: std::array::from_fn(|i| b + i as u8),
            dsv: 40,
            samples: 1,
            quality: 2,
            topology: 19,
            strip_cut: 3,
            flags: n + 3,
            sample_mask: !n,
            depth_bias: DepthBias { bias: -5, clamp: 0.5, slope: -1.25 },
            stencil: [Face { fail: 1, depth_fail: 2, pass: 3, func: 4, read: 5, write: 6 }, Face { fail: 7, depth_fail: 8, pass: -9, func: 10, read: 11, write: 12 }],
            input,
        }
    }

    fn elements() -> Vec<InputElement> {
        vec![InputElement { name: "MENU_BATCH_TEST".into(), index: 3, format: 41, slot: 1, offset: u32::MAX, class: 1, step: 2 }]
    }

    /// What a run kept: the pipelines in their order, each with the programs that are new to the reader.
    fn all(path: &Path) -> (Vec<(Template, Vec<(Stage, Hash)>)>, Known, u64) {
        let mut got = Vec::new();
        let (known, end) = read(path, |p| got.push((p.template, p.programs.iter().map(|p| (p.stage, p.hash)).collect())));
        (got, known, end)
    }

    /// Writes `out` as a run does, and waits for it.
    fn add(path: &Path, end: u64, out: Vec<u8>) {
        let size = if end == 0 { MAGIC.len() as u64 } else { end } + out.len() as u64;
        let w = writer(path, end).expect("writer");
        w.send(out).expect("sent");
        while std::fs::metadata(path).expect("the file").len() != size {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// A description reads back whole, and no cut of it reads.
    #[test]
    fn a_description_reads_back() {
        let t = graphics(4, [9; 32]);
        let b = graphics_bytes(&t);
        assert_eq!(graphics_of(&b), Some(t));
        assert!((0..b.len()).all(|n| graphics_of(&b[..n]).is_none()));
        assert_ne!(graphics_bytes(&GraphicsTemplate { sample_mask: 7, ..t }), b);
        assert_eq!(layout_of(&layout_bytes(&elements())), Some(elements()));
    }

    /// Kept once each, read in order with their programs before them; a second run adds only what is new.
    #[test]
    fn a_batch_is_kept_and_read() {
        let dir = TestDir::new("batch");
        let path = dir.path().join("made").join(FILE);
        assert_eq!(all(&path).2, 0);
        let input = intern_input_layout(elements());
        let (a, b, cs) = (graphics(1, input), graphics(2, input), Template::Compute(ComputeTemplate { cs: program_hash(b"cs") }));
        let (va, shared, pb) = ([1u8; 40], [2u8; 50], [3u8; 50]);
        let program = |stage, container| Program { stage, hash: program_hash(container), container };
        let (mut known, mut out) = (Known::default(), Vec::new());
        let first = [program(Stage::Vs, &va), program(Stage::Ps, &shared)];
        put(&mut known, &Template::Graphics(a), &first, &mut out);
        let once = out.len();
        put(&mut known, &Template::Graphics(a), &first, &mut out);
        assert_eq!(out.len(), once, "one description is kept once");
        put(&mut known, &cs, &[program(Stage::Compute, b"cs")], &mut out);
        add(&path, 0, out);

        let (got, mut known, end) = all(&path);
        assert_eq!(end, std::fs::metadata(&path).expect("the file").len());
        assert_eq!(got.len(), 2);
        assert_eq!(got[0], (Template::Graphics(a), vec![(Stage::Vs, program_hash(&va)), (Stage::Ps, program_hash(&shared))]));
        assert_eq!(got[1], (cs, vec![(Stage::Compute, program_hash(b"cs"))]));
        assert!(known.layouts.contains(&input));

        let mut out = Vec::new();
        put(&mut known, &Template::Graphics(a), &first, &mut out);
        assert!(out.is_empty(), "the second run knows it");
        put(&mut known, &Template::Graphics(b), &[program(Stage::Mesh, &shared), program(Stage::Ps, &pb)], &mut out);
        add(&path, end, out);
        let (got, ..) = all(&path);
        assert_eq!(got.len(), 3);
        assert_eq!(got[2], (Template::Graphics(b), vec![(Stage::Ps, program_hash(&pb))]), "a program is kept once");
    }

    /// Writes a menu batch from the list the D3D12 layer keeps of the title's pipelines, so that a PC that has one
    /// needs no run to make it: `LGX_BATCH_FROM` is that layer's folder of pipelines, `LGX_BATCH_TO` the new file.
    #[test]
    #[ignore = "a tool: reads this PC's caches"]
    fn from_the_other_layers_list() {
        use crate::pso::queue::{Sets, name};
        use crate::pso::template::parse_stream;
        let of = |var: &str| PathBuf::from(std::env::var(var).unwrap_or_else(|_| panic!("{var} is not set")));
        let (from, to) = (of("LGX_BATCH_FROM"), of("LGX_BATCH_TO"));
        assert!(!to.exists(), "{} is there already", to.display());
        fn records<'a>(file: &'a [u8], tag: &[u8]) -> Vec<&'a [u8]> {
            let mut b = Bytes(file.strip_prefix(tag).expect("the file's mark"));
            std::iter::from_fn(|| b.word().and_then(|n| b.some(n as usize))).collect()
        }
        let shaders = std::fs::read(from.join("created-shaders.bin")).expect("shaders");
        let shaders: std::collections::HashMap<u64, &[u8]> =
            records(&shaders, b"VICPSHD1").into_iter().map(|c| (name(&program_hash(c)), c)).collect();
        let list = std::fs::read(from.join("created-pipelines.bin")).expect("pipelines");
        let mut sets = Sets::default();
        sets.read(larp_game::hot_programs(larp_game::KNOWN_BUILDS[0].blake3));
        let (mut known, mut out) = (Known::default(), Vec::new());
        let (mut all, mut other, mut lost, mut refused, mut pipelines) = (0, 0, 0, 0, HashSet::new());
        // (`LGX_MASKED_PLACES`: places in the list, a line each, of the pipelines a draw asked a masked variant of; what
        // the shipped list needs for those goes to `LGX_MASKED_OUT`.)
        let masked: HashSet<usize> = std::env::var("LGX_MASKED_PLACES")
            .map(|p| std::fs::read_to_string(p).expect("the places").lines().map(|l| l.parse().expect("a place")).collect())
            .unwrap_or_default();
        let mut lines = std::collections::BTreeSet::new();
        for r in records(&list, b"VICPSOS1") {
            all += 1;
            let mut b = Bytes(r);
            // (Words of eight: the parser reads addresses at multiples of that.)
            let mut stream: Vec<u64> = Vec::new();
            let mut names = Vec::new();
            let mut whole = true;
            for _ in 0..b.byte().expect("count") {
                // Vertex, pixel, domain, hull, geometry, compute; amplification, mesh.
                let stage = u64::from(b.byte().expect("stage"));
                match shaders.get(&u64::from_le_bytes(b.all().expect("name"))) {
                    Some(c) => stream.extend([if stage < 6 { stage + 1 } else { stage + 17 }, c.as_ptr() as u64, c.len() as u64]),
                    None => whole = false,
                }
            }
            if !whole {
                lost += 1;
                continue;
            }
            let mut elements: Vec<[u32; 8]> = Vec::new();
            if b.byte() == Some(1) {
                while let (Some(kind), Some(n)) = (b.word(), b.word()) {
                    let data = b.some(n as usize).expect("a whole subobject");
                    if kind == 12 {
                        let mut d = Bytes(data);
                        for _ in 0..d.word().expect("count") {
                            let n = d.word().expect("length") as usize;
                            let mut text = d.some(n).expect("name").to_vec();
                            text.push(0);
                            let at = text.as_ptr() as u64;
                            names.push(text);
                            let w: [u32; 6] = std::array::from_fn(|_| d.word().expect("element"));
                            elements.push([at as u32, (at >> 32) as u32, w[0], w[1], w[2], w[3], w[4], w[5]]);
                        }
                        stream.extend([12, elements.as_ptr() as u64, elements.len() as u64]);
                    } else {
                        let bytes = [&kind.to_le_bytes()[..], data].concat();
                        stream.extend(bytes.chunks(8).map(|c| u64::from_le_bytes(std::array::from_fn(|i| c.get(i).copied().unwrap_or(0)))));
                    }
                }
            }
            // SAFETY: the stream made here; the programs and names it points at live past this turn.
            let Ok(p) = (unsafe { parse_stream(stream.as_ptr().cast(), stream.len() * 8) }) else {
                refused += 1;
                continue;
            };
            let set = match &p.template {
                Template::Graphics(GraphicsTemplate { vertex: VertexStage::Vs(h) | VertexStage::Ms(h), ps, .. }) => [name(h), name(ps)],
                Template::Compute(c) => [name(&c.cs), 0],
            };
            if let (true, Template::Graphics(t)) = (masked.contains(&(all - 1)), &p.template) {
                lines.insert(format!("q {}\n", blake3::Hash::from(crate::pso::table::description(t)).to_hex()));
                lines.insert(crate::pso::queue::line(false, &set));
            }
            if !sets.has(&set) {
                other += 1;
                continue;
            }
            put(&mut known, &p.template, &p.programs, &mut out);
            pipelines.insert(set);
        }
        if let Ok(p) = std::env::var("LGX_MASKED_OUT") {
            println!("{} places, {} lines", masked.len(), lines.len());
            std::fs::write(p, lines.iter().map(String::as_str).collect::<String>()).expect("the lines written");
        }
        let size = MAGIC.len() as u64 + out.len() as u64;
        add(&to, 0, out);
        let (got, _, end) = all_of(&to);
        println!("{all} pipelines: {} kept of {} sets ({} on the list), {other} not on it, {lost} without a shader, {refused} refused; {} programs, {} MiB", got, pipelines.len(), sets.len(), known.programs.len(), end >> 20);
        assert_eq!((got, end), (known.pipelines.len(), size));
    }

    /// What the layer would queue of a menu batch: `LGX_BATCH_TO` is the file, `LGX_ADMIT` the list of programs.
    #[test]
    #[ignore = "a tool: reads this PC's caches"]
    fn what_a_batch_asks_for() {
        let path = PathBuf::from(std::env::var("LGX_BATCH_TO").expect("LGX_BATCH_TO is not set"));
        let (mut ids, mut settings, mut refused, mut twice) = (HashSet::new(), HashSet::new(), 0, 0);
        let (mut mesh, mut compute) = (0, 0);
        _ = read(&path, |p| {
            for q in &p.programs {
                crate::pso::admit::seen(q.hash, q.container);
            }
            let ok = match &p.template {
                Template::Graphics(GraphicsTemplate { vertex: VertexStage::Vs(h) | VertexStage::Ms(h), ps, .. }) => crate::pso::admit::admitted("graphics", &[*h, *ps]),
                Template::Compute(c) => crate::pso::admit::admitted("compute", &[c.cs]),
            };
            if !ok {
                refused += 1;
                return;
            }
            let id = match &p.template {
                Template::Graphics(t) => crate::pso::table::description(t),
                Template::Compute(c) => c.cs,
            };
            if !ids.insert(id) {
                twice += 1;
                return;
            }
            match &p.template {
                Template::Graphics(t) => {
                    mesh += usize::from(matches!(t.vertex, VertexStage::Ms(_)));
                    settings.insert(graphics_bytes(&GraphicsTemplate { depth_bias: DepthBias::default(), flags: 0, quality: 0, strip_cut: 0, ..*t }));
                }
                Template::Compute(_) => compute += 1,
            }
        });
        println!("{} to make ({mesh} mesh, {compute} compute; {} apart from depth bias), {twice} the same again, {refused} not admitted", ids.len(), settings.len() + compute);
    }

    fn all_of(path: &Path) -> (usize, Known, u64) {
        let mut n = 0;
        let (known, end) = read(path, |_| n += 1);
        (n, known, end)
    }

    /// A record cut short or damaged ends the reading; the next run writes there.
    #[test]
    fn a_cut_or_damaged_record_ends_the_reading() {
        let dir = TestDir::new("batch-cut");
        let path = dir.path().join(FILE);
        let (mut known, mut out) = (Known::default(), Vec::new());
        put(&mut known, &Template::Graphics(graphics(1, [0; 32])), &[], &mut out);
        let whole = MAGIC.len() as u64 + out.len() as u64;
        put(&mut known, &Template::Graphics(graphics(3, [0; 32])), &[], &mut out);
        add(&path, 0, out);
        let bytes = std::fs::read(&path).expect("the file");

        std::fs::write(&path, &bytes[..bytes.len() - 1]).expect("cut");
        let (got, _, end) = all(&path);
        assert_eq!((got.len(), end), (1, whole));
        let mut damaged = bytes.clone();
        *damaged.last_mut().expect("bytes") ^= 1;
        std::fs::write(&path, &damaged).expect("damaged");
        assert_eq!(all(&path).2, whole);

        let (mut known, mut out) = (Known::default(), Vec::new());
        put(&mut known, &Template::Graphics(graphics(5, [0; 32])), &[], &mut out);
        add(&path, whole, out);
        assert_eq!(all(&path).0.iter().map(|g| g.0).collect::<Vec<_>>(), [Template::Graphics(graphics(1, [0; 32])), Template::Graphics(graphics(5, [0; 32]))]);
        std::fs::write(&path, b"something else").expect("written");
        assert_eq!(all(&path).2, 0);
    }
}
