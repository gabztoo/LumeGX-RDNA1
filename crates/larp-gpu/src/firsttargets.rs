//! What the world's first frame makes, made while the game still loads, and where that frame's
//! time goes.
//!
//! A title texture gets its host texture at its first use (`crate::resource`). The world's first
//! frame uses all its render targets, shadow maps and what compute passes fill for the first
//! time: some 900 MB, one by one at the title's barriers, on its render thread, with every other
//! thread waiting. About 200 ms of a stop of half a second on a Core i5-10600K with an RX 5700 XT.
//!
//! **Which.** Only what the last run's world used. Some seconds into play the textures the card
//! writes that are made and were asked for are counted by what they are ([`Kind`]) into [`FILE`]
//! in the shader cache's folder. In the next run's load, a kind is made ahead only if the title has
//! no more textures of it than were used then: with more, which of them the world will use is not
//! known, and none is made. Another picture size or quality has other kinds, so nothing is made
//! that is not needed. What was made ahead and not asked for is not in the next list. Textures in
//! the alias pool are not in it: they are placed in a heap that is there already.
//!
//! **How.** While the title says it loads, as a frame begins, up to [`MOST`] a frame, through the
//! same path as a first use: under the texture's own lock, in the layout its barriers start from.
//! A texture is made once, whoever comes first.
//!
//! **Memory.** The same textures are there half a second later without this, and the use of the
//! card's memory rises on after that. They are made only while they all fit under the card's
//! target with [`KEPT`] to spare: a card that is short keeps the old order. Copies of title memory
//! go to the card up to a fixed use, with a part left for these textures
//! (`crate::cardmem::may_place`): until the load is over they are not counted there, so that no
//! copy goes to the PC's memory because of them.
//!
//! `LARP_TARGETS_AHEAD=0|1` (default 0). The list is written, and frames of [`LONG`] or more in a
//! load and just after it are said with their parts, either way.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The list's file, in the shader cache's folder.
const FILE: &str = "first-targets.txt";
/// Its first line: another form of it is not read.
const FORM: &str = "first targets 1";
/// The longest a frame of the load goes on making.
const MOST: Duration = Duration::from_millis(3);
/// Of the card's memory under its target, what stays free with all of them made.
const KEPT: u64 = 1 << 30;
/// The title's textures are looked through this often while some of the list are not there.
const LOOK_FRAMES: u64 = 30;
/// A frame this long is said.
const LONG: Duration = Duration::from_millis(100);
/// Said for each load at most.
const SAID_MOST: u32 = 8;
/// How long after a load its world's textures are counted.
const SETTLED: Duration = Duration::from_secs(10);

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_TARGETS_AHEAD").is_ok_and(|v| v.trim() == "1"))
}

/// What takes a frame's time once, at a first use.
#[derive(Clone, Copy)]
pub(crate) enum Part {
    /// Textures the card writes: targets, depth, unordered access.
    Targets,
    /// The colour twins of depth textures.
    Twins,
    /// Other textures of the title's.
    Textures,
    Buffers,
    Allocators,
    Queries,
    HeapPass,
    Upscaler,
    FrameGeneration,
}
const PARTS: usize = 9;
const NAMES: [&str; PARTS] = [
    "targets",
    "depth twins",
    "other textures",
    "buffers",
    "command allocators",
    "query heaps",
    "view heap looks",
    "upscaler",
    "frame generation",
];

/// Threads told apart; the ones after them share the last place.
const THREADS: usize = 48;
/// Microseconds, then times, by thread and part, since the start.
static US: [[[AtomicU64; 2]; PARTS]; THREADS] = [const { [const { [const { AtomicU64::new(0) }; 2] }; PARTS] }; THREADS];

fn place() -> usize {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    thread_local! {
        static PLACE: usize = NEXT.fetch_add(1, Relaxed).min(THREADS - 1);
    }
    PLACE.try_with(|p| *p).unwrap_or(THREADS - 1)
}

/// Counts `took` as `part`, on this thread.
pub(crate) fn took(part: Part, took: Duration) {
    let [us, times] = &US[place()][part as usize];
    us.fetch_add(took.as_micros() as u64, Relaxed);
    times.fetch_add(1, Relaxed);
}

/// Counts the time from here to the drop as `part`.
pub(crate) struct Timed(Part, Instant);

pub(crate) fn timed(part: Part) -> Timed {
    Timed(part, Instant::now())
}

impl Drop for Timed {
    fn drop(&mut self) {
        took(self.0, self.1.elapsed());
    }
}

