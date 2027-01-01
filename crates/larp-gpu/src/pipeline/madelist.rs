//! What earlier starts made, so that a later start need not work it out again.
//!
//! A pipeline nothing asked for is made for its blob alone, and passed over where that is on disk
//! (`super::blobs::unless_on_disk`). To know so, a start read the translations of nearly 90,000
//! pipelines and built their root signatures, only to have their blobs' names. This list keeps
//! those names by the pipelines' keys (`super::make::key_of`): what it has, and whose blobs are
//! there, is passed over at once.
//!
//! - It is good for one build, driver and set of settings that change a pipeline ([`stamp`]).
//!   Settings that change none do not belong there: each would cost its player the list at the
//!   next start. Each such set has a file of its own ([`name_of`]), so that a player who changes the
//!   light or the driver and then goes back finds the list of before. Where there is none, and for a
//!   file that does not read whole, a start does as it did without a list, and writes a new one.
//! - What is made anyway (all that draws and dispatches of earlier runs asked for) and one in
//!   [`SAMPLE`] of the rest have their names worked out as ever and compared. One that differs
//!   voids the list ([`voided`]): what it passed over is looked at again the long way.
//! - Being passed over never answers for a pipeline: the first draw that asks for one makes it from
//!   its shaders. A wrong entry costs the time of that.
//!
//! `LARP_MADE_LIST=0` turns it off. (To keep a list of the names is larp's idea, its warm manifest.)

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// The files beside the blobs begin and end with these, their stamp's first digits between them
/// ([`name_of`]). In each: [`TAG`], the stamp, the number of entries, the entries by key (each
/// its key and its names), and the first 16 bytes of a hash of all before them.
const FILE: [&str; 2] = ["made-pipelines", ".bin"];
/// Lists kept, those written last: two lights with two drivers. Each has some 4 MB.
const LISTS: usize = 4;
const TAG: &[u8; 8] = b"LGXMADE1";
const HEAD: usize = 8 + 32 + 4;
const ENTRY: usize = 16 * 3;
const END: usize = 16;

/// One in so many of what the list would pass over is looked at the long way, others each start.
const SAMPLE: u64 = 1024;

/// The blobs' names of a pipeline: one, or two of a mesh program run as records (its draw's and its
/// compute pipeline's); 0 for none.
type Names = [u128; 2];

/// The list as an earlier start left it, by key; empty where it is of no use.
struct List {
    entries: Vec<(u128, Names)>,
    stamp: [u8; 32],
    salt: u64,
    /// Whether this start writes one.
    kept: bool,
    said: &'static str,
    ms: u64,
}

impl List {
    fn get(&self, key: u128) -> Option<Names> {
        let at = self.entries.binary_search_by_key(&key, |e| e.0).ok()?;
        Some(self.entries[at].1)
    }

    /// Whether the pipeline with `key` is passed over: listed, not of this start's sample, and its
    /// blobs all `there`.
    fn passes(&self, key: u128, there: impl Fn(u128) -> bool) -> bool {
        self.get(key).is_some_and(|names| {
            (key as u64 ^ self.salt) % SAMPLE != 0 && names.iter().filter(|&&n| n != 0).all(|&n| there(n))
        })
    }
}

/// What this start worked out the long way.
static WORKED_OUT: Mutex<Option<HashMap<u128, Names>>> = Mutex::new(None);
/// It has what the file does not.
static CHANGED: AtomicBool = AtomicBool::new(false);
/// It was written in this run.
static SAVED: AtomicBool = AtomicBool::new(false);
/// Whether the list still holds in this run.
static VOID: Void = Void::new();
/// A list one of whose names differed: nothing of it is taken any more, and what it passed over is looked at again the long way.
/// That can only be asked for by what the list itself passed over, and in all [`ROUNDS`] times: the title waits at its menu for each.
struct Void {
    void: AtomicBool,
    again: AtomicBool,
    rounds: AtomicU64,
}
/// Once when the first name differs, and once more for what other threads were passing over by the list just then.
const ROUNDS: u64 = 2;

