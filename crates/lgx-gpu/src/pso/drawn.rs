//! Which pipelines play asks for (`LGX_KEEP_DRAWN`). The title creates every form a material could take and draws with
//! few; each one made holds its code in card memory for the run.
//!
//! Two files beside the caches:
//! - [`DRAWN_FILE`]: the pipelines a draw or dispatch asked for, in any run. It only grows, a line each.
//! - [`MADE_FILE`]: for each pipeline a worker made, the records of the store of compiled pipelines
//!   ([`lgx_vk::store::log`]) it is found by. It holds for one way to translate and one driver ([`mark`]); after a change
//!   it begins anew.
//!
//! What is in the second and not in the first is not made at the start ([`let_go`]): its first draw has it made from the
//! store, and waits for that. What is in neither is made, so that the store has it for the next start. It then stays for
//! the run, as equal pipelines share one of the driver's and nobody can tell when the last of them is done with it.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

use ash::vk;
use lgx_vk::pipeline::Pipeline;
use lgx_vk::store::Key;
use lgx_vk::store::log::{Kind, asked_of};

use super::key::Hash;
use super::table::{Made, Targets};
use super::translations;

pub const KEEP_DRAWN: &str = "LGX_KEEP_DRAWN";
const DRAWN_FILE: &str = "drawn-pipelines.txt";
const MADE_FILE: &str = "made-pipelines.bin";
const MAGIC: [u8; 8] = *b"lgxmade1";
const HEAD: usize = MAGIC.len() + 32;
const SHARE_READ: u32 = 1;

/// With fewer drawn pipelines known at the start, all are made: a run that ended at the menu would leave the world's to its
/// first frames. (A run that enters the world draws with some 1,300 and more.)
const LEAST: usize = if cfg!(test) { 10 } else { 1000 };

/// Whether pipelines are kept by use (read once). Only what comes from SPIR-V is found in the store again.
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(KEEP_DRAWN) && super::spirv::on())
}

/// A pipeline from run to run: from its programs, its description and its targets.
pub type Id = u128;

fn id(tag: &[u8], parts: &[&[u8]]) -> Id {
    let mut h = blake3::Hasher::new();
    h.update(tag);
    for p in parts {
        h.update(p);
    }
    let mut id = [0; 16];
    id.copy_from_slice(&h.finalize().as_bytes()[..16]);
    Id::from_be_bytes(id)
}

pub fn compute_id(cs: &Hash) -> Id {
    id(b"compute", &[cs])
}

/// Of the description `described` ([`super::table`]'s hash of it) for `targets`.
pub fn graphics_id(described: &Hash, targets: &Targets) -> Id {
    let Targets { colour, n, depth, topology, rect, masked } = targets;
    let mut b = vec![*n, u8::from(*rect), u8::from(*masked)];
    b.extend(colour.iter().take(usize::from(*n)).flat_map(|f| f.as_raw().to_le_bytes()));
    b.extend(depth.as_raw().to_le_bytes());
    b.extend(topology.as_raw().to_le_bytes());
    id(b"graphics", &[described, &b])
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

static DIR: OnceLock<PathBuf> = OnceLock::new();

/// The folder of the two files. Before the title's first pipeline.
pub(super) fn use_dir(dir: &Path) {
    let _ = DIR.set(dir.to_path_buf());
}

/// The pipelines play asked for.
struct Drawn {
    all: HashSet<Id>,
    /// Those of them earlier runs knew.
    at_start: usize,
    /// Lines not yet written. (The first is empty: the run before may have ended within its last one.)
    new: String,
}

fn drawn_in(text: &str) -> HashSet<Id> {
    text.lines().map(str::trim).filter(|l| l.len() == 32).filter_map(|l| Id::from_str_radix(l, 16).ok()).collect()
}

fn drawn() -> &'static Mutex<Drawn> {
    static D: OnceLock<Mutex<Drawn>> = OnceLock::new();
    D.get_or_init(|| {
        let text = DIR.get().and_then(|d| std::fs::read_to_string(d.join(DRAWN_FILE)).ok()).unwrap_or_default();
        let all = drawn_in(&text);
        tracing::info!(drawn_before = all.len(), needed = LEAST, "lgx pso: pipelines no draw asked for before are not made at the start, if enough others are known ({KEEP_DRAWN})");
        Mutex::new(Drawn { at_start: all.len(), all, new: "\n".into() })
    })
}

