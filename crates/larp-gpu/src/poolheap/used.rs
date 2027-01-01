//! `LARP_POOL_USED` (off; `1`, `now`): the pool is laid out for the members that are ever used, not for all the title makes.
//!
//! The title places some 500 textures and 128 buffers in the pool and uses, by what has a host copy after a play, 350 to
//! 400 of the textures: the others are of passes that never run here, or of settings that are off. Each has its place in
//! the heap all the same. Which ones is nowhere said, so it is learned on this PC:
//! - A **layout** is known by what its members are, each by its description and its size ([`kind`]), in no order ([`mark`]). Where
//!   they lie says nothing: the title's places differ from start to start, and so does the order of some (seen on two PCs).
//!   Another light or picture size has other members, so it is another layout, with a list of its own.
//! - What a host copy was ever asked for is **used**, for good: nothing is taken off a list. It is kept by its kind, with
//!   the most of the kind used in one placement. Which of several alike it was cannot be told at the next start, so
//!   all of them have their place; how much the count alone would leave out is not known to be safe, and only said.
//! - A list is **gone by** once [`QUIET`] runs in a row, each with [`PLAY`] seconds in the world, brought nothing new
//!   ([`Known::settled`]). Until then the pool is laid out whole, as without the switch. (`now`, for a test: from the
//!   next start on, whatever was seen.) It is read once, at the first layout: what a run learns holds from the next one on.
//! - Only textures are left out. (Of the buffers one was unused.)
//!
//! **One that is wanted later** has no place, and gets memory of its own, as a target outside the pool or on a card
//! that shares nothing has: its contents are its own then, no other target's, so nothing in it can be wrong that is
//! right there. It costs a texture's making, about 0.3 ms, and its size in card memory until the title ends it; it is said in
//! the log, and has its place from the next start on. Where these come to more than [`LATE_MOST`], the list was not
//! ready: the next starts lay out the whole pool until it is quiet again.
//!
//! Which two members may overlap is asked of the title's pages as ever: leaving members out makes no new pair.
//!
//! The file is beside the pipelines' ([`FILE`]). One that does not read whole is as none.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DESC;

const FILE: &str = "pool-used.txt";
const HEAD: &str = "pool members used 2";
/// Seconds in the world that make a run count, and runs in a row with nothing new that settle a list.
const PLAY: u32 = 1200;
const QUIET: u32 = 2;
/// What members left out may take of their own before the list counts as not ready.
const LATE_MOST: u64 = 32 << 20;
/// Layouts kept in the file, those used last.
const LAYOUTS: usize = 24;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Off,
    Settled,
    Now,
}

fn asked(value: Option<&str>) -> Mode {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("1" | "on") => Mode::Settled,
        Some("now") => Mode::Now,
        _ => Mode::Off,
    }
}

fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| asked(std::env::var("LARP_POOL_USED").ok().as_deref()))
}

pub(super) fn on() -> bool {
    mode() != Mode::Off
}

/// What is known of a layout: the kinds used, each with the most of it in one placement, and how it was learned.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
struct Known {
    used: BTreeMap<u64, u32>,
    /// Counted runs in a row that brought nothing new.
    quiet: u32,
    /// When it was last laid out, by the count of starts in the file.
    last: u32,
}

impl Known {
    fn settled(&self) -> bool {
        self.quiet >= QUIET && !self.used.is_empty()
    }
}

/// The file's lists: by layout.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
struct Lists {
    starts: u32,
    known: BTreeMap<String, Known>,
}

impl Lists {
    fn parse(text: &str) -> Option<Lists> {
        let mut lines = text.lines();
        let starts = lines.next()?.strip_prefix(HEAD)?.trim().parse().ok()?;
        let mut known = BTreeMap::new();
        let mut whole = false;
        for line in lines {
            if line == "end" {
                whole = true;
                break;
            }
            let mut words = line.split(' ');
            let (layout, quiet, last, used) = (words.next()?, words.next()?.parse().ok()?, words.next()?.parse().ok()?, words.next()?);
            if layout.len() != 32 || words.next().is_some() {
                return None;
            }
            let used = used.split(',').filter(|u| !u.is_empty()).map(|one| {
                let (kind, times) = one.split_once('*').unwrap_or((one, "1"));
                let times = times.parse().ok().filter(|&n: &u32| n != 0 && n < 1 << 16)?;
                (kind.len() == 16).then_some((u64::from_str_radix(kind, 16).ok()?, times))
            });
            let used: BTreeMap<u64, u32> = used.collect::<Option<_>>()?;
            known.insert(layout.to_owned(), Known { used, quiet, last });
        }
        whole.then_some(Lists { starts, known })
    }