impl Void {
    const fn new() -> Void {
        Void { void: AtomicBool::new(false), again: AtomicBool::new(false), rounds: AtomicU64::new(0) }
    }
    fn is(&self) -> bool {
        self.void.load(Relaxed)
    }
    /// A name differed: whether it is the first.
    fn differs(&self) -> bool {
        let first = !self.void.swap(true, Relaxed);
        self.again.fetch_or(first, Relaxed);
        first
    }
    /// One was passed over by the list.
    fn passed(&self) {
        if self.is() {
            self.again.store(true, Relaxed);
        }
    }
    /// Whether what the list passed over is to be looked at again now.
    fn asks(&self) -> bool {
        self.again.load(Relaxed) && self.again.swap(false, Relaxed) && self.rounds.fetch_add(1, Relaxed) < ROUNDS
    }
}

/// Passed over by the list; compared; differing.
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

thread_local! {
    /// The names of the pipelines this thread asks the host for ([`watch`]); `None` within for one
    /// that cannot be listed.
    static NAMES: RefCell<Option<Option<Vec<u128>>>> = const { RefCell::new(None) };
}

fn hex(text: &str) -> Option<u128> {
    (text.len() == 32).then(|| u128::from_str_radix(text, 16).ok()).flatten()
}

fn list() -> &'static List {
    static LIST: OnceLock<List> = OnceLock::new();
    LIST.get_or_init(|| {
        let began = Instant::now();
        let mut list = List { entries: Vec::new(), stamp: [0; 32], salt: 0, kept: false, said: "off (LARP_MADE_LIST)", ms: 0 };
        if std::env::var("LARP_MADE_LIST").is_ok_and(|v| v.trim() == "0" || v.trim().eq_ignore_ascii_case("off")) {
            return list;
        }
        let Some((file, stamp)) = stamp().and_then(|stamp| Some((file(&stamp)?, stamp))) else {
            list.said = "off: no cache folder, or a test switch that needs every pipeline looked at";
            return list;
        };
        list.stamp = stamp;
        list.kept = true;
        list.salt = std::time::UNIX_EPOCH.elapsed().map_or(0, |t| t.as_nanos() as u64);
        (list.said, list.entries) = opened(std::fs::read(file), &stamp);
        list.ms = began.elapsed().as_millis() as u64;
        list
    })
}

/// What a start with `stamp` takes of the file as read.
fn opened(read: std::io::Result<Vec<u8>>, stamp: &[u8; 32]) -> (&'static str, Vec<(u128, Names)>) {
    let none = |said| (said, Vec::new());
    match read {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => none("none yet"),
        Err(_) => none("not readable, written anew"),
        Ok(bytes) => match decode(&bytes) {
            None => none("damaged, written anew"),
            Some((of, _)) if of != *stamp => none("of another build, driver or setting, written anew"),
            Some((_, entries)) => ("read", entries),
        },
    }
}

fn file(stamp: &[u8; 32]) -> Option<PathBuf> {
    super::blobs::entries().map(|dir| dir.join(name_of(stamp)))
}

/// The name of the list good for `stamp`. (Its whole stamp is in the file, and decides.)
fn name_of(stamp: &[u8; 32]) -> String {
    let [begin, end] = FILE;
    format!("{begin}-{}{end}", &blake3::Hash::from_bytes(*stamp).to_hex()[..16])
}