type Counts = Vec<[[u64; 2]; PARTS]>;

fn counts() -> Counts {
    US.iter().map(|t| std::array::from_fn(|p| [t[p][0].load(Relaxed), t[p][1].load(Relaxed)])).collect()
}

/// The parts between two counts, the longest first: for each the time on the thread that had most
/// of it, on all threads, and how many.
fn parts(before: &Counts, now: &Counts) -> String {
    let mut all: Vec<(u64, u64, u64, &str)> = (0..PARTS)
        .map(|p| {
            let gained = |k: usize| before.iter().zip(now).map(move |(b, n)| n[p][k].saturating_sub(b[p][k]));
            (gained(0).max().unwrap_or(0), gained(0).sum(), gained(1).sum(), NAMES[p])
        })
        .filter(|&(_, us, ..)| us >= 100)
        .collect();
    all.sort_by_key(|&(most, ..)| std::cmp::Reverse(most));
    if all.is_empty() {
        return "none".to_owned();
    }
    let ms = |us: u64| us as f64 / 1000.0;
    let said: Vec<String> =
        all.iter().map(|&(most, sum, n, name)| format!("{name} {:.1} / {:.1} ({n})", ms(most), ms(sum))).collect();
    said.join(", ")
}

/// What a texture is, for telling it again in the next run: its description, clear value and name,
/// hashed.
pub(crate) type Kind = u64;

/// A title texture the card writes, for the list.
pub(crate) struct Written {
    pub(crate) this: usize,
    pub(crate) kind: Kind,
    /// The bytes of its host texture and twins, once made; 0 for one in the alias pool.
    pub(crate) made: Option<u64>,
    /// It was asked for by a use (always, unless it was made ahead).
    pub(crate) used: bool,
}

/// Of a kind: how many the world used, and the bytes of all of them.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct Used {
    count: u32,
    bytes: u64,
}
type List = HashMap<Kind, Used>;

/// The list of what `written` has made and used.
fn list_of(written: &[Written]) -> List {
    let mut list = List::new();
    for w in written.iter().filter(|w| w.used) {
        if let Some(bytes) = w.made.filter(|&b| b > 0) {
            let used = list.entry(w.kind).or_default();
            used.count += 1;
            used.bytes += bytes;
        }
    }
    list
}

/// What `list` has made of `written`: the textures (with their kind and bytes), and how many of
/// the list's were left because the title has more of their kind than were used.
fn wanted(list: &List, written: &[Written]) -> (Vec<(usize, Kind, u64)>, u32) {
    let mut alive: HashMap<Kind, u32> = HashMap::new();
    for w in written {
        *alive.entry(w.kind).or_default() += 1;
    }
    let mut unclear = 0;
    for (kind, n) in &alive {
        if let Some(used) = list.get(kind).filter(|used| *n > used.count) {
            unclear += used.count;
        }
    }
    let make = written
        .iter()
        .filter(|w| w.made.is_none())
        .filter_map(|w| {
            let used = list.get(&w.kind).filter(|used| alive[&w.kind] <= used.count)?;
            Some((w.this, w.kind, used.bytes / u64::from(used.count.max(1))))
        })
        .collect();
    (make, unclear)
}

/// Whether `bytes` more leave [`KEPT`] free under the card's `target` with `used` in use.
fn fits(used: u64, target: u64, bytes: u64) -> bool {
    used.saturating_add(bytes).saturating_add(KEPT) <= target
}

fn parse(text: &str) -> List {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some(FORM) {
        return List::new();
    }
    lines
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            let kind = u64::from_str_radix(words.next()?, 16).ok()?;
            let count = words.next()?.parse().ok().filter(|&n| n > 0)?;
            Some((kind, Used { count, bytes: words.next()?.parse().ok()? }))
        })
        .collect()
}

fn text_of(list: &List) -> String {
    let mut lines: Vec<String> = list.iter().map(|(k, u)| format!("{k:016x} {} {}\n", u.count, u.bytes)).collect();
    lines.sort_unstable();
    format!("{FORM}\n{}", lines.concat())
}

static PATH: OnceLock<PathBuf> = OnceLock::new();
static LOADING: OnceLock<fn() -> bool> = OnceLock::new();

/// The list is kept in the shader cache's folder `dir`.
pub fn use_dir(dir: &Path) {
    let _ = PATH.set(dir.join(FILE));
}

/// The front end's answer to whether the title loads a world. Asked as each frame begins.
pub fn set_loading_probe(probe: fn() -> bool) {
    let _ = LOADING.set(probe);
}