    fn text(&self) -> String {
        let mut out = format!("{HEAD} {}\n", self.starts);
        for (layout, k) in &self.known {
            let one = |(kind, &times): (&u64, &u32)| if times == 1 { format!("{kind:016x}") } else { format!("{kind:016x}*{times}") };
            let used = k.used.iter().map(one).collect::<Vec<_>>().join(",");
            out.push_str(&format!("{layout} {} {} {used}\n", k.quiet, k.last));
        }
        out + "end\n"
    }

    fn cut(&mut self) {
        while self.known.len() > LAYOUTS {
            let oldest = self.known.iter().min_by_key(|(_, k)| k.last).map(|(name, _)| name.clone());
            self.known.remove(&oldest.expect("more than none"));
        }
    }
}

/// A layout of this run.
struct Now {
    name: String,
    /// The kinds used in this run, with the most in one placement, and what was known at the start.
    seen: BTreeMap<u64, u32>,
    known: Known,
    /// In the present placement: the members used, by number, and how many of each kind.
    here: (BTreeSet<u32>, BTreeMap<u64, u32>),
    /// Left out of the heap, and those wanted all the same, with their bytes.
    left_out: usize,
    late: (u32, u64),
    /// The most of those bytes in an earlier placement.
    late_before: u64,
    /// The placement it was last laid out for, and whether a member was asked of it since: without its heap none is.
    placement: u64,
    serves: bool,
    /// Seconds in the world with it, over all its placements.
    played: u32,
}

impl Now {
    /// Member `n` of this placement, of `kind`, is used: whether it is the first time.
    fn uses(&mut self, n: u32, kind: u64) -> bool {
        if !self.here.0.insert(n) {
            return false;
        }
        let here = self.here.1.entry(kind).or_default();
        *here += 1;
        let most = self.seen.entry(kind).or_default();
        *most = (*here).max(*most);
        true
    }

    /// What the file is to say of it, in start `start`.
    fn learned(&self, start: u32) -> Known {
        let new = self.seen.keys().any(|kind| !self.known.used.contains_key(kind));
        // A few that came late to a list that was gone by have their place from now on; more, and it was not ready.
        let ready = self.left_out != 0 && self.late.1.max(self.late_before) <= LATE_MOST;
        let quiet = match (new, self.played >= PLAY) {
            (true, _) if !ready => 0,
            (false, true) => (self.known.quiet + 1).min(QUIET),
            _ => self.known.quiet,
        };
        let mut used = self.known.used.clone();
        for (&kind, &times) in &self.seen {
            let most = used.entry(kind).or_default();
            *most = times.max(*most);
        }
        Known { used, quiet, last: start }
    }
}

struct State {
    /// As the file was at the start.
    lists: Lists,
    now: Vec<Now>,
    /// The placement laid out last. (One of more than one reservation has as many layouts.)
    placement: u64,
    changed: bool,
    seconds: u32,
}

impl State {
    fn new(lists: Lists) -> State {
        State { lists, now: Vec::new(), placement: 0, changed: false, seconds: 0 }
    }

    /// Layout `name` is laid out for `placement`, maybe again within the run: what was seen of it and its play stay.
    fn place(&mut self, name: &str, known: Known, left_out: usize, placement: u64) {
        self.placement = placement;
        let n = self.now.iter().position(|n| n.name == name).unwrap_or_else(|| {
            let name = name.to_owned();
            self.now.push(Now {
                name,
                seen: BTreeMap::new(),
                known,
                here: Default::default(),
                left_out,
                late: (0, 0),
                late_before: 0,
                placement,
                serves: false,
                played: 0,
            });
            self.now.len() - 1
        });
        let now = &mut self.now[n];
        (now.left_out, now.placement, now.serves) = (left_out, placement, false);
        now.late_before = now.late_before.max(std::mem::take(&mut now.late).1);
        now.here = Default::default();
    }