/// A draw or dispatch asked for `id` for the first time in this run.
pub(super) fn note_drawn(id: Id) {
    let mut d = lock(drawn());
    if d.all.insert(id) {
        d.new.push_str(&format!("{id:032x}\n"));
    }
}

/// The store's records a pipeline of the driver's is found by: the link of its programs, and the compiled pipeline.
type Row = (Key, Key);

/// The pipelines the store has.
struct Stored {
    of: HashMap<Id, Vec<Row>>,
    /// Those of this run by the driver's handle: equal pipelines share one, and only its maker asked the store.
    by_handle: HashMap<vk::Pipeline, Row>,
    /// Records not yet written.
    new: Vec<u8>,
    /// None: another process writes, or it cannot be written.
    file: Option<File>,
}

/// Switches that change what is made of a description, beside those that are in every key of the store.
const BESIDE: [&str; 9] = [
    "LGX_NATIVE",
    "LGX_NATIVE_PIXELS",
    "LGX_BY_VECTOR",
    "LGX_FRESH",
    "LGX_MARKS",
    "LGX_DEPTH_BOUNDS",
    super::table::ALL_STATE,
    super::table::BIAS_AT_DRAW,
    super::table::CABLES_PLAIN,
];

/// What a record of [`MADE_FILE`] holds for: the key the store has for a program that is none, which has in it all that is
/// the same for every pipeline of a run (translator, options, driver), and [`BESIDE`]. None without links in a store.
fn mark() -> Option<Hash> {
    if lgx_vk::store::log().is_none() {
        tracing::warn!("lgx pso: {KEEP_DRAWN} needs {} and {} to leave pipelines out; it only lists what is drawn", translations::EARLY_KEYS, super::cache::STORE_VAR);
        return None;
    }
    let host = crate::host::vk()?;
    let none = || -> Result<Pipeline, String> { Err("no program; asked for its key".into()) };
    let (_, asked) = asked_of(|| translations::made(host, &translations::Wanted::compute(b"lgx: no program"), true, none));
    let (_, key) = asked.into_iter().find(|(kind, _)| *kind == Kind::Link)?;
    let mut h = blake3::Hasher::new();
    h.update(&key);
    h.update(&super::door::code_key(host));
    for name in BESIDE {
        h.update(std::env::var(name).unwrap_or_default().trim().as_bytes());
        h.update(b"\n");
    }
    Some(*h.finalize().as_bytes())
}

/// The records of a file made under `mark`, and where its whole ones end; None for another file. (A record is an id, how
/// many rows, and those. One that is damaged names nothing the store has, and its pipeline is made.)
fn stored_in(bytes: &[u8], mark: &Hash) -> Option<(HashMap<Id, Vec<Row>>, usize)> {
    let mut rest = bytes.strip_prefix(&MAGIC)?.strip_prefix(mark)?;
    let (mut of, mut end) = (HashMap::new(), HEAD);
    while let Some((head, tail)) = rest.split_first_chunk::<17>() {
        let n = usize::from(head[16]);
        let Some((rows, next)) = tail.split_at_checked(64 * n).filter(|_| n == 1 || n == 2) else { break };
        let rows: Vec<Row> = rows.chunks_exact(64).map(|r| (r[..32].try_into().unwrap(), r[32..].try_into().unwrap())).collect();
        of.insert(Id::from_be_bytes(head[..16].try_into().unwrap()), rows);
        end += 17 + 64 * n;
        rest = next;
    }
    Some((of, end))
}