/// The bytes made ahead in the load that goes on ([`not_counted`]).
static AHEAD: AtomicU64 = AtomicU64::new(0);

/// What `crate::cardmem::may_place` takes off the card's use: made ahead of the time it plans for.
pub(crate) fn not_counted() -> u64 {
    AHEAD.load(Relaxed)
}

#[derive(Default)]
struct State {
    /// The last run's list, read at the first load.
    list: Option<List>,
    loading: bool,
    /// When the last load ended, until its world is counted.
    over: Option<Instant>,
    /// The frame begun before: when, and the counts then.
    last: Option<(Instant, Counts)>,
    /// To make, the last first.
    queue: Vec<(usize, Kind, u64)>,
    looked: Option<u64>,
    said: u32,
    /// Made ahead in this load: how many, their bytes and the time.
    made: (u32, u64, Duration),
    unclear: u32,
    no_room: bool,
    refused: bool,
    /// The list was written in this run.
    written: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// A title frame begins.
pub(crate) fn frame() {
    let Some(loading) = LOADING.get().map(|probe| probe()) else { return };
    let Ok(mut state) = STATE.try_lock() else { return };
    let s = state.get_or_insert_with(State::default);
    if loading && !s.loading {
        *s = State { list: s.list.take(), written: s.written, last: s.last.take(), loading, ..State::default() };
    }
    if !loading && s.loading {
        s.loading = false;
        s.over = Some(Instant::now());
        AHEAD.store(0, Relaxed);
        s.say_made();
    }
    if !s.loading && s.over.is_none() {
        s.last = None;
        return;
    }
    s.say_long();
    if s.loading && on() {
        s.make();
    }
    if s.over.is_some_and(|at| at.elapsed() >= SETTLED) {
        (s.over, s.last) = (None, None);
        s.count_world();
        crate::uppack::say();
        return;
    }
    // (After what was made here, which has its own line.)
    s.last = Some((Instant::now(), counts()));
}

impl State {
    /// Says the frame that ends now, if it was a long one.
    fn say_long(&mut self) {
        let Some((begun, before)) = &self.last else { return };
        let took = begun.elapsed();
        if took < LONG || self.said >= SAID_MOST {
            return;
        }
        self.said += 1;
        tracing::info!(
            "the world appears: a frame of {:.0} ms {}; of it, made for the first time, in ms on the thread that had most \
             of it / on all (how many): {}",
            took.as_secs_f64() * 1000.0,
            if self.loading { "in the load" } else { "after the load" },
            parts(before, &counts()),
        );
    }

    fn say_made(&self) {
        let (n, bytes, took) = self.made;
        if on() {
            tracing::info!(
                made = n,
                mb = bytes >> 20,
                ms = took.as_millis() as u64,
                not_made = self.queue.len(),
                more_of_their_kind = self.unclear,
                no_room = self.no_room,
                refused = self.refused,
                "render targets made while the game loads (LARP_TARGETS_AHEAD)"
            );
        }
    }

    /// Makes what the last run's world used, for up to [`MOST`].
    fn make(&mut self) {
        if self.refused || crate::descriptor::host::device_removed().is_some() {
            return;
        }
        let list = self.list.get_or_insert_with(|| {
            PATH.get().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| parse(&t)).unwrap_or_default()
        });
        if list.is_empty() {
            return;
        }
        let frame = crate::frame::current();
        if self.queue.is_empty() && self.looked.is_none_or(|at| frame.saturating_sub(at) >= LOOK_FRAMES) {
            self.looked = Some(frame);
            (self.queue, self.unclear) = wanted(list, &crate::resource::card_written());
        }
        if self.queue.is_empty() {
            return;
        }
        // All of them or none: half of them made would still leave a stop.
        let left: u64 = self.queue.iter().map(|q| q.2).sum();
        self.no_room = !crate::cardmem::figures().is_some_and(|f| fits(f.used, f.target(), left));
        if self.no_room {
            return;
        }
        let started = Instant::now();
        while started.elapsed() < MOST {
            let Some((this, kind, _)) = self.queue.pop() else { break };
            match crate::resource::make_ahead(this, kind) {
                Ok(bytes) => {
                    self.made.0 += u32::from(bytes > 0);
                    self.made.1 += bytes;
                    AHEAD.fetch_add(bytes, Relaxed);
                }
                Err(crate::resource::Refused) => {
                    self.refused = true;
                    break;
                }
            }
        }
        self.made.2 += started.elapsed();
    }