/// Whether a file of this name is such a list: [`name_of`]'s, or the one list of the builds before there were several.
fn is_list(name: &str) -> bool {
    let [begin, end] = FILE;
    name.strip_prefix(begin).and_then(|n| n.strip_suffix(end)).is_some_and(|n| {
        n.is_empty() || n.strip_prefix('-').is_some_and(|n| n.len() == 16 && n.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
    })
}

/// Deletes the lists beside `file`, just written, but for the [`LISTS`] written last. One that goes, or cannot, costs little:
/// the next start it was good for looks at each pipeline again.
fn tidy(file: &Path) {
    let Some(files) = file.parent().and_then(|dir| std::fs::read_dir(dir).ok()) else { return };
    let mut others: Vec<_> = files
        .flatten()
        .filter(|f| f.file_name().to_str().is_some_and(is_list) && f.path() != file)
        .filter_map(|f| Some((f.metadata().ok().filter(|m| m.is_file())?.modified().ok()?, f.path())))
        .collect();
    others.sort_unstable_by(|a, b| b.cmp(a));
    for (_, old) in others.iter().skip(LISTS - 1) {
        let _ = std::fs::remove_file(old);
    }
}

/// What the names follow from beside the title's pipelines: this program itself (its bytes: the
/// translator, its rules by program, the layer's own stages, the host descriptions), the host's
/// translation settings, the graphics card and its driver, the replacements, the programs an earlier
/// run learned to translate another way, the switches of the host descriptions, and those that change
/// single programs alone ([`BY_PROGRAM`], whether the title lights our rays' hits, and what the card's
/// check of `LARP_HALF_ADDER` said). `None` where
/// each pipeline is to be looked at.
fn stamp() -> Option<[u8; 32]> {
    let settings = super::make::name_settings()?;
    let program = std::fs::read(std::env::current_exe().ok()?).ok()?;
    // (part of the host's translation settings, `crate::shader_cache`)
    crate::descriptor::host::probe_view_limit();
    let learned = super::blobs::dir()
        .and_then(|dir| std::fs::read(dir.with_file_name("shaders").join("no-live-quads-learned.txt")).ok())
        .unwrap_or_default();
    let parts = [
        blake3::hash(&program).as_bytes().to_vec(),
        crate::shader_cache::host_signature().into_bytes(),
        super::lost::driver()?.into_bytes(),
        crate::shader_replace::digest().to_vec(),
        learned,
        format!("{settings} {}", super::host::name_settings()).into_bytes(),
        by_program(|name| std::env::var(name).ok()).into_bytes(),
        vec![crate::half_check::adder_answer()],
        crate::swrttitle::stamp().into_bytes(),
    ];
    Some(stamp_of(&parts))
}

fn stamp_of(parts: &[Vec<u8>]) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    for part in parts {
        hash.update(&(part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    *hash.finalize().as_bytes()
}

/// The switches that change the translations of single programs, which the shader cache keys by program (`KEYED_BY_PROGRAM` of
/// `larp_shader`), so that the host's translation settings do not have them.
const BY_PROGRAM: &[&str] = &[
    "LARP_ALIKE_READS", "LARP_BOX_DWORDS", "LARP_CAR_EXITS", "LARP_FAR_TREES_MEET", "LARP_KILL_SPLITS", "LARP_LIGHT_WALK", "LARP_LIGHT_WALKS", "LARP_LOOP_EXITS",
    "LARP_CLASS_SHORT", "LARP_LANE_SHORT", "LARP_FIELD_SHORT", "LARP_MAX_SHORT", "LARP_HALF_ADDER", "LARP_HALF_LANES", "LARP_QUAD_GONE", "LARP_WATER_SUMS_MEET",
    "LARP_ROOM_CELLS", "LARP_FOG_STEPS", "LARP_GATHER_HALF", "LARP_FOLD_COUNT_TEST", "LARP_NODE_WALKS", "LARP_LOADS_TOGETHER",
    "LARP_LAMP_HOLD", "LARP_NEAR_RAYS", "LARP_NODE_ONCE", "LARP_REFLECTION_STEPS", "LARP_FOG_EXITS", "LARP_WATER_ASKS_RAYS", "LARP_TREE_LOADS",
    "LARP_LIST_BASE",
];

/// Those of them that are set, with their values.
fn by_program(var: impl Fn(&str) -> Option<String>) -> String {
    BY_PROGRAM.iter().filter_map(|name| Some(format!("{name}={};", var(name).filter(|v| !v.trim().is_empty())?.trim()))).collect()
}

fn encode(stamp: &[u8; 32], entries: &[(u128, Names)]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(HEAD + entries.len() * ENTRY + END);
    bytes.extend_from_slice(TAG);
    bytes.extend_from_slice(stamp);
    bytes.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for (key, names) in entries {
        for n in [key, &names[0], &names[1]] {
            bytes.extend_from_slice(&n.to_le_bytes());
        }
    }
    let end = blake3::hash(&bytes);
    bytes.extend_from_slice(&end.as_bytes()[..END]);
    bytes
}

/// The stamp and the entries of a file that is whole.
fn decode(bytes: &[u8]) -> Option<([u8; 32], Vec<(u128, Names)>)> {
    let (body, end) = bytes.split_at_checked(bytes.len().checked_sub(END)?)?;
    let count = u32::from_le_bytes(body.get(40..HEAD)?.try_into().ok()?) as usize;
    if &body[..8] != TAG || body.len() != HEAD + count.checked_mul(ENTRY)? || blake3::hash(body).as_bytes()[..END] != *end {
        return None;
    }
    let number = |at: &[u8]| u128::from_le_bytes(at.try_into().unwrap_or_default());
    let entries: Vec<(u128, Names)> = body[HEAD..]
        .chunks_exact(ENTRY)
        .map(|e| (number(&e[..16]), [number(&e[16..32]), number(&e[32..])]))
        .collect();
    entries.is_sorted_by(|a, b| a.0 < b.0).then(|| (body[8..40].try_into().unwrap_or_default(), entries))
}

/// Whether the pipeline with `key`, made for its blob alone, is passed over by the list: it is in
/// it, its blobs are on disk, and it is none of this start's sample.
pub(super) fn passes(key: &str) -> bool {
    let list = list();
    let Some(key) = hex(key).filter(|_| !list.entries.is_empty() && !VOID.is()) else { return false };
    let passes = list.passes(key, super::blobs::was_on_disk);
    COUNTS[0].fetch_add(passes.into(), Relaxed);
    passes
}

/// One passed over by the list ([`passes`], and not because its blob was found the long way) stands so: looked at again after all if
/// the list was voided meanwhile.
pub(super) fn passed() {
    VOID.passed();
}

/// From here on the names this thread asks the host's pipelines by are taken down, for [`note`].
pub(super) fn watch() {
    NAMES.set(Some(Some(Vec::with_capacity(2))));
}

/// This thread asks for the host pipeline `name` (`super::live::pipeline`).
pub(super) fn named(name: &str) {
    NAMES.with_borrow_mut(|names| {
        if let Some(Some(names)) = names {
            names.push(hex(name).unwrap_or(0));
        }
    });
}

/// What this thread makes cannot be listed: the host refused a part of it, or its blob's name is of
/// this run alone.
pub(super) fn unlisted() {
    NAMES.with_borrow_mut(|names| {
        if let Some(names) = names {
            *names = None;
        }
    });
}

/// The names since [`watch`], if they can be listed.
fn taken() -> Option<Names> {
    let names = NAMES.take()??;
    match names[..] {
        [a] if a != 0 => Some([a, 0]),
        [a, b] if a != 0 && b != 0 => Some([a, b]),
        _ => None,
    }
}

/// The pipeline with `key` was looked at the long way since [`watch`], and is made or was passed over
/// if `there`: its names are kept, and compared with the list's.
pub(super) fn note(key: &str, there: bool) {
    let names = taken();
    let (Some(names), Some(number), true) = (names, hex(key), there) else { return };
    let list = list();
    if !list.kept {
        return;
    }
    let listed = list.get(number);
    WORKED_OUT.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(number, names);
    let Some(listed) = listed else {
        CHANGED.store(true, Relaxed);
        return;
    };
    COUNTS[1].fetch_add(1, Relaxed);
    if listed == names {
        return;
    }
    COUNTS[2].fetch_add(1, Relaxed);
    CHANGED.store(true, Relaxed);
    if VOID.differs() {
        tracing::warn!(
            pipeline = key,
            "pipelines: the list of what is made has another name for this one than it has now: the list is not used, \
             what it passed over is looked at again"
        );
    }
}

/// Whether what the list passed over is to be looked at again; asked once for each time.
pub(super) fn voided() -> bool {
    VOID.asks()
}

/// Whether the file is to be written now: it lacks something and the start is through with its
/// pipelines. Once in a run, and at its end ([`save`]): what play adds are single ones.
pub(super) fn unsaved() -> bool {
    CHANGED.load(Relaxed) && !SAVED.load(Relaxed) && super::make::waiting() == 0 && !super::make::holding_input()
}

/// Writes the file if it lacks something: on the writer's thread (`super::blobs`), or at the run's
/// `end`.
pub(super) fn save(end: bool) {
    if !(unsaved() || end && CHANGED.load(Relaxed)) {
        return;
    }
    let list = list();
    let Some(file) = file(&list.stamp) else { return };
    CHANGED.store(false, Relaxed);
    SAVED.store(true, Relaxed);
    let entries = {
        let worked_out = WORKED_OUT.lock().unwrap_or_else(|e| e.into_inner());
        let old: &[(u128, Names)] = if VOID.is() { &[] } else { &list.entries };
        joined(old, worked_out.as_ref())
    };
    match write(&file, &encode(&list.stamp, &entries)) {
        Ok(()) => {
            tidy(&file);
            tracing::info!(entries = entries.len(), "pipelines: the list of what is made is written for the next start");
        }
        Err(e) => tracing::warn!(error = %e, "pipelines: the list of what is made is not written, the next start looks at each"),
    }
}

/// The entries of both by key, `new` over `old`.
fn joined(old: &[(u128, Names)], new: Option<&HashMap<u128, Names>>) -> Vec<(u128, Names)> {
    let mut all: std::collections::BTreeMap<u128, Names> = old.iter().copied().collect();
    all.extend(new.into_iter().flatten().map(|(k, n)| (*k, *n)));
    all.into_iter().collect()
}

/// Under another name first: a run ended meanwhile leaves the old file.
fn write(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let new = file.with_extension("new");
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut out = std::fs::File::create(&new)?;
    out.write_all(bytes)?;
    out.sync_all()?;
    drop(out);
    std::fs::rename(&new, file)
}

/// The line of what the list spared, `at` the title's input or its world's start, of `made`
/// pipelines in all, the title held for `held_ms`.
pub(super) fn say(at: &str, made: u64, held_ms: u64) {
    let list = list();
    let [passed, compared, differing] = [0, 1, 2].map(|i| COUNTS[i].load(Relaxed));
    tracing::info!(
        at,
        list = list.said,
        entries = list.entries.len(),
        read_ms = list.ms,
        passed_over_by_it = passed,
        looked_at = made.saturating_sub(passed),
        compared,
        differing,
        held_ms,
        "pipelines: the list of what earlier starts made (LARP_MADE_LIST)"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some() -> Vec<(u128, Names)> {
        vec![(3, [7, 0]), (5, [8, 9]), (u128::MAX, [1, 0])]
    }

    #[test]
    fn a_file_reads_back_whole_or_not_at_all() {
        let whole = encode(&[4; 32], &some());
        assert_eq!(decode(&whole), Some(([4; 32], some())));
        for len in 0..whole.len() {
            assert_eq!(decode(&whole[..len]), None, "{len}");
        }
        for at in 0..whole.len() {
            let mut bytes = whole.clone();
            bytes[at] ^= 1;
            assert_eq!(decode(&bytes), None, "{at}");
        }
        assert_eq!(decode(&[whole.clone(), vec![0]].concat()), None);
        assert_eq!(decode(&encode(&[4; 32], &[(5, [1, 0]), (3, [1, 0])])), None);
        assert_eq!(decode(&encode(&[4; 32], &[])), Some(([4; 32], Vec::new())));
    }

    /// A name that differs, whatever the cause: what the list passed over is looked at again, and the start comes to its end. What is
    /// passed over the long way, as nearly all of it is then, asks for nothing.
    #[test]
    fn a_voided_list_is_looked_at_again_once_and_not_without_end() {
        let start = |racing: bool| {
            let (void, listed) = (Void::new(), some());
            let list = List { entries: listed.clone(), stamp: [0; 32], salt: 1 << 9, kept: true, said: "", ms: 0 };
            // (By key: what the list passed over.)
            let mut queue: Vec<u128> = listed.iter().map(|e| e.0).chain(10..1000).collect();
            let mut by_list: Vec<u128> = Vec::new();
            let mut looked_at = 0;
            for round in 0..100 {
                for key in std::mem::take(&mut queue) {
                    looked_at += 1;
                    if !void.is() && list.passes(key, |_| true) {
                        by_list.push(key);
                        void.passed();
                    } else if key == 500 {
                        void.differs();
                    }
                }
                if racing {
                    void.passed();
                }
                if void.asks() {
                    queue.append(&mut by_list);
                }
                if queue.is_empty() && !racing {
                    return (round + 1, looked_at);
                }
            }
            (void.rounds.load(Relaxed), looked_at)
        };
        assert_eq!(start(false), (2, 993 + 3), "one more round, of the three the list passed over");
        // (With something that asks again in every round.)
        let (asked, looked_at) = start(true);
        assert!(asked == 100 && looked_at == 993 + 3, "{asked} asked, {looked_at} looked at");
    }

    /// Two starts with another setting of a switch: the second takes nothing of the first's list, and neither does a third as the first.
    #[test]
    fn a_switch_changed_between_two_starts_puts_the_list_aside() {
        let stamp = |set: &[(&str, &str)]| {
            let set: HashMap<_, _> = set.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            stamp_of(&[b"the rest".to_vec(), by_program(|name| set.get(name).cloned()).into_bytes()])
        };
        let (plain, own) = (stamp(&[]), stamp(&[("LARP_QUAD_GONE", "own")]));
        let file = encode(&own, &some());
        assert_eq!(opened(Ok(file.clone()), &own), ("read", some()));
        let other = "of another build, driver or setting, written anew";
        assert_eq!(opened(Ok(file), &plain), (other, Vec::new()));
        assert_eq!(opened(Ok(encode(&plain, &some())), &own), (other, Vec::new()));
        for name in BY_PROGRAM {
            assert_ne!(stamp(&[(name, "1")]), plain, "{name}");
            assert_eq!(stamp(&[(name, " ")]), plain, "{name}");
        }
        assert_eq!(stamp(&[("LARP_QUAD_GONE", " own ")]), own);
        // The same as the shader cache keys by program.
        let text = include_str!("../../../larp-shader/src/lib.rs");
        let list = text.split_once("const KEYED_BY_PROGRAM: &[&str] = &[").expect("the list").1.split_once("];").expect("its end").0;
        assert_eq!(list.split('"').skip(1).step_by(2).collect::<Vec<_>>(), BY_PROGRAM);
    }

    #[test]
    fn it_is_written_over_the_old_one() {
        let dir = std::env::temp_dir().join(format!("lumegx-made-list-{}", std::process::id()));
        let file = dir.join(name_of(&[1; 32]));
        for entries in [some(), some()[..1].to_vec()] {
            write(&file, &encode(&[1; 32], &entries)).unwrap();
            assert_eq!(decode(&std::fs::read(&file).unwrap()).unwrap().1, entries);
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// One light, the other, and back: the third start finds the first's list as it was.
    #[test]
    fn each_set_of_settings_keeps_its_own_list() {
        let dir = std::env::temp_dir().join(format!("lumegx-made-lists-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let at = |stamp: &[u8; 32]| dir.join(name_of(stamp));
        let start = |stamp: &[u8; 32]| opened(std::fs::read(at(stamp)), stamp).0;
        let save = |stamp: &[u8; 32], age: u64| {
            write(&at(stamp), &encode(stamp, &some())).unwrap();
            let when = std::time::SystemTime::now() - std::time::Duration::from_secs(age);
            std::fs::File::options().write(true).open(at(stamp)).unwrap().set_modified(when).unwrap();
            tidy(&at(stamp));
        };
        let (traced, simple) = ([1; 32], [2; 32]);
        assert_eq!(start(&traced), "none yet");
        save(&traced, 90);
        assert_eq!(start(&simple), "none yet");
        save(&simple, 80);
        assert_eq!((start(&traced), start(&simple)), ("read", "read"));
        // A list under another's name is still not taken.
        std::fs::copy(at(&traced), at(&[3; 32])).unwrap();
        assert_eq!(start(&[3; 32]), "of another build, driver or setting, written anew");
        std::fs::remove_file(at(&[3; 32])).unwrap();
        // The list of a build before this, and a blobs' folder and another file, which are not touched.
        let old = dir.join(FILE.concat());
        std::fs::write(&old, b"old").unwrap();
        std::fs::File::options().write(true).open(&old).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
        std::fs::create_dir(dir.join("ab")).unwrap();
        let others = ["host-driver.txt", "made-pipelines-backup.bin", "made-pipelines-0123456789abcdef-old.bin", "made-pipelines-0123456789ABCDEF.bin"];
        for other in others {
            std::fs::write(dir.join(other), b"other").unwrap();
            std::fs::File::options().write(true).open(dir.join(other)).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
        }
        for (n, age) in [(3, 70), (4, 60)] {
            save(&[n; 32], age);
        }
        assert!(!old.exists() && start(&traced) == "read", "the four written last are kept");
        save(&[5; 32], 50);
        assert_eq!([1, 2, 3, 4, 5].map(|n| start(&[n; 32]) == "read"), [false, true, true, true, true]);
        assert!(dir.join("ab").is_dir() && others.iter().all(|other| dir.join(other).exists()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_what_is_listed_with_all_its_blobs_is_passed_over() {
        // (no key of these is of the sample)
        let list = List { entries: some(), stamp: [0; 32], salt: 1 << 9, kept: true, said: "", ms: 0 };
        assert!(list.passes(3, |_| true) && list.passes(5, |_| true));
        assert!(!list.passes(4, |_| true));
        assert!(!list.passes(3, |_| false));
        assert!(!list.passes(5, |n| n != 9));
        // One in so many is looked at the long way, another at another start.
        assert!(!List { salt: 5, ..list }.passes(5, |_| true));
    }

    #[test]
    fn what_was_worked_out_goes_over_what_was_listed() {
        let new = HashMap::from([(5, [6, 0]), (4, [2, 0])]);
        assert_eq!(joined(&some(), Some(&new)), [(3, [7, 0]), (4, [2, 0]), (5, [6, 0]), (u128::MAX, [1, 0])]);
        assert_eq!(joined(&[], Some(&new)), [(4, [2, 0]), (5, [6, 0])]);
        assert_eq!(joined(&some(), None), some());
    }

    #[test]
    fn names_are_taken_down_between_a_watch_and_its_end() {
        let name = |n: u128| format!("{n:032x}");
        named(&name(1));
        assert_eq!(taken(), None);
        watch();
        named(&name(1));
        named(&name(2));
        assert_eq!(taken(), Some([1, 2]));
        assert_eq!(taken(), None);
        watch();
        named(&name(1));
        unlisted();
        named(&name(2));
        assert_eq!(taken(), None);
        watch();
        assert_eq!(taken(), None);
        watch();
        (1..=3).for_each(|n| named(&name(n)));
        assert_eq!(taken(), None);
    }

    /// A real list of creations, on the software device: `LARP_WARP=1`,
    /// `LARP_MADE_LIST_FROM=<folder with created-pipelines.bin>`, `LARP_MADE_LIST_TO=<file>`. The
    /// first run writes the names of all to the file, the next, a process of its own, works all of
    /// them out again and compares. Nothing is created but root signatures.
    #[test]
    fn a_real_lists_names_are_those_worked_out_again() {
        use super::super::{blobs, created, host::HostPipeline, make};
        let var = |name| std::env::var_os(name).map(PathBuf::from);
        let (Some(from), Some(to)) = (var("LARP_MADE_LIST_FROM"), var("LARP_MADE_LIST_TO")) else { return };
        assert!(std::env::var_os("LARP_WARP").is_some(), "on the software device only");
        crate::shader_replace::open().unwrap();
        assert!(crate::host::host().is_some());
        super::super::lost::begin();
        let stamp = stamp().unwrap();
        blobs::ALL_ON_DISK.store(true, Relaxed);
        let (listed, shaders) = created::listed_from(&from);
        let next = std::sync::atomic::AtomicUsize::new(0);
        let work = |each: &(dyn Fn(&created::Listed, bool) -> Option<(u128, Names)> + Sync)| {
            next.store(0, Relaxed);
            let began = Instant::now();
            let mut all: Vec<(u128, Names)> = std::thread::scope(|s| {
                let threads: Vec<_> = (0..24)
                    .map(|_| {
                        std::thread::Builder::new()
                            .stack_size(64 << 20)
                            .spawn_scoped(s, || {
                                let mut mine = Vec::new();
                                while let Some(l) = listed.get(next.fetch_add(1, Relaxed)) {
                                    mine.extend(each(l, false));
                                    mine.extend(l.graphics().and_then(|_| each(l, true)));
                                }
                                mine
                            })
                            .unwrap()
                    })
                    .collect();
                threads.into_iter().flat_map(|t| t.join().unwrap()).collect()
            });
            all.sort_unstable();
            let asked = all.len();
            all.dedup();
            println!("{asked} names worked out, {} different, {:.2} s", all.len(), began.elapsed().as_secs_f64());
            assert!(all.is_sorted_by(|a, b| a.0 < b.0), "a key with two names");
            all
        };
        let refused = AtomicU64::new(0);
        let long_way = |l: &created::Listed, quad: bool| {
            let stages: Vec<_> = l.shaders.iter().map(|(_, hash)| shaders[hash].clone()).collect();
            watch();
            let (_, passed) = blobs::unless_on_disk(true, || HostPipeline::new(&stages, l.graphics().as_deref(), quad));
            let names = taken().filter(|_| passed);
            refused.fetch_add(u64::from(names.is_none() && !quad), Relaxed);
            let key = if quad { make::quad_key(l.key()) } else { l.key().to_owned() };
            names.map(|names| (hex(&key).unwrap(), names))
        };
        let names = work(&long_way);
        println!("{} creations, {} of them with no name (not translated or refused)", listed.len(), refused.load(Relaxed));
        assert_eq!(names, work(&long_way));
        if !to.exists() {
            write(&to, &encode(&stamp, &names)).unwrap();
            println!("written: {} bytes", std::fs::metadata(&to).unwrap().len());
            return;
        }
        let began = Instant::now();
        let (of, entries) = decode(&std::fs::read(&to).unwrap()).unwrap();
        println!("read in {:.1} ms", began.elapsed().as_secs_f64() * 1e3);
        assert_eq!(of, stamp);
        assert_eq!(entries.len(), names.len());
        let differ = entries.iter().zip(&names).filter(|(a, b)| a != b).count();
        println!("{} compared with those of another process, {differ} differ", names.len());
        assert_eq!(differ, 0);
        let list = List { entries, stamp, salt: 0, kept: true, said: "", ms: 0 };
        let passed = work(&|l, _| hex(l.key()).filter(|&key| list.passes(key, |_| true)).map(|key| (key, [0; 2])));
        println!("{} of {} creations passed over by it", passed.len(), listed.len());
    }
}