fn record(id: Id, rows: &[Row]) -> Vec<u8> {
    let mut b = id.to_be_bytes().to_vec();
    b.push(rows.len() as u8);
    for (link, pipeline) in rows {
        b.extend_from_slice(link);
        b.extend_from_slice(pipeline);
    }
    b
}

/// The file at `path` open behind its last whole record, begun anew if it is not of `mark`.
fn open(path: &Path, mark: &Hash) -> Stored {
    let bytes = std::fs::read(path).unwrap_or_default();
    let (of, end) = stored_in(&bytes, mark).map_or((HashMap::new(), None), |(of, end)| (of, Some(end)));
    let begin = || -> std::io::Result<File> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // (Others may read it; one process at a time adds.)
        let mut file = File::options().read(true).write(true).create(true).truncate(false).share_mode(SHARE_READ).open(path)?;
        file.set_len(end.unwrap_or(0) as u64)?;
        file.seek(SeekFrom::End(0))?;
        if end.is_none() {
            file.write_all(&MAGIC)?;
            file.write_all(mark)?;
        }
        Ok(file)
    };
    let file = begin().map_err(|e| tracing::warn!("lgx pso: {MADE_FILE} takes nothing new in this run: {e}")).ok();
    tracing::info!(pipelines = of.len(), anew = end.is_none(), "lgx pso: pipelines the store has ({KEEP_DRAWN})");
    Stored { of, by_handle: HashMap::new(), new: Vec::new(), file }
}

static STORED: OnceLock<Option<Mutex<Stored>>> = OnceLock::new();

/// Opened by the first worker that asks, as [`mark`] needs what makings need. Other threads look at [`STORED`].
fn stored() -> Option<&'static Mutex<Stored>> {
    STORED.get_or_init(|| Some(Mutex::new(open(&DIR.get()?.join(MADE_FILE), &mark()?)))).as_ref()
}

/// The rows of a pipeline with the driver's `handles`, whose maker `asked` the store for these records, in order. None if
/// that does not say which are whose.
fn rows_of(by_handle: &mut HashMap<vk::Pipeline, Row>, handles: &[vk::Pipeline], asked: &[(Kind, Key)]) -> Option<Vec<Row>> {
    // A link is asked for first, then compiled pipelines: the last one is what was used, or put there.
    let mut found: Vec<(Key, Option<Key>)> = Vec::new();
    for (kind, key) in asked {
        match kind {
            Kind::Link => found.push((*key, None)),
            Kind::Pipeline => found.last_mut()?.1 = Some(*key),
            Kind::Index => {}
        }
    }
    let new: Vec<vk::Pipeline> = handles.iter().copied().filter(|h| !by_handle.contains_key(h)).collect();
    let found: Vec<Row> = found.into_iter().map(|(link, pipeline)| Some((link, pipeline?))).collect::<Option<_>>()?;
    if new.len() != found.len() {
        return None;
    }
    by_handle.extend(new.into_iter().zip(found));
    handles.iter().map(|h| by_handle.get(h).copied()).collect()
}

/// A worker made `made`, and `asked` the store for these records meanwhile.
pub(super) fn note_made(id: Id, made: &Made, asked: &[(Kind, Key)]) {
    let Some(stored) = stored() else { return };
    let half = made.stream.as_ref().map(|h| h.pipeline.raw);
    let handles: Vec<vk::Pipeline> = std::iter::once(made.pipeline.raw).chain(half).collect();
    let mut s = lock(stored);
    let s = &mut *s;
    let Some(rows) = rows_of(&mut s.by_handle, &handles, asked) else { return };
    if s.of.get(&id) != Some(&rows) {
        s.new.extend(record(id, &rows));
        s.of.insert(id, rows);
    }
}

/// Whether enough is known of what is drawn, and `id` is not of it.
fn undrawn(id: &Id) -> bool {
    let d = lock(drawn());
    d.at_start >= LEAST && !d.all.contains(id)
}