    /// A second in the world: of the layouts that serve now, not of those before them.
    fn play(&mut self) {
        for now in self.now.iter_mut().filter(|n| n.serves && n.placement == self.placement) {
            now.played += 1;
            self.changed |= now.played == PLAY;
        }
    }

    /// The file's lists with what this run learned.
    fn learned(&self) -> Lists {
        let mut lists = self.lists.clone();
        for now in &self.now {
            lists.known.insert(now.name.clone(), now.learned(lists.starts));
        }
        lists.cut();
        lists
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(state.get_or_insert_with(|| {
        let path = crate::pipeline::cache_dir().map(|dir| dir.join(FILE));
        let mut lists = path.and_then(|p| std::fs::read_to_string(p).ok()).and_then(|text| Lists::parse(&text)).unwrap_or_default();
        lists.starts += 1;
        State::new(lists)
    }))
}

/// What a member is: its description and its size. Two of a kind are alike in all but their place.
pub(super) fn kind(d: &D3D12_RESOURCE_DESC, size: u64) -> u64 {
    let mut hash = blake3::Hasher::new();
    let words = [
        size,
        d.Width,
        u64::from(d.Height) << 32 | u64::from(d.DepthOrArraySize) << 16 | u64::from(d.MipLevels),
        (d.Dimension.0 as u64) << 32 | d.Format.0 as u64,
        (d.Flags.0 as u64) << 32 | u64::from(d.SampleDesc.Count),
    ];
    words.iter().for_each(|w| {
        hash.update(&w.to_le_bytes());
    });
    u64::from_le_bytes(hash.finalize().as_bytes()[..8].try_into().expect("eight bytes"))
}

/// A layout's name, of its members' kinds in whatever order.
pub(super) fn mark(kinds: &[u64]) -> String {
    let mut kinds = kinds.to_vec();
    kinds.sort_unstable();
    let mut hash = blake3::Hasher::new();
    kinds.iter().for_each(|k| {
        hash.update(&k.to_le_bytes());
    });
    hash.finalize().to_hex()[..32].to_owned()
}

/// What [`placed`] says of a layout.
pub(super) struct Placed {
    /// Those with a place in its heap.
    pub(super) now: Vec<bool>,
    /// With a list that is not gone by yet: those it would give one, for the log to say what that comes to.
    pub(super) would: Option<Vec<bool>>,
}

/// Which members of layout `name`, laid out for `placement`, have a place in its heap: `members` says of each whether it is a texture, and its
/// kind. All, where the list is not to be gone by.
pub(super) fn placed(name: &str, placement: u64, members: &[(bool, u64)]) -> Placed {
    with(|state| {
        let known = state.lists.known.get(name).cloned().unwrap_or_default();
        let by_list = mode() == Mode::Now && !known.used.is_empty() || known.settled();
        let placed = chosen(by_list.then_some(&known), members);
        let left_out = placed.iter().filter(|p| !**p).count();
        let would = (!by_list && !known.used.is_empty()).then(|| chosen(Some(&known), members));
        // Alike to one that is used, past the most used at once.
        let alike = members.iter().filter(|m| m.0 && known.used.contains_key(&m.1)).count();
        let spare = alike.saturating_sub(known.used.values().map(|&n| n as usize).sum());
        tracing::info!(
            layout = name,
            members = members.len(),
            kinds_used = known.used.len(),
            left_out,
            alike_to_spare = spare,
            quiet_runs = known.quiet,
            "alias pool: {} (LARP_POOL_USED)",
            match (by_list, known.used.is_empty()) {
                (true, _) => "laid out for the members known to be used",
                (false, true) => "a layout not seen before: laid out whole, and what is used of it noted",
                (false, false) => "laid out whole until play brings no new member for some runs"
            }
        );
        state.place(name, known, left_out, placement);
        Placed { now: placed, would }
    })
}

fn chosen(known: Option<&Known>, members: &[(bool, u64)]) -> Vec<bool> {
    members.iter().map(|(texture, kind)| !texture || known.is_none_or(|k| k.used.contains_key(kind))).collect()
}

/// Member `n` of the present placement of layout `name` is wanted, of `kind` and `bytes`; `placed`: it has its place.
pub(super) fn wanted(name: &str, (n, kind, bytes): (u32, u64, u64), placed: bool, desc: &D3D12_RESOURCE_DESC) {
    with(|state| {
        let Some(now) = state.now.iter_mut().find(|now| now.name == name) else { return };
        now.serves = true;
        if !now.uses(n, kind) {
            return;
        }
        state.changed |= now.known.used.get(&kind).is_none_or(|&most| most < now.seen[&kind]);
        if placed {
            return;
        }
        now.late = (now.late.0 + 1, now.late.1 + bytes);
        tracing::warn!(
            member = n,
            "alias pool: a member that was left out is wanted, {}x{}x{} with {} levels, format {}: it gets {} KB of its own, and its \
             place from the next start on; {} so far, {} MB (LARP_POOL_USED)",
            desc.Width,
            desc.Height,
            desc.DepthOrArraySize,
            desc.MipLevels,
            desc.Format.0,
            bytes >> 10,
            now.late.0,
            now.late.1 >> 20
        );
    });
}

/// Once a second: play is counted for the layouts in use, and what is new is written.
pub(crate) fn second() {
    if !on() {
        return;
    }
    let text = {
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(state) = state.as_mut() else { return };
        if crate::pager::pressure::in_world() {
            state.play();
        }
        state.seconds += 1;
        // (The first minutes bring some at every second.)
        if !state.changed || !state.seconds.is_multiple_of(20) {
            return;
        }
        state.changed = false;
        state.learned().text()
    };
    if let Some(dir) = crate::pipeline::cache_dir() {
        write(&dir.join(FILE), &text);
    }
}

/// Whole or not at all.
fn write(path: &Path, text: &str) {
    let beside = path.with_extension("new");
    let done = std::fs::write(&beside, text).and_then(|()| std::fs::rename(&beside, path));
    static FAILED: AtomicU64 = AtomicU64::new(0);
    if let Err(error) = done
        && FAILED.fetch_add(1, Relaxed) == 0
    {
        tracing::warn!(%error, "alias pool: the list of used members could not be written (said once)");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(used: &[u32], quiet: u32) -> Known {
        Known { used: used.iter().map(|&k| (u64::from(k), 1)).collect(), quiet, last: 1 }
    }

    fn now(seen: &[u32], known: Known, left_out: usize, late: (u32, u64), played: u32) -> Now {
        let seen = seen.iter().map(|&k| (u64::from(k), 1)).collect();
        Now { name: "x".into(), seen, known, here: Default::default(), left_out, late, late_before: 0, placement: 1, serves: true, played }
    }

    #[test]
    fn off_unless_asked_for() {
        assert_eq!([None, Some(""), Some("0"), Some("off"), Some("x")].map(asked), [Mode::Off; 5]);
        assert_eq!([Some("1"), Some(" ON "), Some("now")].map(asked), [Mode::Settled, Mode::Settled, Mode::Now]);
    }

    #[test]
    fn a_list_reads_back_as_it_was_and_a_damaged_one_as_none() {
        let mut lists = Lists { starts: 7, known: BTreeMap::new() };
        let mut some = known(&[1, 2, 600], 2);
        some.used.insert(u64::MAX, 13);
        lists.known.insert("0123456789abcdef0123456789abcdef".into(), some);
        lists.known.insert("f123456789abcdef0123456789abcdef".into(), known(&[], 0));
        let text = lists.text();
        assert!(text.contains(" 0000000000000001,0000000000000002,0000000000000258,ffffffffffffffff*13\n"), "{text}");
        assert_eq!(Lists::parse(&text), Some(lists));
        // Cut off anywhere, or with something else in it.
        for end in 0..text.len() - 1 {
            assert_eq!(Lists::parse(&text[..end]), None, "{end}");
        }
        for (from, to) in [("*13", "*0"), ("*13", "*70000"), ("*13", "*"), ("0258", "258"), ("0258", "02g8"), (" 1 ", " 1 1 "), ("used 2", "used 1")] {
            assert_eq!(Lists::parse(&text.replacen(from, to, 1)), None, "{to}");
        }
    }

    #[test]
    fn the_whole_pool_until_two_long_runs_brought_nothing_new() {
        let mut k = Known::default();
        // The first plays: what is used, then a new one late in a long play.
        k = now(&[1, 2], k, 0, (0, 0), 5 * PLAY).learned(1);
        assert!(!k.settled() && k.quiet == 0);
        k = now(&[1], k, 0, (0, 0), PLAY).learned(2);
        assert_eq!(k.quiet, 1);
        k = now(&[1, 2, 3], k, 0, (0, 0), 3 * PLAY).learned(3);
        assert_eq!((k.quiet, k.used.len()), (0, 3));
        // A short run says nothing.
        k = now(&[1, 3], k, 0, (0, 0), PLAY - 1).learned(4);
        assert_eq!(k.quiet, 0);
        for start in 5..7 {
            assert!(!k.settled());
            k = now(&[1, 3], k, 0, (0, 0), PLAY).learned(start);
        }
        assert!(k.settled());
        assert_eq!(k, Known { last: 6, ..known(&[1, 2, 3], QUIET) }, "nothing is taken off");
    }

    /// A picture setting changed and changed back: each layout has the play it had itself.
    #[test]
    fn play_counts_for_the_layout_in_use_when_an_earlier_one_comes_back() {
        let (a, b) = ("a".repeat(32), "b".repeat(32));
        let mut lists = Lists::default();
        for name in [&a, &b] {
            lists.known.insert(name.clone(), known(&[1, 2], QUIET - 1));
        }
        let mut s = State::new(lists);
        let place = |s: &mut State, name: &str, placement: u64, serves: bool| {
            let known = s.lists.known[name].clone();
            s.place(name, known, 0, placement);
            let now = s.now.iter_mut().find(|n| n.name == name).unwrap();
            now.serves = serves;
            now.seen.extend(serves.then_some((1, 1)));
        };
        let play = |s: &mut State, seconds: u32| (0..seconds).for_each(|_| s.play());
        let played = |s: &State| s.now.iter().map(|n| n.played).collect::<Vec<_>>();
        place(&mut s, &a, 1, true);
        play(&mut s, PLAY - 20);
        place(&mut s, &b, 2, true);
        play(&mut s, 10);
        place(&mut s, &a, 3, true);
        play(&mut s, 19);
        assert_eq!(played(&s), [PLAY - 1, 10]);
        assert!(!s.learned().known[&a].settled() && !s.changed);
        play(&mut s, 1);
        let learned = s.learned();
        assert!(s.changed && learned.known[&a].settled() && !learned.known[&b].settled());
        assert_eq!(s.now[0].seen, BTreeMap::from([(1, 1)]), "what was seen before stays");
        // Laid out, but its heap refused: nothing can be seen of it, so its time says nothing.
        place(&mut s, &b, 4, false);
        play(&mut s, 2 * PLAY);
        assert_eq!(played(&s), [PLAY, 10]);
        // Two reservations in one placement: both are in use.
        place(&mut s, &a, 5, true);
        place(&mut s, &b, 5, true);
        play(&mut s, 5);
        assert_eq!(played(&s), [PLAY + 5, 15]);
    }

    #[test]
    fn one_that_comes_late_joins_the_list_and_many_put_it_back() {
        let settled = known(&[1, 2, 3], QUIET);
        let few = now(&[1, 9], settled.clone(), 40, (1, 8 << 20), PLAY).learned(9);
        assert!(few.settled() && few.used.contains_key(&9));
        let many = now(&[1, 9, 10], settled, 40, (2, LATE_MOST + 1), PLAY).learned(9);
        assert!(!many.settled() && many.used.len() == 5);
    }

    #[test]
    fn only_textures_not_on_the_list_are_left_out() {
        // (Two of kind 2: which of them it was is not known, so both have a place.)
        let members = [(true, 0), (false, 1), (true, 2), (true, 3), (false, 4), (true, 2)];
        assert_eq!(chosen(None, &members), [true; 6]);
        assert_eq!(chosen(Some(&known(&[2], 2)), &members), [false, true, true, false, true, true]);
    }

    #[test]
    fn a_layout_is_known_by_what_its_members_are_in_any_order() {
        let desc = |width| D3D12_RESOURCE_DESC { Width: width, Height: 8, ..Default::default() };
        let (a, b) = (kind(&desc(16), 1 << 16), kind(&desc(32), 1 << 16));
        assert_eq!(a, kind(&desc(16), 1 << 16));
        let name = mark(&[a, b, b]);
        assert_eq!([mark(&[b, a, b]), mark(&[b, b, a])], [name.clone(), name.clone()]);
        for other in [vec![a, b], vec![a, a, b], vec![a, b, kind(&desc(32), 2 << 16)]] {
            assert_ne!(name, mark(&other));
        }
    }

    /// The used members of three starts on one PC, by their number in address order as the first form of the file had them
    /// (641 members): the lists of its two names. In the second start two groups of three had changed places.
    const STARTS: [&str; 2] = [
        "1-57,59-80,82-123,125-126,128-138,140-144,146,148-151,153-164,167-174,177-178,182-185,199,201,222-224,227-235,242-244,\
         246-267,270-286,288-447,452,456,466,470,474,478,480-484,489-501,503-508,510-524,532-538,553-555,559,564-569,572,575-582,\
         595-597,608-612,614-617,619-620,622,624-638",
        "1-57,59-80,82-123,125-126,128-138,140-144,146,148-151,153-164,167-174,177-178,182-185,199,201-203,222-224,227-235,242-244,\
         246-267,270-286,288-447,452,456,466,470,474,478,480-484,489-501,503-508,510-524,532-538,553-555,559,564-569,572,575-582,\
         588-590,608-612,614-617,619-622,624-638",
    ];

    #[test]
    fn a_start_with_its_members_in_another_order_goes_by_the_same_list() {
        let used = STARTS.map(|text| {
            let runs = text.split(',').map(|r| r.split_once('-').unwrap_or((r, r)));
            runs.flat_map(|(a, b)| a.parse::<u32>().unwrap()..=b.parse().unwrap()).collect::<Vec<_>>()
        });
        // What the members are was not recorded: here each is of a kind of its own, but for some alike.
        let of = |n: u32| u64::from(if (300..310).contains(&n) { 300 } else { n });
        let orders: [Vec<u64>; 2] = [
            (0..641).map(of).collect(),
            (0..641).map(|n| of(match n { 588..=590 => n + 7, 595..=597 => n - 7, _ => n })).collect(),
        ];
        assert_ne!(orders[0], orders[1]);
        assert_eq!(mark(&orders[0]), mark(&orders[1]));
        let run = |known: Known, start: usize| {
            let mut s = State::new(Lists::default());
            s.place("x", known, 0, 1);
            s.now[0].serves = true;
            used[start].iter().for_each(|&n| assert!(s.now[0].uses(n, orders[start][n as usize])));
            assert!(!s.now[0].uses(used[start][0], 1), "once a placement");
            s.now[0].played = PLAY;
            s.now[0].learned(start as u32)
        };
        let first = run(Known::default(), 0);
        assert_eq!((first.used[&300], first.used.len()), (10, used[0].len() - 9));
        let second = run(first.clone(), 1);
        // The groups that changed places are the same members: new are the three the first start did not use.
        let new: Vec<u64> = second.used.keys().filter(|k| !first.used.contains_key(k)).copied().collect();
        assert_eq!(new, [202, 203, 621]);
        let textures = |start: usize| orders[start].iter().map(|&k| (true, k)).collect::<Vec<_>>();
        for start in [0, 1] {
            let placed = chosen(Some(&second), &textures(start));
            assert!(used[start].iter().all(|&n| placed[n as usize]), "every one used has its place in either order");
            assert_eq!(placed.iter().filter(|p| !**p).count(), 641 - used[1].len());
        }
        // Another run in the first order brings nothing new.
        assert_eq!(run(second, 0).quiet, 1);
    }

    /// Placed again within a run, in another order: the count is of one placement, not of all.
    #[test]
    fn the_count_of_a_kind_is_of_one_placement() {
        let mut s = State::new(Lists::default());
        for (placement, members) in [(1, vec![3, 4]), (2, vec![7, 8, 9]), (3, vec![1])] {
            s.place("x", Known::default(), 0, placement);
            members.into_iter().for_each(|n| assert!(s.now[0].uses(n, 5)));
        }
        assert_eq!(s.now[0].learned(1).used, BTreeMap::from([(5, 3)]));
    }

    #[test]
    fn the_layouts_used_last_are_kept() {
        let mut lists = Lists::default();
        for n in 0..LAYOUTS as u32 + 3 {
            lists.known.insert(format!("{n:032}"), Known { last: n, ..known(&[n], 0) });
        }
        lists.cut();
        assert_eq!(lists.known.len(), LAYOUTS);
        assert!(lists.known.values().all(|k| k.last >= 3));
    }
}