    /// Writes the list of what the world has made and used, once a run.
    fn count_world(&mut self) {
        if std::mem::replace(&mut self.written, true) {
            return;
        }
        let Some(path) = PATH.get().cloned() else { return };
        let written = crate::resource::card_written();
        let list = list_of(&written);
        let unused = written.iter().filter(|w| !w.used).filter_map(|w| w.made);
        let (unused, unused_mb) = (unused.clone().count(), unused.sum::<u64>() >> 20);
        tracing::info!(
            targets = list.values().map(|u| u.count).sum::<u32>(),
            mb = list.values().map(|u| u.bytes).sum::<u64>() >> 20,
            made_ahead_not_used = unused,
            made_ahead_not_used_mb = unused_mb,
            "the world's render targets are listed for the next start ({FILE})"
        );
        if list.is_empty() {
            return;
        }
        let _ = std::thread::Builder::new().name("larp-first-targets".into()).spawn(move || {
            let text = text_of(&list);
            if std::fs::read_to_string(&path).is_ok_and(|was| was == text) {
                return;
            }
            let part = path.with_extension("tmp");
            if let Err(e) = std::fs::write(&part, text).and_then(|()| std::fs::rename(&part, &path)) {
                tracing::warn!("the world's render targets could not be listed: {e}");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(this: usize, kind: Kind, made: Option<u64>, used: bool) -> Written {
        Written { this, kind, made, used }
    }

    #[test]
    fn a_kind_is_made_ahead_only_if_the_world_used_all_the_title_has_of_it() {
        // Two of kind 1 and one of kind 2 used; one of kind 3 made ahead for nothing; kind 4 in the alias pool.
        let list = list_of(&[
            w(1, 1, Some(10), true),
            w(2, 1, Some(10), true),
            w(3, 2, Some(7), true),
            w(4, 2, None, true),
            w(5, 3, Some(9), false),
            w(6, 4, Some(0), true),
        ]);
        assert_eq!(list, List::from([(1, Used { count: 2, bytes: 20 }), (2, Used { count: 1, bytes: 7 })]));
        // The next run: one of kind 1 is made already; there are two of kind 2 and nobody knows which.
        let next = [w(11, 1, Some(10), true), w(12, 1, None, true), w(13, 2, None, true), w(14, 2, None, true), w(15, 3, None, true)];
        assert_eq!(wanted(&list, &next), (vec![(12, 1, 10)], 1));
        // Another picture size: other kinds.
        assert_eq!(wanted(&list, &[w(16, 9, None, true)]), (vec![], 0));
    }

    #[test]
    fn the_list_is_read_as_written_and_another_form_is_not_read() {
        let list = List::from([(0xab, Used { count: 319, bytes: 243 << 20 }), (7, Used { count: 1, bytes: 65536 })]);
        assert_eq!(parse(&text_of(&list)), list);
        assert_eq!(parse(&text_of(&list).replace("\n", "\r\n")), list);
        assert!(parse("first targets 0\n00000000000000ab 1 1\n").is_empty());
        assert_eq!(parse(&format!("{FORM}\nzz 1 1\n00000000000000ab 0 1\n1 2\n2 3 4\n")), List::from([(2, Used { count: 3, bytes: 4 })]));
        assert!(parse("").is_empty());
    }

    #[test]
    fn a_card_that_is_short_keeps_the_old_order() {
        const MB: u64 = 1 << 20;
        // 8 GB (budget 7382, target 6920): at the load's start and near its end.
        assert!(fits(2786 * MB, 6920 * MB, 936 * MB));
        assert!(fits(4597 * MB, 6920 * MB, 936 * MB));
        // 4 GB, and one that is nearly full.
        assert!(!fits(2200 * MB, 3000 * MB, 936 * MB));
        assert!(!fits(5100 * MB, 6920 * MB, 936 * MB));
        assert!(!fits(u64::MAX, 6920 * MB, 1));
    }

    #[test]
    fn a_long_frames_parts_name_the_busiest_thread() {
        let before: Counts = vec![[[0; 2]; PARTS]; 2];
        let mut now = before.clone();
        assert_eq!(parts(&before, &now), "none");
        now[0][Part::Targets as usize] = [150_000, 200];
        now[1][Part::Targets as usize] = [30_000, 4];
        now[1][Part::Queries as usize] = [2_000, 6];
        assert_eq!(parts(&before, &now), "targets 150.0 / 180.0 (204), query heaps 2.0 / 2.0 (6)");
    }
}