/// For a worker: whether the pipeline `id` is not made before a draw or dispatch asks for it. None did in any run, and it
/// comes from the store when one does.
pub(super) fn let_go(id: &Id) -> bool {
    on() && undrawn(id) && has(stored(), id)
}

/// For a draw: whether a worker may have passed `id` over by [`let_go`].
pub(super) fn may_be_late(id: &Id) -> bool {
    on() && undrawn(id) && has(STORED.get().and_then(Option::as_ref), id)
}

fn has(stored: Option<&Mutex<Stored>>, id: &Id) -> bool {
    let (Some(stored), Some(log)) = (stored, lgx_vk::store::log()) else { return false };
    let s = lock(stored);
    s.of.get(id).is_some_and(|rows| rows.iter().all(|(link, pipeline)| log.has(Kind::Link, link) && log.has(Kind::Pipeline, pipeline)))
}

static PASSED_OVER: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
pub(super) fn passed() -> u64 {
    PASSED_OVER.load(Ordering::Relaxed)
}

/// A worker did not make one, by [`let_go`].
pub(super) fn passed_over() {
    PASSED_OVER.fetch_add(1, Ordering::Relaxed);
}

/// Writes what is new to the two files (from the hold's thread, every few seconds).
pub(super) fn save() {
    if !on() {
        return;
    }
    let mut d = lock(drawn());
    if d.new.len() > 1
        && let Some(dir) = DIR.get()
    {
        let add = || std::fs::create_dir_all(dir).and_then(|()| File::options().create(true).append(true).open(dir.join(DRAWN_FILE))?.write_all(d.new.as_bytes()));
        if let Err(e) = add() {
            crate::obj::once!(warn, "lgx pso: {DRAWN_FILE} was not written: {e}");
        }
        d.new.clear();
    }
    drop(d);
    let Some(Some(stored)) = STORED.get() else { return };
    let mut s = lock(stored);
    let new = std::mem::take(&mut s.new);
    if !new.is_empty()
        && let Some(Err(e)) = s.file.as_mut().map(|f| f.write_all(&new))
    {
        tracing::warn!("lgx pso: {MADE_FILE} takes nothing more in this run: {e}");
        s.file = None;
    }
}

/// How many were passed over, and of how many it is known that they are drawn.
pub fn report() {
    if on() {
        let (known, at_start) = {
            let d = lock(drawn());
            (d.all.len(), d.at_start)
        };
        tracing::info!(passed_over = PASSED_OVER.load(Ordering::Relaxed), drawn_before = at_start, first_drawn_now = known - at_start, "lgx pso: pipelines kept by use ({KEEP_DRAWN})");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ash::vk::Handle;

    const fn key(n: u8) -> Key {
        [n; 32]
    }

    #[test]
    fn an_id_differs_with_the_programs_and_every_part_of_the_targets() {
        let one = Targets { colour: [vk::Format::R8G8B8A8_UNORM; 8], n: 2, depth: vk::Format::D32_SFLOAT, topology: vk::PrimitiveTopology::TRIANGLE_LIST, rect: false, masked: false };
        let mut other_colour = one;
        other_colour.colour[1] = vk::Format::R16G16B16A16_SFLOAT;
        let mut ids = vec![
            compute_id(&key(1)),
            compute_id(&key(2)),
            graphics_id(&key(1), &one),
            graphics_id(&key(2), &one),
            graphics_id(&key(1), &other_colour),
            graphics_id(&key(1), &Targets { n: 1, ..one }),
            graphics_id(&key(1), &Targets { depth: vk::Format::UNDEFINED, ..one }),
            graphics_id(&key(1), &Targets { topology: vk::PrimitiveTopology::LINE_LIST, ..one }),
            graphics_id(&key(1), &Targets { rect: true, ..one }),
            graphics_id(&key(1), &Targets { masked: true, ..one }),
        ];
        let n = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), n);
        // What lies past the count is nothing of a target's.
        let mut past = one;
        past.colour[2] = vk::Format::UNDEFINED;
        assert_eq!(graphics_id(&key(1), &past), graphics_id(&key(1), &one));
    }

    #[test]
    fn a_line_cut_short_does_not_take_the_next_run_s_first_with_it() {
        let (a, b) = (compute_id(&key(1)), compute_id(&key(2)));
        assert_eq!(drawn_in(&format!("\n{a:032x}\n{:.9}\n{b:032x}\r\n", format!("{a:032x}"))), HashSet::from([a, b]));
    }

    #[test]
    fn records_come_back_for_their_mark_and_a_cut_one_does_not() {
        let dir = super::super::testdir::TestDir::new("made-pipelines");
        let path = dir.path().join(MADE_FILE);
        let (one, two) = (vec![(key(1), key(2))], vec![(key(3), key(4)), (key(5), key(6))]);
        {
            let mut s = open(&path, &key(9));
            assert!(s.of.is_empty());
            s.file.as_mut().unwrap().write_all(&[record(1, &one), record(2, &two)].concat()).unwrap();
        }
        let whole = std::fs::read(&path).unwrap();
        assert_eq!(whole.len(), HEAD + 17 + 64 + 17 + 128);
        assert_eq!(open(&path, &key(9)).of, HashMap::from([(1, one.clone()), (2, two.clone())]));
        // Cut anywhere in the second: the first is there, and the next goes behind it.
        for cut in [HEAD + 81 + 1, HEAD + 81 + 17, whole.len() - 1] {
            std::fs::write(&path, &whole[..cut]).unwrap();
            let mut s = open(&path, &key(9));
            assert_eq!(s.of, HashMap::from([(1, one.clone())]), "cut at {cut}");
            s.file.as_mut().unwrap().write_all(&record(3, &two)).unwrap();
            drop(s);
            assert_eq!(open(&path, &key(9)).of, HashMap::from([(1, one.clone()), (3, two.clone())]), "cut at {cut}");
        }
        // Another translator or driver: begun anew.
        assert!(open(&path, &key(8)).of.is_empty());
        assert_eq!(std::fs::read(&path).unwrap().len(), HEAD);
    }

    /// What a maker asked the store for goes to the handles nobody has rows for yet; a shared one brings its own.
    #[test]
    fn rows_go_to_the_handles_they_were_made_for() {
        let [a, b, c] = [1, 2, 3].map(vk::Pipeline::from_raw);
        let mut of = HashMap::new();
        let asks = |link: u8, pipelines: &[u8]| -> Vec<(Kind, Key)> { std::iter::once((Kind::Link, key(link))).chain(pipelines.iter().map(|&p| (Kind::Pipeline, key(p)))).collect() };
        // The kept pipeline was refused (11), and another made (12).
        assert_eq!(rows_of(&mut of, &[a], &asks(10, &[11, 12])), Some(vec![(key(10), key(12))]));
        // The same pipeline for another description.
        assert_eq!(rows_of(&mut of, &[a], &[]), Some(vec![(key(10), key(12))]));
        // Shared with one whose maker has not said so yet: nothing is known, and nothing is kept.
        assert_eq!(rows_of(&mut of, &[b], &[]), None);
        assert_eq!(rows_of(&mut of, &[b, c], &asks(20, &[21])), None);
        assert_eq!(of.len(), 1);
        // Two of its own; then one shared and one of its own.
        assert_eq!(rows_of(&mut of, &[b, a], &asks(20, &[21])), Some(vec![(key(20), key(21)), (key(10), key(12))]));
        assert_eq!(rows_of(&mut of, &[a, c], &asks(30, &[31])), Some(vec![(key(10), key(12)), (key(30), key(31))]));
        // A link that led to no compiled pipeline.
        assert_eq!(rows_of(&mut of, &[vk::Pipeline::from_raw(4)], &asks(40, &[])), None);
    }
}
